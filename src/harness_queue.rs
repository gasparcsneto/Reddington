//! Bounded, process-local FIFO of explicitly requested ACP follow-up turns.
//! A queued prompt is not a chat message until the ordinary admission commits.
use super::{background_running, harness_of, operator, running};
use crate::identity::{self, Access};
use crate::{ApiResult, Store, db, now_ms};
use axum::extract::{DefaultBodyLimit, Path, State};
use axum::http::StatusCode;
use axum::routing::{delete, get};
use axum::{Extension, Json, Router};
use reddington::access_roles::StudioRole;
use reddington::model::Error;
use reddington::model_providers::{ModelProvider, ProviderKind, contains_secret_material};
use serde::Deserialize;
use serde_json::{Value, json};
use std::collections::{HashMap, VecDeque};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::Duration;

const MAX_THREADS: usize = 64;
const MAX_PENDING: usize = 8;
const MAX_RECENT: usize = 8;
const MAX_PROMPT: usize = 8 * 1024;
const CONFIG_CHANGED: &str =
    "the queued prompt's provider revision or permission mode changed; submit it again";

pub(super) fn routes() -> Router<Store> {
    Router::new()
        .route(
            "/api/chat/sessions/{id}/harness/queue",
            get(read)
                .post(enqueue)
                .layer(DefaultBodyLimit::max(16 * 1024)),
        )
        .route(
            "/api/chat/sessions/{id}/harness/queue/{item}",
            delete(cancel)
                .patch(edit)
                .layer(DefaultBodyLimit::max(16 * 1024)),
        )
}

#[derive(Clone)]
pub(crate) struct Claim {
    id: String,
    pub(crate) content: String,
    pub(crate) access: Access,
    actor: (String, String),
    // Retain the exact non-secret registry snapshot, including revision.
    provider: ModelProvider,
    permission_mode: String,
    created_ms: i64,
    starting: bool,
}

impl Claim {
    fn matches_configuration(&self, provider: Option<&ModelProvider>, mode: &str) -> bool {
        provider.is_some_and(|provider| {
            provider.enabled && provider.kind == ProviderKind::Acp && provider == &self.provider
        }) && mode == self.permission_mode
    }

    fn view(&self) -> Value {
        json!({
            "id": self.id,
            "content": self.content,
            "by": self.actor.0,
            "created_ms": self.created_ms,
            "state": if self.starting {"starting"} else {"queued"},
        })
    }
}

#[derive(Default)]
struct ThreadQueue {
    items: VecDeque<Claim>,
    recent: VecDeque<Value>,
    driver: bool,
    touched_ms: i64,
}

impl ThreadQueue {
    fn record(
        &mut self,
        item: &Claim,
        state: &str,
        message_id: Option<&str>,
        reason: Option<&str>,
    ) {
        if self.recent.len() == MAX_RECENT {
            self.recent.pop_front();
        }
        self.recent.push_back(json!({
            "id": item.id,
            "by": item.actor.0,
            "state": state,
            "message_id": message_id,
            "reason": reason,
        }));
        self.touched_ms = now_ms();
    }

    fn prune_revoked(&mut self) {
        let mut kept = VecDeque::new();
        while let Some(item) = self.items.pop_front() {
            if !item.starting && !item.access.active() {
                self.record(
                    &item,
                    "cancelled",
                    None,
                    Some("the original login expired or was revoked"),
                );
            } else {
                kept.push_back(item);
            }
        }
        self.items = kept;
    }

    fn can_edit(&self, index: usize, actor: &str, role: StudioRole) -> bool {
        self.items.get(index).is_some_and(|item| {
            role >= StudioRole::Editor
                && !item.starting
                && item.access.active()
                && item.actor.0 == actor
        })
    }

    fn can_move(&self, index: usize, target: usize, actor: &str, role: StudioRole) -> bool {
        self.items
            .get(index)
            .zip(self.items.get(target))
            .is_some_and(|(item, neighbor)| {
                !item.starting
                    && !neighbor.starting
                    && item.access.active()
                    && (role == StudioRole::Owner
                        || (role == StudioRole::Editor
                            && item.actor.0 == actor
                            && neighbor.actor.0 == actor))
            })
    }

