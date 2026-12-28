//! What is known about the one email a notify step sends, kept before the
//! message leaves and after its outcome is known.
//!
//! A step can be run more than once: its node may ask for retries, and a
//! step whose worker stopped is leased again. A message that may already be
//! with a mail server must not go out a second time because of either. So
//! the step writes a receipt before it sends, and reads it first when it
//! runs again:
//!
//! * no receipt, or one that says the server refused: send (again);
//! * `sent`: the message was taken and only the step was not finished;
//!   finish it without sending;
//! * `started` or `unknown`: an earlier attempt wrote the message and no
//!   verdict is known. Nothing is sent, and the step stops with that as its
//!   reason. A person decides: the receipt names the message's id, to look
//!   for in the mail server's log, and replaying the run sends a new message.
//!
//! The table is made where it is missing; the SQLite version does not change.
use crate::model::{Claim, Result};
use crate::sqlite::SqliteStore;
use rusqlite::{OptionalExtension, Transaction, params};
use serde::Serialize;

/// Receipts of runs that are gone are removed so many at a pass.
const BATCH: usize = 500;
/// Whether the attempt a receipt `r` is of still holds its step.
const BEING_RUN: &str =
    "EXISTS (SELECT 1 FROM steps s WHERE s.run_id=r.run_id AND s.node_id=r.node_id
                                 AND s.state='leased' AND s.attempt=r.attempt)";

/// What a step that is about to send finds.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Before {
    /// Nothing is known to have been delivered: send.
    Send,
    /// The server took the message on an earlier attempt.
    SentEarlier,
    /// An earlier attempt wrote the message and no verdict is known: the id
    /// that message carried.
    Unconfirmed(String),
}

/// How an attempt ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Outcome {
    Sent,
    Refused,
    Unknown,
}

