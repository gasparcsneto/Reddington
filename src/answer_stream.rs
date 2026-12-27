//! The answer of a published workflow, sent while the model is still writing it.
//!
//! `stream: true` on the OpenAI-compatible route used to send the whole
//! answer in one frame when the run ended. When a workflow ends in one model
//! node, that node's text is the answer and can be sent as it arrives. Two
//! rules keep the stream equal to what a caller without `stream` reads:
//!
//! - Text is sent only up to the last whole word. The answer is redacted
//!   word by word (`redact_secrets`), and a word that is still growing cannot
//!   be judged yet.
//! - When the run ends, the stored answer decides. What is still missing is
//!   sent; if what was sent is not how the stored answer begins, the stream
//!   ends with an error instead of a stop. Nothing sent is ever taken back,
//!   so nothing is sent that the stored answer might not begin with: a second
//!   attempt of the node or lost live text stops the live part.

use crate::model::{NodeKind, Workflow};
use crate::workspace_knowledge::redact_secrets;

/// The longest text sent live. A longer answer still arrives whole: its rest
/// comes when the run ends.
const MAX_LIVE: usize = 262_144;

/// The node whose live text is the answer: the only node nothing follows,
/// when it is a model node that writes `reply` and has no output schema (a
/// schema may rewrite the reply after it streamed). A workflow that can take
/// one branch or another has none: a node whose chosen branch leads nowhere
/// answers too, and which one does is only known when the run ends.
pub fn answer_node(workflow: &Workflow) -> Option<&str> {
    let branches = workflow.nodes.iter().any(|node| {
        matches!(node.kind, NodeKind::Condition | NodeKind::Switch)
            || !matches!(
                node.on_error,
                None | Some(crate::workflow_resilience::OnError::Fail)
            )
    });
    if branches {
        return None;
    }
    let mut last = workflow
        .nodes
        .iter()
        .filter(|node| !workflow.edges.iter().any(|edge| edge.from == node.id));
    let node = last.next()?;
    if last.next().is_some() || node.kind != NodeKind::Llm || node.output_schema.is_some() {
        return None;
    }
    let binding = node.model.as_ref()?;
    (binding.output_key() == "reply").then_some(node.id.as_str())
}

/// What was sent is not how the stored answer begins.
#[derive(Debug, PartialEq, Eq)]
pub struct Changed;

/// The live text of the answer node on its way to a caller.
#[derive(Debug, Default)]
pub struct AnswerStream {
    /// What the node has written so far.
    raw: String,
    /// What the caller has been sent: always the beginning of `raw`, redacted.
    sent: String,
    stopped: bool,
}

impl AnswerStream {
    /// More text of the node. Answers with what may be sent now, if anything.
    pub fn push(&mut self, delta: &str) -> Option<String> {
        if self.stopped {
            return None;
        }
        if self.raw.len() + delta.len() > MAX_LIVE {
            self.stopped = true;
            return None;
        }
        self.raw.push_str(delta);
        // Up to the last whole word, without the whitespace after it: the last
        // word may still grow, and the stored answer may end before trailing
        // whitespace.
        let (at, _) = self
            .raw
            .char_indices()
            .rev()
            .find(|(_, c)| c.is_whitespace())?;
        let safe = redact_secrets(self.raw[..at].trim_end());
        let Some(fresh) = safe.strip_prefix(self.sent.as_str()) else {
            self.stopped = true;
            return None;
        };
        if fresh.is_empty() {
            return None;
        }
        let fresh = fresh.to_owned();
        self.sent = safe;
        Some(fresh)
    }

    /// The node began another attempt: its text starts over. Before anything
    /// was sent that is harmless; after, the live part ends.
    pub fn restart(&mut self) {
        if self.sent.is_empty() {
            self.raw.clear();
        } else {
            self.stopped = true;
        }
    }

    /// Live text was lost on the way: what follows is no longer the beginning.
    pub fn lost(&mut self) {
        self.stopped = true;
    }

    /// What the caller has been sent so far.
    pub fn sent(&self) -> &str {
        &self.sent
    }