    fn update(
        &mut self,
        index: usize,
        actor: &str,
        role: StudioRole,
        change: QueueChange,
    ) -> Result<(), Error> {
        let item = self.items.get(index).ok_or(Error::NotFound)?;
        if item.starting {
            return Err(Error::Conflict(
                "this queued prompt is being admitted".into(),
            ));
        }
        if !item.access.active() {
            return Err(Error::Conflict(
                "the queued prompt's original login is no longer active".into(),
            ));
        }
        match change {
            QueueChange::Content(content) => {
                // An owner may cancel/reorder another person's item, never
                // replace what will execute under that person's authority.
                if !self.can_edit(index, actor, role) {
                    return Err(Error::Forbidden);
                }
                self.items[index].content = content;
            }
            QueueChange::Move(direction) => {
                let target = direction.target(index, self.items.len()).ok_or_else(|| {
                    Error::Conflict("the queued prompt is already at that end".into())
                })?;
                if self.items[target].starting {
                    return Err(Error::Conflict(
                        "the adjacent queued prompt is being admitted".into(),
                    ));
                }
                if !self.can_move(index, target, actor, role) {
                    return Err(Error::Forbidden);
                }
                self.items.swap(index, target);
            }
        }
        self.touched_ms = now_ms();
        Ok(())
    }

    fn view(&self, access: &Access) -> Value {
        let role = access.studio_role();
        json!({
            "items": self.items.iter().enumerate().map(|(index, item)| {
                let mut value = item.view();
                value["can_cancel"] = json!(!item.starting && access.active()
                    && (role == Some(StudioRole::Owner)
                        || (role == Some(StudioRole::Editor) && access.actor() == item.actor.0)));
                if let Some(role) = role.filter(|_| access.active()) {
                    let actor = access.actor();
                    value["can_edit"] = json!(self.can_edit(index, actor, role));
                    value["can_move_up"] = json!(Direction::Up.target(index, self.items.len())
                        .is_some_and(|target| self.can_move(index, target, actor, role)));
                    value["can_move_down"] = json!(Direction::Down.target(index, self.items.len())
                        .is_some_and(|target| self.can_move(index, target, actor, role)));
                }
                value
            }).collect::<Vec<_>>(),
            "recent": self.recent,
            "driver": self.driver,
            "capacity": MAX_PENDING,
            "persistent": false,
        })
    }
}

fn queues() -> &'static Mutex<HashMap<String, ThreadQueue>> {
    static QUEUES: OnceLock<Mutex<HashMap<String, ThreadQueue>>> = OnceLock::new();
    QUEUES.get_or_init(Default::default)
}

pub(crate) fn pending(thread: &str) -> bool {
    queues()
        .lock()
        .unwrap()
        .get(thread)
        .is_some_and(|queue| !queue.items.is_empty())
}

pub(super) fn view(thread: &str, access: &Access) -> Value {
    queues().lock().unwrap().get(thread).map_or_else(
        || ThreadQueue::default().view(access),
        |queue| queue.view(access),
    )
}

/// Called only for a deleted thread, after the deletion has refused pending
/// entries. No retained queue content or authority belongs to that thread now.
pub(super) fn forget(thread: &str) {
    queues().lock().unwrap().remove(thread);
}

fn push(thread: &str, item: Claim) -> Result<(Value, bool), Error> {
    let mut queues = queues().lock().unwrap();
    if !queues.contains_key(thread) && queues.len() >= MAX_THREADS {
        let idle = queues
            .iter()
            .filter(|(_, queue)| !queue.driver && queue.items.is_empty())
            .min_by_key(|(_, queue)| queue.touched_ms)
            .map(|(id, _)| id.clone());
        if let Some(id) = idle {
            queues.remove(&id);
        } else {
            return Err(Error::Conflict(
                "too many active harness prompt queues".into(),
            ));
        }
    }
    let queue = queues.entry(thread.to_owned()).or_default();
    if queue.items.len() >= MAX_PENDING {
        return Err(Error::Conflict("this harness prompt queue is full".into()));
    }
    let view = item.view();
    queue.items.push_back(item);
    queue.touched_ms = now_ms();
    let start = !queue.driver;
    queue.driver = true;
    Ok((view, start))
}

/// Admission runs under the store lock, just like an ordinary send. The
/// queue head stays fenced through message insertion; only this internal
/// claim may pass ahead of other queued requests.
pub(crate) fn validate(
    thread: &str,
    claim: &Claim,
    provider: Option<&ModelProvider>,
    permission_mode: &str,
) -> Result<(), Error> {
    let queues = queues().lock().unwrap();
    let first = queues.get(thread).and_then(|queue| queue.items.front());
    if !first.is_some_and(|first| first.starting && first.id == claim.id) {
        return Err(Error::Conflict(
            "the queued prompt is no longer first".into(),
        ));
    }
    if !claim.access.active() {
        return Err(Error::Forbidden);
    }
    if !claim.matches_configuration(provider, permission_mode) {
        return Err(Error::Conflict(CONFIG_CHANGED.into()));
    }
    Ok(())
}