impl Outcome {
    fn as_str(self) -> &'static str {
        match self {
            Self::Sent => "sent",
            Self::Refused => "refused",
            Self::Unknown => "unknown",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct EmailReceipt {
    pub run_id: i64,
    pub node_id: String,
    pub message_id: String,
    pub state: String,
    pub attempt: u32,
    pub started_at: i64,
    pub settled_at: Option<i64>,
}

pub(crate) fn migrate(tx: &Transaction<'_>) -> Result<()> {
    tx.execute_batch(
        "CREATE TABLE IF NOT EXISTS notify_email_receipts (
            run_id INTEGER NOT NULL,
            node_id TEXT NOT NULL,
            message_id TEXT NOT NULL,
            state TEXT NOT NULL CHECK(state IN ('started','sent','refused','unknown')),
            attempt INTEGER NOT NULL,
            started_at INTEGER NOT NULL,
            settled_at INTEGER,
            PRIMARY KEY (run_id, node_id)
        );
        CREATE INDEX IF NOT EXISTS notify_email_receipts_by_state
            ON notify_email_receipts(state);",
    )?;
    Ok(())
}

impl SqliteStore {
    /// Called by a step that is about to send, with its lease: says whether
    /// to send, and when it does, writes that an attempt has started. The
    /// workspace of the step's workflow is read here too, so that a step
    /// whose notification could not be filed where it belongs sends nothing.
    pub fn begin_email_delivery(
        &mut self,
        claim: &Claim,
        workflow_id: &str,
        message_id: &str,
        now: i64,
    ) -> Result<Before> {
        self.workspace_for_workflow(workflow_id)?;
        let tx = self.write()?;
        crate::sqlite::valid_lease(&tx, claim, now)?;
        let earlier: Option<(String, String)> = tx
            .query_row(
                "SELECT state,message_id FROM notify_email_receipts WHERE run_id=?1 AND node_id=?2",
                params![claim.run_id, claim.node.id],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()?;
        let before = match earlier {
            Some((state, _)) if state == "sent" => Before::SentEarlier,
            Some((state, earlier_id)) if state == "started" || state == "unknown" => {
                // An attempt that started and never said how it ended did
                // not end well: its worker stopped, or lost its lease.
                tx.execute(
                    "UPDATE notify_email_receipts SET state='unknown', settled_at=COALESCE(settled_at, ?3)
                     WHERE run_id=?1 AND node_id=?2",
                    params![claim.run_id, claim.node.id, now],
                )?;
                Before::Unconfirmed(earlier_id)
            }
            _ => {
                tx.execute(
                    "INSERT INTO notify_email_receipts(run_id,node_id,message_id,state,attempt,started_at,settled_at)
                     VALUES (?1,?2,?3,'started',?4,?5,NULL)
                     ON CONFLICT(run_id,node_id) DO UPDATE SET
                        message_id=excluded.message_id, state='started', attempt=excluded.attempt,
                        started_at=excluded.started_at, settled_at=NULL",
                    params![claim.run_id, claim.node.id, message_id, claim.attempt, now],
                )?;
                Before::Send
            }
        };
        tx.commit()?;
        Ok(before)
    }

    /// Writes how the attempt that sent ended. It asks for no lease: what
    /// happened to the message is so whether or not the step is still this
    /// worker's. Only the attempt the receipt is of may write it, and a
    /// verdict of its mail server replaces an `unknown` that others wrote
    /// while they waited for it: nobody else sent in between.
    pub fn settle_email_delivery(
        &mut self,
        claim: &Claim,
        outcome: Outcome,
        now: i64,
    ) -> Result<()> {
        let open = match outcome {
            // The attempt itself does not know: nothing to replace.
            Outcome::Unknown => "state='started'",
            Outcome::Sent | Outcome::Refused => "state IN ('started','unknown')",
        };
        self.connection.execute(
            &format!(
                "UPDATE notify_email_receipts SET state=?4, settled_at=?5
                 WHERE run_id=?1 AND node_id=?2 AND attempt=?3 AND {open}"
            ),
            params![
                claim.run_id,
                claim.node.id,
                claim.attempt,
                outcome.as_str(),
                now
            ],
        )?;
        Ok(())
    }

    pub fn email_receipt(&self, run_id: i64, node_id: &str) -> Result<Option<EmailReceipt>> {
        Ok(self
            .connection
            .query_row(
                "SELECT run_id,node_id,message_id,state,attempt,started_at,settled_at
                 FROM notify_email_receipts WHERE run_id=?1 AND node_id=?2",
                params![run_id, node_id],
                |row| {
                    Ok(EmailReceipt {
                        run_id: row.get(0)?,
                        node_id: row.get(1)?,
                        message_id: row.get(2)?,
                        state: row.get(3)?,
                        attempt: row.get(4)?,
                        started_at: row.get(5)?,
                        settled_at: row.get(6)?,
                    })
                },
            )
            .optional()?)
    }

    /// Emails being sent now, and emails written to a mail server with no
    /// verdict known (an attempt that said so, or one whose step is no
    /// longer being run and never said how it ended).
    pub fn unconfirmed_email_deliveries(&self) -> Result<(usize, usize)> {
        let count = |sql: &str| -> Result<usize> {
            Ok(self
                .connection
                .query_row(sql, [], |row| row.get::<_, i64>(0))? as usize)
        };
        let in_flight = count(&format!(
            "SELECT COUNT(*) FROM notify_email_receipts r WHERE state='started' AND {BEING_RUN}"
        ))?;
        let all = count(
            "SELECT COUNT(*) FROM notify_email_receipts WHERE state IN ('started','unknown')",
        )?;
        Ok((in_flight, all - in_flight))
    }

    /// The janitor's pass over the receipts: an attempt that started and
    /// whose step is no longer being run (a cancelled run, a worker that
    /// stopped) becomes `unknown`, and the receipts of runs that are gone
    /// are removed. Returns how many of each.
    pub fn tend_email_receipts(&mut self, now: i64) -> Result<(usize, usize)> {
        let lost = self.connection.execute(
            &format!(
                "UPDATE notify_email_receipts AS r SET state='unknown', settled_at=?1
                 WHERE state='started' AND NOT {BEING_RUN}"
            ),
            [now],
        )?;
        let removed = self.connection.execute(
            "DELETE FROM notify_email_receipts WHERE rowid IN (
                SELECT r.rowid FROM notify_email_receipts r
                WHERE NOT EXISTS (SELECT 1 FROM runs WHERE runs.id = r.run_id) LIMIT ?1)",
            [BATCH as i64],
        )?;
        Ok((lost, removed))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::file_receipts::testing::{leased, publish, store};
    use crate::model::Error;
    use crate::notify_email::{Envelope, message_id};
    use serde_json::json;

    const NOW: i64 = 1_800_000_000_000;
    const ID: &str = "<reddington.1.fetch.0011223344556677@example.com>";

    fn state(store: &SqliteStore, claim: &Claim) -> String {
        store
            .email_receipt(claim.run_id, &claim.node.id)
            .unwrap()
            .unwrap()
            .state
    }

    #[test]
    fn a_step_that_starts_again_does_not_send_what_may_be_delivered() {
        let (_home, mut store) = store("mail-again");
        publish(&mut store);
        let claim = leased(&mut store, json!({}), NOW);
        assert!(
            store
                .email_receipt(claim.run_id, &claim.node.id)
                .unwrap()
                .is_none()
        );
        assert_eq!(
            store
                .begin_email_delivery(&claim, "keeper", ID, NOW)
                .unwrap(),
            Before::Send
        );
        assert_eq!(state(&store, &claim), "started");
        assert_eq!(store.unconfirmed_email_deliveries().unwrap(), (1, 0));
        // The worker stopped before it knew: the step is run again, and
        // finds an attempt that never said how it ended.
        let again = store.begin_email_delivery(&claim, "keeper", "<another@example.com>", NOW + 1);
        assert_eq!(again.unwrap(), Before::Unconfirmed(ID.into()));
        assert_eq!(state(&store, &claim), "unknown");
        assert_eq!(store.unconfirmed_email_deliveries().unwrap(), (0, 1));
        // And so on every later attempt: nothing but a person changes that.
        let third = store.begin_email_delivery(&claim, "keeper", ID, NOW + 2);
        assert_eq!(third.unwrap(), Before::Unconfirmed(ID.into()));
        // An attempt that does not know either changes nothing, and neither
        // does a verdict of an attempt the receipt is not of.
        store
            .settle_email_delivery(&claim, Outcome::Unknown, NOW + 3)
            .unwrap();
        let mut another = claim.clone();
        another.attempt += 1;
        store
            .settle_email_delivery(&another, Outcome::Sent, NOW + 3)
            .unwrap();
        assert_eq!(state(&store, &claim), "unknown");
        // The verdict of the attempt that sent, arriving after all: that is
        // what happened to the message, and it is written down.
        store
            .settle_email_delivery(&claim, Outcome::Sent, NOW + 4)
            .unwrap();
        assert_eq!(state(&store, &claim), "sent");
        assert_eq!(store.unconfirmed_email_deliveries().unwrap(), (0, 0));
    }

    #[test]
    fn a_refusal_may_be_tried_again_and_a_sent_message_is_not() {
        let (_home, mut store) = store("mail-verdicts");
        publish(&mut store);
        let claim = leased(&mut store, json!({}), NOW);
        assert_eq!(
            store
                .begin_email_delivery(&claim, "keeper", ID, NOW)
                .unwrap(),
            Before::Send
        );
        store
            .settle_email_delivery(&claim, Outcome::Refused, NOW + 1)
            .unwrap();
        assert_eq!(state(&store, &claim), "refused");
        // Nothing was delivered: the retry the node asks for sends.
        assert_eq!(
            store
                .begin_email_delivery(&claim, "keeper", ID, NOW + 2)
                .unwrap(),
            Before::Send
        );
        store
            .settle_email_delivery(&claim, Outcome::Sent, NOW + 3)
            .unwrap();
        let receipt = store
            .email_receipt(claim.run_id, &claim.node.id)
            .unwrap()
            .unwrap();
        assert_eq!(
            (receipt.state.as_str(), receipt.settled_at),
            ("sent", Some(NOW + 3))
        );
        // Taken by the server, and the step was not finished: it is not sent again.
        assert_eq!(
            store
                .begin_email_delivery(&claim, "keeper", ID, NOW + 4)
                .unwrap(),
            Before::SentEarlier
        );
        assert_eq!(state(&store, &claim), "sent");
    }

    #[test]
    fn nothing_starts_without_a_lease_or_a_workspace() {
        let (_home, mut store) = store("mail-fenced");
        publish(&mut store);
        let claim = leased(&mut store, json!({}), NOW);
        let deadline: i64 = store
            .connection
            .query_row(
                "SELECT deadline_ms FROM steps WHERE run_id=?1 AND node_id='fetch'",
                [claim.run_id],
                |row| row.get(0),
            )
            .unwrap();
        let late = store.begin_email_delivery(&claim, "keeper", ID, deadline + 1);
        assert!(matches!(late, Err(Error::StaleLease)), "{late:?}");
        assert!(
            store
                .email_receipt(claim.run_id, &claim.node.id)
                .unwrap()
                .is_none()
        );
        // A workflow whose workspace cannot be read sends nothing: its
        // notification would have nowhere of its own to be filed.
        store
            .connection
            .execute_batch("PRAGMA foreign_keys=OFF; DELETE FROM workflows WHERE id='keeper'; PRAGMA foreign_keys=ON;")
            .unwrap();
        let unread = store.begin_email_delivery(&claim, "keeper", ID, NOW);
        assert!(matches!(unread, Err(Error::Storage(_))), "{unread:?}");
        assert!(
            store
                .email_receipt(claim.run_id, &claim.node.id)
                .unwrap()
                .is_none()
        );
    }

    #[test]
    fn receipts_go_with_their_runs() {
        let (_home, mut store) = store("mail-pruned");
        publish(&mut store);
        let claim = leased(&mut store, json!({}), NOW);
        store
            .begin_email_delivery(&claim, "keeper", ID, NOW)
            .unwrap();
        // Being sent by the worker that holds the step: left alone.
        assert_eq!(store.tend_email_receipts(NOW + 1).unwrap(), (0, 0));
        assert_eq!(store.unconfirmed_email_deliveries().unwrap(), (1, 0));
        // The step is no longer anybody's (a cancelled run): what became of
        // the message is not known, and it says so.
        store
            .connection
            .execute(
                "UPDATE steps SET state='cancelled' WHERE run_id=?1 AND node_id='fetch'",
                [claim.run_id],
            )
            .unwrap();
        assert_eq!(store.unconfirmed_email_deliveries().unwrap(), (0, 1));
        assert_eq!(store.tend_email_receipts(NOW + 2).unwrap(), (1, 0));
        let receipt = store
            .email_receipt(claim.run_id, &claim.node.id)
            .unwrap()
            .unwrap();
        assert_eq!(
            (receipt.state.as_str(), receipt.settled_at),
            ("unknown", Some(NOW + 2))
        );
        store
            .connection
            .execute_batch("PRAGMA foreign_keys=OFF; DELETE FROM runs; PRAGMA foreign_keys=ON;")
            .unwrap();
        assert_eq!(store.tend_email_receipts(NOW + 3).unwrap(), (0, 1));
        assert!(
            store
                .email_receipt(claim.run_id, &claim.node.id)
                .unwrap()
                .is_none()
        );
    }

    fn id_of(envelope: &Envelope) -> String {
        message_id(42, "mail", envelope, "paid")
    }

    #[test]
    fn every_attempt_of_a_step_names_the_same_message() {
        let envelope = Envelope {
            url_env: Some("MAIL_URL".into()),
            from: "shop@example.com".into(),
            to: vec!["a@example.org".into(), "b@example.org".into()],
            cc: Vec::new(),
            bcc: Vec::new(),
            reply_to: None,
            subject: "Order 7".into(),
        };
        // The id a message had before copies and a reply address existed.
        assert_eq!(
            id_of(&envelope),
            "<reddington.42.mail.c2542d27f992ce34@example.com>"
        );
        // Who else gets it, and where an answer goes, make it another message.
        let mut seen = vec![id_of(&envelope)];
        for other in [
            Envelope {
                cc: vec!["c@example.org".into()],
                ..envelope.clone()
            },
            Envelope {
                bcc: vec!["c@example.org".into()],
                ..envelope.clone()
            },
            Envelope {
                reply_to: Some("c@example.org".into()),
                ..envelope.clone()
            },
            Envelope {
                cc: vec!["c@example.org".into()],
                bcc: vec!["d@example.org".into()],
                ..envelope.clone()
            },
            Envelope {
                cc: vec!["c@example.org".into(), "d@example.org".into()],
                ..envelope.clone()
            },
        ] {
            let id = id_of(&other);
            assert!(!seen.contains(&id), "{id}");
            seen.push(id);
        }
        let id = message_id(42, "mail", &envelope, "paid");
        assert_eq!(id, message_id(42, "mail", &envelope, "paid"));
        assert!(
            id.starts_with("<reddington.42.mail.") && id.ends_with("@example.com>"),
            "{id}"
        );
        assert_eq!(id.len(), "<reddington.42.mail.@example.com>".len() + 16);
        // Another run, another step, other words or another reader: another message.
        assert_ne!(id, message_id(43, "mail", &envelope, "paid"));
        assert_ne!(id, message_id(42, "mail2", &envelope, "paid"));
        assert_ne!(id, message_id(42, "mail", &envelope, "unpaid"));
        let other = Envelope {
            to: vec!["a@example.org".into()],
            ..envelope.clone()
        };
        assert_ne!(id, message_id(42, "mail", &other, "paid"));
        // Nothing of a step's name can end the header line or leave the brackets.
        let odd = message_id(1, "a b>\r\nBcc: x@y", &envelope, "");
        assert!(
            odd.starts_with("<reddington.1.abBccxy.") && !odd.contains(['\r', '\n', ' ']),
            "{odd}"
        );
    }
}