    /// The run ended with `answer` stored. Answers with what is left to send.
    pub fn finish(self, answer: &str) -> Result<String, Changed> {
        answer
            .strip_prefix(self.sent.as_str())
            .map(str::to_owned)
            .ok_or(Changed)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn workflow(value: serde_json::Value) -> Workflow {
        serde_json::from_value(value).unwrap()
    }

    fn model(id: &str) -> serde_json::Value {
        json!({"id": id, "kind": "llm", "model": {"provider_id": "local", "prompt": "{{input.prompt}}"}})
    }

    fn flow(nodes: Vec<serde_json::Value>, edges: &[(&str, &str)]) -> Workflow {
        let mut all =
            vec![json!({"id": "start", "kind": "trigger", "trigger": {"trigger_type": "manual"}})];
        all.extend(nodes);
        workflow(json!({
            "schema_version": 26, "id": "w", "name": "w", "nodes": all,
            "edges": edges.iter().map(|(from, to)| json!({"from": from, "to": to})).collect::<Vec<_>>(),
        }))
    }

    #[test]
    fn the_answer_node_is_the_only_last_node_when_it_is_a_plain_model_node() {
        assert_eq!(
            answer_node(&flow(vec![model("ask")], &[("start", "ask")])),
            Some("ask")
        );
        // A node after the model node writes the answer instead.
        let shaped = json!({"id": "shape", "kind": "set", "fields": {"done": true}});
        assert_eq!(
            answer_node(&flow(
                vec![model("ask"), shaped.clone()],
                &[("start", "ask"), ("ask", "shape")]
            )),
            None
        );
        // Two last nodes: which one answers is decided when the run ends.
        assert_eq!(
            answer_node(&flow(
                vec![model("ask"), model("also")],
                &[("start", "ask"), ("start", "also")]
            )),
            None
        );
        // Another field, or a schema that may rewrite the reply.
        let mut other = model("ask");
        other["model"]["output_field"] = json!("summary");
        assert_eq!(answer_node(&flow(vec![other], &[("start", "ask")])), None);
        let mut schema = model("ask");
        schema["output_schema"] =
            json!({"type": "object", "properties": {"reply": {"type": "string"}}});
        let mut with_schema = flow(vec![model("ask")], &[("start", "ask")]);
        with_schema.nodes[1].output_schema = Some(schema["output_schema"].clone());
        assert_eq!(answer_node(&with_schema), None);
        // A workflow that can take one branch or another.
        let mut continues = model("ask");
        continues["on_error"] = json!("continue");
        assert_eq!(
            answer_node(&flow(vec![continues], &[("start", "ask")])),
            None
        );
        let mut fails = model("ask");
        fails["on_error"] = json!("fail");
        assert_eq!(
            answer_node(&flow(vec![fails], &[("start", "ask")])),
            Some("ask")
        );
        let mut branching = flow(vec![model("ask")], &[("start", "ask")]);
        branching.nodes[0].kind = NodeKind::Condition;
        assert_eq!(answer_node(&branching), None);
        // No model node at the end.
        assert_eq!(
            answer_node(&flow(vec![shaped], &[("start", "shape")])),
            None
        );
    }

    fn sent_in(chunks: &[&str]) -> (Vec<String>, AnswerStream) {
        let mut stream = AnswerStream::default();
        let out = chunks
            .iter()
            .filter_map(|chunk| stream.push(chunk))
            .collect();
        (out, stream)
    }

    #[test]
    fn only_whole_words_are_sent_and_the_end_sends_the_rest() {
        let (out, stream) = sent_in(&["  Hel", "lo", " wor", "ld, how", " are ", "you", "?\n"]);
        assert_eq!(out, ["  Hello", " world,", " how are", " you?"]);
        assert_eq!(stream.sent(), "  Hello world, how are you?");
        // Whitespace is the answer's too: the end sends what follows the last word.
        assert_eq!(
            stream.finish("  Hello world, how are you?\n"),
            Ok("\n".into())
        );
        let (out, stream) = sent_in(&["One two", " thr"]);
        assert_eq!(out, ["One", " two"]);
        assert_eq!(stream.finish("One two three."), Ok(" three.".into()));
        // Nothing arrived live: the whole answer is sent, as written.
        assert_eq!(
            AnswerStream::default().finish("  whole "),
            Ok("  whole ".into())
        );
        // One word and no whitespace yet: nothing is sent.
        let (out, stream) = sent_in(&["Supercalifragilistic"]);
        assert!(out.is_empty());
        assert_eq!(
            stream.finish("Supercalifragilistic"),
            Ok("Supercalifragilistic".into())
        );
    }

    #[test]
    fn a_secret_split_across_chunks_is_never_sent() {
        for chunks in [
            &["The key is sk", "-abc123def456 and", " more"][..],
            &["The key is s", "k", "-", "abc123def456", " and more "][..],
            &[
                "Use Authorization: Bea",
                "rer tok",
                "en-9 here\nnext line ok ",
            ][..],
            &["Send Bearer", " ", "tok-12345", " now "][..],
            &["ghp", "_abcdefgh", " x "][..],
        ] {
            let whole: String = chunks.concat();
            let stored = redact_secrets(&whole);
            let (out, stream) = sent_in(chunks);
            let live = out.concat();
            for secret in ["abc123def456", "en-9", "tok-12345", "abcdefgh"] {
                assert!(!live.contains(secret), "{secret} was sent live: {live}");
            }
            assert!(
                stored.starts_with(&live),
                "{live:?} is not how {stored:?} begins"
            );
            let rest = stream.finish(&stored).unwrap();
            assert_eq!(format!("{live}{rest}"), stored);
        }
    }

    #[test]
    fn every_way_of_cutting_a_text_sends_the_stored_answer() {
        let text = "Plain words first. Then sk-live-0011223344 and Authorization: Bearer abc.def\n\
                    a new line, api_key=zzz999 inline; ghp_tokentoken done.  Two  spaces\tand a tab. Fim: ação é útil.";
        let stored = redact_secrets(text);
        assert!(stored.contains("[redacted]") && !stored.contains("0011223344"));
        let chars: Vec<char> = text.chars().collect();
        for size in 1..=9 {
            for offset in 0..size {
                let mut stream = AnswerStream::default();
                let mut live = String::new();
                let mut at = 0;
                let mut step = offset.max(1);
                while at < chars.len() {
                    let end = (at + step).min(chars.len());
                    let chunk: String = chars[at..end].iter().collect();
                    if let Some(fresh) = stream.push(&chunk) {
                        live.push_str(&fresh);
                        assert!(
                            stored.starts_with(&live),
                            "size {size} offset {offset}: {live:?}"
                        );
                    }
                    at = end;
                    step = size;
                }
                assert!(!live.is_empty());
                let rest = stream.finish(&stored).unwrap();
                assert_eq!(
                    format!("{live}{rest}"),
                    stored,
                    "size {size} offset {offset}"
                );
            }
        }
    }

    #[test]
    fn what_was_sent_is_never_taken_back() {
        // A second attempt before anything was sent starts over.
        let mut stream = AnswerStream::default();
        assert_eq!(stream.push("Firs"), None);
        stream.restart();
        assert_eq!(stream.push("Second try "), Some("Second try".into()));
        assert_eq!(stream.finish("Second try works"), Ok(" works".into()));
        // After something was sent, the live part ends; the end tells whether it still fits.
        let mut stream = AnswerStream::default();
        assert_eq!(stream.push("First try "), Some("First try".into()));
        stream.restart();
        assert_eq!(stream.push("Other words "), None);
        assert_eq!(stream.finish("Other words entirely"), Err(Changed));
        let mut stream = AnswerStream::default();
        assert_eq!(stream.push("Same start "), Some("Same start".into()));
        stream.restart();
        assert_eq!(stream.finish("Same start again"), Ok(" again".into()));
        // Lost text stops the live part even before anything was sent.
        let mut stream = AnswerStream::default();
        stream.lost();
        assert_eq!(stream.push("tail of a text "), None);
        assert_eq!(stream.finish("The whole text"), Ok("The whole text".into()));
        // A stored answer that was rewritten after it streamed.
        let mut stream = AnswerStream::default();
        stream.push("{\"a\": 1} ");
        assert_eq!(stream.finish("{\"a\":1}"), Err(Changed));
    }

    #[test]
    fn a_very_long_answer_stops_being_sent_live() {
        let mut stream = AnswerStream::default();
        let word = "word ".repeat(1_000);
        let mut live = 0;
        for _ in 0..60 {
            live += stream.push(&word).map_or(0, |fresh| fresh.len());
        }
        assert!(live > 0 && live <= MAX_LIVE);
        let stored = "word ".repeat(60_000);
        let rest = stream.finish(stored.trim_end()).unwrap();
        assert_eq!(live + rest.len(), stored.trim_end().len());
    }
}