/// One driver per thread, not one executor per prompt. Keep the queue head
/// present until admission succeeds or is refused. We never retry a prompt
/// after an uncertain admission; the durable turn receipt, if any, owns it.
async fn drain(store: Store, thread: String) {
    loop {
        let active = running(&thread);
        let claim = {
            let mut queues = queues().lock().unwrap();
            let Some(queue) = queues.get_mut(&thread) else {
                return;
            };
            queue.prune_revoked();
            if queue.items.is_empty() {
                queue.driver = false;
                return;
            }
            if active {
                None
            } else {
                let first = queue.items.front_mut().expect("nonempty queue");
                first.starting = true;
                Some(first.clone())
            }
        };
        let Some(claim) = claim else {
            tokio::time::sleep(Duration::from_millis(100)).await;
            continue;
        };
        let result = crate::REQUEST_ACTOR
            .scope(
                claim.actor.clone(),
                crate::studio_chat_api::launch_queued(store.clone(), thread.clone(), claim.clone()),
            )
            .await;
        let mut queues = queues().lock().unwrap();
        if let Some(queue) = queues.get_mut(&thread)
            && queue
                .items
                .front()
                .is_some_and(|item| item.id == claim.id && item.starting)
        {
            queue.items.pop_front();
            match result {
                Ok(message) => queue.record(&claim, "admitted", Some(&message), None),
                Err(error) => {
                    let (state, reason) = match &error.0 {
                        Error::Forbidden => {
                            ("cancelled", "the original login expired or was revoked")
                        }
                        Error::Conflict(reason) if reason == CONFIG_CHANGED => {
                            ("failed", CONFIG_CHANGED)
                        }
                        _ => (
                            "failed",
                            "the queued prompt was not admitted; check the thread before submitting again",
                        ),
                    };
                    queue.record(&claim, state, None, Some(reason));
                }
            }
        }
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct QueueBody {
    content: String,
}

fn valid_prompt(content: &str) -> bool {
    !content.is_empty()
        && content.len() <= MAX_PROMPT
        && !content
            .chars()
            .any(|ch| ch.is_control() && !matches!(ch, '\n' | '\r' | '\t'))
        && !contains_secret_material(content)
}

async fn enqueue(
    State(store): State<Store>,
    Extension(identity): Extension<identity::Config>,
    Extension(access): Extension<Access>,
    Path(thread): Path<String>,
    Json(body): Json<QueueBody>,
) -> ApiResult<(StatusCode, Json<Value>)> {
    let actor = operator(&access, &identity)?;
    let role = access.studio_role().ok_or(Error::Forbidden)?;
    let content = body.content.trim().to_owned();
    if !valid_prompt(&content) {
        return Err(Error::Invalid(
            "queued prompt is empty, too large or contains secret material".into(),
        )
        .into());
    }
    let (queued, start) = db(store.clone(), {
        let thread = thread.clone();
        move |store| {
            if !access.active() || role < StudioRole::Editor {
                return Err(Error::Forbidden);
            }
            if !background_running(&thread) && !pending(&thread) {
                return Err(Error::Conflict(
                    "queue a prompt only while a background harness turn or its queue is active"
                        .into(),
                ));
            }
            let session = store.chat_session(&thread)?;
            let provider = session
                .provider_id
                .as_ref()
                .filter(|_| session.mode == "direct_model")
                .and_then(|id| store.model_provider(id).ok())
                .filter(|provider| provider.enabled && provider.kind == ProviderKind::Acp)
                .ok_or_else(|| Error::Invalid("this thread has no enabled ACP provider".into()))?;
            harness_of(&provider)?;
            let mode = store
                .harness_thread(&thread)?
                .map_or_else(|| "manual".to_owned(), |row| row.permission_mode);
            static NEXT: AtomicU64 = AtomicU64::new(1);
            let now = now_ms();
            push(
                &thread,
                Claim {
                    id: format!("queued-{now}-{}", NEXT.fetch_add(1, Ordering::Relaxed)),
                    content,
                    access,
                    actor: (actor, role.as_str().to_owned()),
                    provider,
                    permission_mode: mode,
                    created_ms: now,
                    starting: false,
                },
            )
        }
    })
    .await?;
    if start {
        tokio::spawn(drain(store, thread));
    }
    Ok((StatusCode::ACCEPTED, Json(queued)))
}

async fn read(
    State(store): State<Store>,
    Extension(identity): Extension<identity::Config>,
    Extension(access): Extension<Access>,
    Path(thread): Path<String>,
) -> ApiResult<Json<Value>> {
    operator(&access, &identity)?;
    db(store, move |store| {
        store.chat_session(&thread)?;
        Ok(view(&thread, &access))
    })
    .await
    .map(Json)
}

#[derive(Clone, Copy, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Direction {
    Up,
    Down,
}

impl Direction {
    fn target(self, index: usize, len: usize) -> Option<usize> {
        match self {
            Self::Up => index.checked_sub(1),
            Self::Down => index.checked_add(1).filter(|target| *target < len),
        }
    }
}

enum QueueChange {
    Content(String),
    Move(Direction),
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct EditBody {
    content: Option<String>,
    #[serde(rename = "move")]
    direction: Option<Direction>,
}

impl EditBody {
    fn change(self) -> Result<QueueChange, Error> {
        match (self.content, self.direction) {
            (Some(content), None) if valid_prompt(content.trim()) => {
                Ok(QueueChange::Content(content.trim().to_owned()))
            }
            (None, Some(direction)) => Ok(QueueChange::Move(direction)),
            _ => Err(Error::Invalid(
                "provide one valid queued prompt or one move (up/down)".into(),
            )),
        }
    }
}

async fn edit(
    State(store): State<Store>,
    Extension(identity): Extension<identity::Config>,
    Extension(access): Extension<Access>,
    Path((thread, id)): Path<(String, String)>,
    Json(body): Json<EditBody>,
) -> ApiResult<Json<Value>> {
    let actor = operator(&access, &identity)?;
    let role = access.studio_role().ok_or(Error::Forbidden)?;
    let change = body.change()?;
    db(store, move |store| {
        store.chat_session(&thread)?;
        if !access.active() {
            return Err(Error::Forbidden);
        }
        let mut queues = queues().lock().unwrap();
        let queue = queues.get_mut(&thread).ok_or(Error::NotFound)?;
        let index = queue
            .items
            .iter()
            .position(|item| item.id == id)
            .ok_or(Error::NotFound)?;
        queue.update(index, &actor, role, change)?;
        Ok(queue.view(&access))
    })
    .await
    .map(Json)
}

async fn cancel(
    State(store): State<Store>,
    Extension(identity): Extension<identity::Config>,
    Extension(access): Extension<Access>,
    Path((thread, id)): Path<(String, String)>,
) -> ApiResult<StatusCode> {
    let actor = operator(&access, &identity)?;
    let owner = access.studio_role() == Some(StudioRole::Owner);
    db(store, move |store| {
        store.chat_session(&thread)?;
        if !access.active() {
            return Err(Error::Forbidden);
        }
        let mut queues = queues().lock().unwrap();
        let queue = queues.get_mut(&thread).ok_or(Error::NotFound)?;
        let index = queue
            .items
            .iter()
            .position(|item| item.id == id)
            .ok_or(Error::NotFound)?;
        let item = &queue.items[index];
        if !owner && item.actor.0 != actor {
            return Err(Error::Forbidden);
        }
        if item.starting {
            return Err(Error::Conflict(
                "the queued prompt is being admitted; stop its turn once started".into(),
            ));
        }
        let item = queue.items.remove(index).expect("matching queue item");
        queue.record(&item, "cancelled", None, Some("cancelled before admission"));
        Ok(())
    })
    .await?;
    Ok(StatusCode::NO_CONTENT)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;
    use std::sync::atomic::AtomicBool;

    fn test_provider() -> ModelProvider {
        ModelProvider {
            id: "provider".into(),
            name: "Fixture".into(),
            kind: ProviderKind::Acp,
            classification: reddington::model_providers::Classification::Standard,
            locality: reddington::model_providers::Locality::Local,
            model_id: "harness".into(),
            base_url: None,
            context_window: None,
            api_key_env: None,
            secret_required: false,
            secret_configured: false,
            enabled: true,
            builtin: false,
            harness: Some("fixture".into()),
            revision: 1,
            created_ms: 1,
            updated_ms: 1,
            input_cost_per_1m: 0.0,
            output_cost_per_1m: 0.0,
        }
    }

    #[test]
    fn queue_rejects_changed_provider_revision_or_identity() {
        let claim = Claim {
            id: "queued-test".into(),
            content: "original".into(),
            access: Access::for_test(Arc::new(AtomicBool::new(false))),
            actor: ("owner".into(), "owner".into()),
            provider: test_provider(),
            permission_mode: "manual".into(),
            created_ms: 1,
            starting: true,
        };
        let mut current = test_provider();
        assert!(claim.matches_configuration(Some(&current), "manual"));
        assert!(!claim.matches_configuration(Some(&current), "auto"));
        current.revision += 1;
        assert!(!claim.matches_configuration(Some(&current), "manual"));
        current = test_provider();
        current.created_ms += 1;
        assert!(!claim.matches_configuration(Some(&current), "manual"));
        current = test_provider();
        current.classification = reddington::model_providers::Classification::Abliterated;
        assert!(!claim.matches_configuration(Some(&current), "manual"));
    }

    #[test]
    fn queue_edits_never_change_another_origin_or_displace_a_starting_item() {
        let revoked = Arc::new(AtomicBool::new(false));
        let make = |id: &str, actor: &str| Claim {
            id: id.into(),
            content: "original".into(),
            access: Access::for_test(revoked.clone()),
            actor: (actor.into(), "editor".into()),
            provider: test_provider(),
            permission_mode: "manual".into(),
            created_ms: 1,
            starting: false,
        };
        let mut queue = ThreadQueue::default();
        queue.items.extend([
            make("one", "owner"),
            make("two", "editor"),
            make("three", "editor"),
        ]);
        assert!(
            queue
                .update(
                    1,
                    "owner",
                    StudioRole::Owner,
                    QueueChange::Content("other".into())
                )
                .is_err()
        );
        assert!(
            queue
                .update(
                    1,
                    "editor",
                    StudioRole::Editor,
                    QueueChange::Move(Direction::Up)
                )
                .is_err()
        );
        queue
            .update(
                2,
                "editor",
                StudioRole::Editor,
                QueueChange::Move(Direction::Up),
            )
            .unwrap();
        assert_eq!(queue.items[1].id, "three");
        queue
            .update(
                1,
                "editor",
                StudioRole::Editor,
                QueueChange::Content("changed".into()),
            )
            .unwrap();
        assert_eq!(queue.items[1].content, "changed");
        assert_eq!(queue.items[1].actor.0, "editor");
        queue.items[0].starting = true;
        assert!(
            queue
                .update(
                    1,
                    "owner",
                    StudioRole::Owner,
                    QueueChange::Move(Direction::Up)
                )
                .is_err()
        );
        assert_eq!(queue.items[0].id, "one");
        queue.items[0].starting = false;
        queue
            .update(
                1,
                "owner",
                StudioRole::Owner,
                QueueChange::Move(Direction::Up),
            )
            .unwrap();
        assert_eq!(queue.items[0].id, "three");
    }

    #[test]
    fn bounded_fifo_prunes_revocation_and_rejects_overtaking() {
        let revoked = Arc::new(AtomicBool::new(false));
        let make = |n| Claim {
            id: format!("item-{n}"),
            content: "hello".into(),
            access: Access::for_test(revoked.clone()),
            actor: ("test-owner".into(), "owner".into()),
            provider: test_provider(),
            permission_mode: "manual".into(),
            created_ms: 1,
            starting: false,
        };
        let thread = "chat-0000000000000118";
        assert!(push(thread, make(0)).unwrap().1);
        for n in 1..MAX_PENDING {
            assert!(!push(thread, make(n)).unwrap().1);
        }
        assert!(push(thread, make(MAX_PENDING)).is_err());
        assert!(pending(thread));
        assert!(validate(thread, &make(1), None, "manual").is_err());
        revoked.store(true, Ordering::SeqCst);
        {
            let mut queues = queues().lock().unwrap();
            let queue = queues.get_mut(thread).unwrap();
            assert_eq!(queue.items[0].id, "item-0");
            queue.prune_revoked();
            assert!(queue.items.is_empty());
            assert_eq!(queue.recent.len(), MAX_PENDING);
        }
        forget(thread);
        assert!(!pending(thread));
        assert!(!valid_prompt(""));
        assert!(!valid_prompt("a\0b"));
        assert!(!valid_prompt(&"a".repeat(MAX_PROMPT + 1)));
    }
}
