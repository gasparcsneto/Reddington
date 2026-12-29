use axum::Json;
use axum::extract::{Extension, FromRequestParts, MatchedPath, Path, Request, State};
use axum::http::{HeaderMap, StatusCode, header};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};
use reddington::access_roles::StudioRole;
use reddington::delegation::{DelegationAuthority, DelegationScope};
use reddington::mcp_approval::Scope;
use reddington::memory_sharing::MemoryMember;
use reddington::model::{Error, Result as StoreResult, valid_id};
use reddington::model_turns::ModelTurnLogin;
use reddington::shared_model_turns::SharedTurnLogin;
use reddington::skills::SkillAccess;
use serde::{Deserialize, Serialize};
use serde_json::json;
use sha2::{Digest, Sha256};
use std::collections::{BTreeSet, HashMap, HashSet};
use std::fmt::Write;
use std::fs::File;
use std::io::Read;
use std::io::Write as _;
use std::path::{Path as FilePath, PathBuf};
use std::sync::{
    Arc, Mutex, RwLock,
    atomic::{AtomicBool, Ordering},
};
use std::time::{Duration, Instant};
use subtle::ConstantTimeEq;

const TTL: Duration = Duration::from_secs(1_800);
type DigestBytes = [u8; 32];
pub type Config = Option<Arc<Identity>>;

#[derive(Clone, Copy, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
enum Role {
    /// The owner of the instance. `owner` is accepted as another name for it.
    #[serde(alias = "owner")]
    Operator,
    Editor,
    Viewer,
    Profile,
}

#[derive(Deserialize, Serialize, Clone)]
#[serde(deny_unknown_fields)]
struct Principal {
    id: String,
    role: Role,
    profile: Option<String>,
}

/// What makes an entry of the sign-in file an API key: a token a program
/// sends with every request, in place of a person signing in. Only the
/// SHA-256 of the token is in the file, as for a person.
#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
struct KeyConfig {
    created_ms: i64,
    /// When the key stops working. `None`: until it is removed.
    expires_ms: Option<i64>,
}

/// The longest an API key can be made to last.
pub const MAX_KEY_DAYS: u64 = 3_650;

#[derive(Clone)]
struct Account {
    principal: Principal,
    verifier: DigestBytes,
    /// `Some` for an API key, `None` for a person.
    api_key: Option<KeyConfig>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct AccountConfig {
    id: String,
    role: Role,
    profile: Option<String>,
    token_sha256: String,
    memory_affiliation: Option<String>,
    /// Absent in files written before API keys existed.
    #[serde(default)]
    api_key: Option<KeyConfig>,
}

#[derive(Clone)]
struct Session {
    principal: Principal,
    approval_scope: [u8; 32],
    expires: Instant,
    revoked: Arc<AtomicBool>,
}

impl Session {
    fn active(&self, now: Instant) -> bool {
        !self.revoked.load(Ordering::Acquire) && now < self.expires
    }
}

#[derive(Clone)]
pub struct Access(Option<Session>);

impl Access {
    pub fn profile(&self) -> Option<&str> {
        let session = self.0.as_ref()?;
        session.principal.profile.as_deref()
    }

    pub fn actor(&self) -> &str {
        self.0
            .as_ref()
            .map_or("local-operator", |session| session.principal.id.as_str())
    }

    /// True for the local user and for any signed-in Studio member (owner,
    /// editor or viewer). What a member may do is decided per route by
    /// `authorize`, from `access_roles::required_role`.
    pub fn operator(&self) -> bool {
        self.0
            .as_ref()
            .is_none_or(|session| session.principal.role != Role::Profile)
    }

    /// The Studio role of this request; profile sessions have none.
    pub fn studio_role(&self) -> Option<StudioRole> {
        match self.0.as_ref().map(|session| session.principal.role) {
            None | Some(Role::Operator) => Some(StudioRole::Owner),
            Some(Role::Editor) => Some(StudioRole::Editor),
            Some(Role::Viewer) => Some(StudioRole::Viewer),
            Some(Role::Profile) => None,
        }
    }

    pub fn role_name(&self) -> &'static str {
        self.studio_role().map_or("profile", StudioRole::as_str)
    }

    fn operator_session(&self) -> Option<&Session> {
        self.0.as_ref().filter(|session| {
            session.principal.role == Role::Operator && session.active(Instant::now())
        })
    }

    pub fn authenticated_operator(&self) -> bool {
        self.0.as_ref().is_some_and(|session| {
            session.principal.role != Role::Profile && session.active(Instant::now())
        })
    }

    pub fn approval_scope(&self) -> Option<Scope> {
        self.operator_session().map(|session| Scope {
            operator: session.principal.id.clone(),
            login_scope: session.approval_scope,
        })
    }

    pub fn active(&self) -> bool {
        self.0
            .as_ref()
            .is_none_or(|session| session.active(Instant::now()))
    }

    /// A signed-in owner whose session the test revokes by setting `revoked`.
    #[cfg(test)]
    pub fn for_test(revoked: Arc<AtomicBool>) -> Self {
        Self(Some(Session {
            principal: Principal {
                id: "test-owner".into(),
                role: Role::Operator,
                profile: None,
            },
            approval_scope: [0; 32],
            expires: Instant::now() + Duration::from_secs(3_600),
            revoked,
        }))
    }
}

pub struct Identity {
    /// Studio members can change while the server runs; see `reload_members`.
    accounts: RwLock<HashMap<String, Account>>,
    /// Profile principals are wired into other services at start and never change after it.
    profiles: Vec<String>,
    memory_members: Vec<MemoryMember>,
    sessions: Mutex<HashMap<DigestBytes, Session>>,
    /// Serialises edits of the sign-in file.
    editing: Mutex<()>,
    /// The sign-in file this identity was loaded from, when there is one.
    auth_file: Option<PathBuf>,
}

/// Why a change to the members was not made.
#[derive(Debug, PartialEq, Eq)]
pub enum MemberError {
    Missing,
    /// The caller is no longer a signed-in owner.
    Forbidden,
    Refused(String),
    /// The change was valid but could not be recorded or written; nothing changed.
    Failed(String),
}

/// One change to the members, as it is recorded in the audit log before it is applied.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MemberChange {
    pub actor: String,
    /// `reload`, `role` or `remove`.
    pub action: &'static str,
    pub member: Option<String>,
    pub from_role: Option<String>,
    pub to_role: Option<String>,
    pub added: Vec<String>,
    pub removed: Vec<String>,
    pub changed: Vec<String>,
}

impl MemberChange {
    pub fn is_empty(&self) -> bool {
        self.added.is_empty() && self.removed.is_empty() && self.changed.is_empty()
    }
}

impl From<&str> for MemberError {
    fn from(message: &str) -> Self {
        Self::Refused(message.to_owned())
    }
}

impl From<String> for MemberError {
    fn from(message: String) -> Self {
        Self::Refused(message)
    }
}

const MAX_AUTH_BYTES: u64 = 16_384;

fn auth_path() -> Result<PathBuf, String> {
    std::env::var_os("REDDINGTON_AUTH_FILE")
        .map(PathBuf::from)
        .ok_or_else(|| "sign-in is not configured (REDDINGTON_AUTH_FILE is unset)".to_owned())
}

/// Reads the sign-in file, refusing one that other users of the machine can read.
fn read_auth_file(path: &FilePath) -> Result<Vec<u8>, String> {
    let file =
        File::open(path).map_err(|error| format!("cannot open the sign-in file: {error}"))?;
    let metadata = file
        .metadata()
        .map_err(|error| format!("cannot read the sign-in file: {error}"))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if metadata.permissions().mode() & 0o077 != 0 {
            return Err("operator configuration must have private file permissions".into());
        }
    }
    if !metadata.is_file() || metadata.len() > MAX_AUTH_BYTES {
        return Err("operator configuration must be a regular file of at most 16 KiB".into());
    }
    let mut data = Vec::new();
    file.take(MAX_AUTH_BYTES + 1)
        .read_to_end(&mut data)
        .map_err(|error| format!("cannot read the sign-in file: {error}"))?;
    if data.len() as u64 > MAX_AUTH_BYTES {
        return Err("operator configuration exceeds 16 KiB".into());
    }
    Ok(data)
}

/// Replaces the sign-in file in one step, private to its owner.
fn write_auth_file(path: &FilePath, entries: &[serde_json::Value]) -> Result<(), String> {
    let mut data = serde_json::to_vec_pretty(entries).map_err(|error| error.to_string())?;
    data.push(b'\n');
    if data.len() as u64 > MAX_AUTH_BYTES {
        return Err("the sign-in file would exceed 16 KiB".into());
    }
    let mut name = path.file_name().unwrap_or_default().to_os_string();
    name.push(format!(".tmp-{}", std::process::id()));
    let temp = path.with_file_name(name);
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let written = options.open(&temp).and_then(|mut file| {
        file.write_all(&data)?;
        file.sync_all()?;
        std::fs::rename(&temp, path)
    });
    if written.is_err() {
        let _ = std::fs::remove_file(&temp);
    }
    written.map_err(|error| format!("the sign-in file could not be written: {error}"))
}

/// Holds an exclusive lock on the sign-in file's sidecar for one
/// read-modify-write, so the server and `auth-entry --write` in another
/// process never overwrite each other's change. Released when dropped.
fn lock_auth_file(path: &FilePath) -> Result<File, String> {
    let mut name = path.file_name().unwrap_or_default().to_os_string();
    name.push(".lock");
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create(true).truncate(false);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let lock = options
        .open(path.with_file_name(name))
        .map_err(|error| format!("the sign-in file could not be locked: {error}"))?;
    lock.lock()
        .map_err(|error| format!("the sign-in file could not be locked: {error}"))?;
    Ok(lock)
}

fn parse_entries(entries: &[serde_json::Value]) -> Result<Vec<AccountConfig>, String> {
    serde_json::from_value(serde_json::Value::Array(entries.to_vec()))
        .map_err(|_| "invalid operator configuration JSON".to_owned())
}

fn stored_role(role: &str) -> Result<&'static str, String> {
    match role {
        "owner" | "operator" => Ok("operator"),
        "editor" => Ok("editor"),
        "viewer" => Ok("viewer"),
        _ => Err("the role must be owner, editor or viewer".into()),
    }
}

fn hex_digest(value: &str) -> Option<DigestBytes> {
    if value.len() != 64 || !value.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    let mut bytes = [0; 32];
    for (index, byte) in bytes.iter_mut().enumerate() {
        *byte = u8::from_str_radix(&value[index * 2..index * 2 + 2], 16).ok()?;
    }
    Some(bytes)
}

fn token_digest(token: &str) -> Option<DigestBytes> {
    if token.len() == 64 && token.bytes().all(|b| b.is_ascii_hexdigit()) {
        Some(Sha256::digest(token.as_bytes()).into())
    } else {
        None
    }
}

fn live_session<'a>(
    sessions: &HashMap<DigestBytes, Session>,
    access: &'a Access,
) -> StoreResult<&'a Session> {
    let session = access.0.as_ref().ok_or(Error::Forbidden)?;
    if !session.active(Instant::now())
        || !sessions
            .values()
            .any(|active| Arc::ptr_eq(&active.revoked, &session.revoked))
    {
        return Err(Error::Forbidden);
    }
    Ok(session)
}

fn delegation_scope(session: &Session) -> StoreResult<DelegationScope> {
    let profile = session
        .principal
        .profile
        .as_deref()
        .ok_or(Error::Forbidden)?;
    Ok(DelegationScope::from_login(&ModelTurnLogin {
        access: SkillAccess::Profile(profile),
        profile,
        scope_nonce: &session.approval_scope,
    })?
    .expires_at(session.expires))
}

impl Identity {
    fn with_live_session<T>(
        &self,
        access: &Access,
        operation: impl FnOnce(&Session) -> StoreResult<T>,
    ) -> StoreResult<T> {
        let sessions = self.sessions.lock().map_err(|_| Error::Forbidden)?;
        operation(live_session(&sessions, access)?)
    }

    pub fn with_delegation_authority<T>(
        &self,
        profiles: &BTreeSet<String>,
        requester: Option<(&Access, &str)>,
        operation: impl FnOnce(Option<&DelegationScope>, &DelegationAuthority<'_>) -> StoreResult<T>,
    ) -> StoreResult<T> {
        let sessions = self.sessions.lock().map_err(|_| Error::Forbidden)?;
        let eligible = |session: &Session| {
            session.principal.role == Role::Profile
                && session
                    .principal
                    .profile
                    .as_ref()
                    .is_some_and(|profile| profiles.contains(profile))
                && session.active(Instant::now())
        };
        let requested = requester
            .map(|(access, profile)| {
                let session = live_session(&sessions, access)?;
                if !eligible(session) || session.principal.profile.as_deref() != Some(profile) {
                    return Err(Error::Forbidden);
                }
                delegation_scope(session)
            })
            .transpose()?;
        let authorized = sessions
            .values()
            .filter(|session| eligible(session))
            .map(delegation_scope)
            .collect::<StoreResult<Vec<_>>>()?;
        operation(
            requested.as_ref(),
            &DelegationAuthority {
                authorized_logins: &authorized,
            },
        )
    }

    pub fn with_live_operator<T>(
        &self,
        access: &Access,
        operation: impl FnOnce(&Scope) -> StoreResult<T>,
    ) -> StoreResult<T> {
        self.with_live_session(access, |_| {
            let scope = access.approval_scope().ok_or(Error::Forbidden)?;
            operation(&scope)
        })
    }

    pub fn with_live_skill_access<T>(
        &self,
        access: &Access,
        operation: impl FnOnce(SkillAccess<'_>) -> StoreResult<T>,
    ) -> StoreResult<T> {
        self.with_live_session(access, |session| {
            let principal = &session.principal;
            let scope = match principal.role {
                Role::Editor | Role::Viewer => return Err(Error::Forbidden),
                Role::Operator => SkillAccess::Operator(&principal.id),
                Role::Profile => {
                    SkillAccess::Profile(principal.profile.as_deref().ok_or(Error::Forbidden)?)
                }
            };
            operation(scope)
        })
    }

    pub fn with_live_model_login<T>(
        &self,
        access: &Access,
        profile: &str,
        operation: impl FnOnce(ModelTurnLogin<'_>) -> StoreResult<T>,
    ) -> StoreResult<T> {
        self.with_live_session(access, |session| {
            if session.principal.role != Role::Profile
                || session.principal.profile.as_deref() != Some(profile)
            {
                return Err(Error::Forbidden);
            }
            operation(ModelTurnLogin {
                access: SkillAccess::Profile(profile),
                profile,
                scope_nonce: &session.approval_scope,
            })
        })
    }

    pub fn with_live_memory_access<T>(
        &self,
        access: &Access,
        profile: &str,
        operation: impl FnOnce() -> StoreResult<T>,
    ) -> StoreResult<T> {
        self.with_live_session(access, |session| {
            if session.principal.role == Role::Profile
                && session.principal.profile.as_deref() != Some(profile)
            {
                return Err(Error::Forbidden);
            }
            operation()
        })
    }

    pub fn with_live_shared_model_login<T>(
        &self,
        access: &Access,
        profile: &str,
        operation: impl FnOnce(SharedTurnLogin<'_>) -> StoreResult<T>,
    ) -> StoreResult<T> {
        self.with_live_model_login(access, profile, |model| {
            let principal = &access.0.as_ref().ok_or(Error::Forbidden)?.principal;
            let recipient = self.memory_member(principal).ok_or(Error::Forbidden)?;
            operation(SharedTurnLogin {
                model,
                recipient,
                configured: &self.memory_members,
            })
        })
    }

    pub fn with_live_memory_sharing<T>(
        &self,
        access: &Access,
        operation: impl FnOnce(&MemoryMember, &[MemoryMember]) -> StoreResult<T>,
    ) -> StoreResult<T> {
        self.with_live_session(access, |session| {
            let actor = self
                .memory_member(&session.principal)
                .ok_or(Error::Forbidden)?;
            operation(actor, &self.memory_members)
        })
    }

    pub fn allows_memory_sharing(&self, access: &Access) -> bool {
        access.0.as_ref().is_some_and(|session| {
            session.active(Instant::now()) && self.memory_member(&session.principal).is_some()
        })
    }

    fn memory_member(&self, principal: &Principal) -> Option<&MemoryMember> {
        self.memory_members.iter().find(|member| {
            member.principal == principal.id
                && Some(member.profile.as_str()) == principal.profile.as_deref()
        })
    }

    pub fn configured_profiles(&self) -> Vec<&str> {
        self.profiles.iter().map(String::as_str).collect()
    }

    pub fn load() -> Result<Config, Box<dyn std::error::Error>> {
        if std::env::var_os("REDDINGTON_AUTH_FILE").is_none() {
            return Ok(None);
        }
        let path = auth_path()?;
        let data = read_auth_file(&path)?;
        let configs: Vec<AccountConfig> =
            serde_json::from_slice(&data).map_err(|_| "invalid operator configuration JSON")?;
        let mut identity = Self::from_accounts(configs)?;
        identity.auth_file = Some(path);
        Ok(Some(Arc::new(identity)))
    }

    fn from_accounts(configs: Vec<AccountConfig>) -> Result<Self, &'static str> {
        if configs.is_empty() || configs.len() > 32 {
            return Err("configure between one and 32 principals");
        }
        let mut accounts = HashMap::new();
        let mut verifiers = HashSet::new();
        let mut affiliations = HashSet::new();
        let mut memory_members = Vec::new();
        for AccountConfig {
            id,
            role,
            profile,
            token_sha256,
            memory_affiliation,
            api_key,
        } in configs
        {
            // A key acts for a program: it builds or reads, and never owns
            // the instance, stands for an agent profile or shares memory.
            if let Some(key) = api_key
                && (!matches!(role, Role::Editor | Role::Viewer)
                    || memory_affiliation.is_some()
                    || key.created_ms < 0
                    || key.expires_ms.is_some_and(|at| at <= key.created_ms))
            {
                return Err("an API key is an editor or a viewer, with an end after its start");
            }
            let valid_scope = match role {
                Role::Operator | Role::Editor | Role::Viewer => profile.is_none(),
                Role::Profile => profile.as_deref().is_some_and(valid_id),
            };
            if !valid_scope
                || !valid_id(&id)
                || matches!(id.as_str(), "dispatcher" | "local-operator")
                || accounts.contains_key(&id)
            {
                return Err("invalid or repeated principal");
            }
            let verifier = hex_digest(&token_sha256).ok_or("invalid principal verifier")?;
            if !verifiers.insert(verifier) {
                return Err("each principal requires a distinct token");
            }
            if let Some(affiliation) = memory_affiliation {
                let profile = profile
                    .as_ref()
                    .ok_or("memory affiliation requires a profile")?;
                if !valid_id(&affiliation) || !affiliations.insert(affiliation.clone()) {
                    return Err("invalid or repeated memory affiliation");
                }
                memory_members.push(MemoryMember {
                    principal: id.clone(),
                    profile: profile.clone(),
                    affiliation,
                });
            }
            accounts.insert(
                id.clone(),
                Account {
                    principal: Principal { id, role, profile },
                    verifier,
                    api_key,
                },
            );
        }
        if !accounts
            .values()
            .any(|a| a.principal.role == Role::Operator)
        {
            return Err("configure at least one operator");
        }
        let profiles = accounts
            .values()
            .filter_map(|account: &Account| account.principal.profile.clone())
            .collect();
        Ok(Self {
            accounts: RwLock::new(accounts),
            profiles,
            memory_members,
            sessions: Mutex::default(),
            editing: Mutex::default(),
            auth_file: None,
        })
    }

    fn session(&self, key: DigestBytes) -> Option<Session> {
        let open = self
            .sessions
            .lock()
            .ok()?
            .get(&key)
            .filter(|session| session.active(Instant::now()))
            .cloned();
        // The sessions are let go of first: a key is looked up under the
        // members, and members are always taken before sessions.
        open.or_else(|| self.key_session(key, crate::now_ms()))
    }

    /// An API key is its own sign-in: a request that carries one opens a
    /// session for it, as `sign_in` does for a person, and later requests
    /// use that session until it lapses. The session never outlives the key,
    /// and ends with it when the key is removed or changed (`adopt`).
    fn key_session(&self, proof: DigestBytes, wall_ms: i64) -> Option<Session> {
        // Held until the session exists, as in `sign_in`.
        let accounts = self.accounts.read().ok()?;
        let account = accounts.values().find(|account| {
            account.api_key.is_some() && bool::from(proof.ct_eq(&account.verifier))
        })?;
        let left = match account.api_key?.expires_ms {
            Some(at) if at <= wall_ms => return None,
            Some(at) => Duration::from_millis((at - wall_ms) as u64).min(TTL),
            None => TTL,
        };
        let mut sessions = self.sessions.lock().ok()?;
        let now = Instant::now();
        // Another request with the same key may have opened it meanwhile.
        if let Some(open) = sessions.get(&proof).filter(|session| session.active(now)) {
            return Some(open.clone());
        }
        let mut scope = Sha256::new();
        scope.update(b"reddington api key scope");
        scope.update(proof);
        let session = Session {
            principal: account.principal.clone(),
            // Never used to approve anything: a key is not an owner.
            approval_scope: scope.finalize().into(),
            expires: now + left,
            revoked: Arc::default(),
        };
        sessions.insert(proof, session.clone());
        Some(session)
    }

    fn issue(&self, principal: &Principal) -> Result<String, StatusCode> {
        let mut bytes = [0; 64];
        File::open("/dev/urandom")
            .and_then(|mut file| file.read_exact(&mut bytes))
            .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?;
        let mut token = String::with_capacity(64);
        for byte in &bytes[..32] {
            write!(token, "{byte:02x}").expect("write to string");
        }
        let mut sessions = self
            .sessions
            .lock()
            .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?;
        let now = Instant::now();
        sessions.retain(|_, session| session.active(now));
        // Retain only the newest login for each principal. Revocation also closes live event streams.
        sessions.retain(|_, session| {
            let previous = session.principal.id == principal.id;
            if previous {
                session.revoked.store(true, Ordering::Release);
            }
            !previous
        });
        sessions.insert(
            Sha256::digest(token.as_bytes()).into(),
            Session {
                principal: principal.clone(),
                approval_scope: bytes[32..].try_into().expect("32 random scope bytes"),
                expires: now + TTL,
                revoked: Arc::default(),
            },
        );
        Ok(token)
    }
}

fn bearer(headers: &HeaderMap) -> Option<DigestBytes> {
    let mut values = headers.get_all(header::AUTHORIZATION).iter();
    let (scheme, value) = values.next()?.to_str().ok()?.split_once(' ')?;
    if values.next().is_some() || !scheme.eq_ignore_ascii_case("Bearer") {
        return None;
    }
    token_digest(value)
}

/// Builds one entry for the `REDDINGTON_AUTH_FILE` list together with a fresh
/// sign-in token. Only the token's SHA-256 goes in the file; the token itself
/// is shown once, to be handed to that person.
pub fn new_member_entry(id: &str, role: &str) -> Result<serde_json::Value, String> {
    new_entry(id, role, None)
}

fn new_entry(
    id: &str,
    role: &str,
    api_key: Option<KeyConfig>,
) -> Result<serde_json::Value, String> {
    if !valid_id(id) || matches!(id, "dispatcher" | "local-operator") {
        return Err("the member id must be 1-64 letters, digits, '-' or '_'".into());
    }
    let role = stored_role(role)?;
    let mut bytes = [0; 32];
    File::open("/dev/urandom")
        .and_then(|mut file| file.read_exact(&mut bytes))
        .map_err(|_| "no random source is available".to_owned())?;
    let mut token = String::with_capacity(64);
    for byte in bytes {
        write!(token, "{byte:02x}").expect("write to string");
    }
    let mut verifier = String::with_capacity(64);
    for byte in Sha256::digest(token.as_bytes()) {
        write!(verifier, "{byte:02x}").expect("write to string");
    }
    let mut entry = json!({"id": id, "role": role, "profile": null, "token_sha256": verifier, "memory_affiliation": null});
    // A person's entry is written as it always was, so an older server still reads the file.
    if let Some(key) = api_key {
        entry["api_key"] = json!(key);
    }
    Ok(json!({ "token": token, "entry": entry }))
}

/// Creates a member and appends it to the sign-in file (creating the file for
/// the first owner). Returns the one-time token and the file path; a running
/// server takes the member in when an owner reloads the members.
pub fn write_member_entry(id: &str, role: &str) -> Result<serde_json::Value, String> {
    write_member_entry_at(&auth_path()?, id, role)
}

fn write_member_entry_at(
    path: &FilePath,
    id: &str,
    role: &str,
) -> Result<serde_json::Value, String> {
    write_entry_at(path, id, role, None)
}

/// Creates an API key and appends it to the sign-in file, which must
/// already have its owner. `days` is how long the key lasts; `None` is
/// until it is removed. Returns the key, shown this once, and when it ends.
pub fn write_key_entry(
    id: &str,
    role: &str,
    days: Option<u64>,
) -> Result<serde_json::Value, String> {
    write_key_entry_at(&auth_path()?, id, role, days, crate::now_ms())
}

fn write_key_entry_at(
    path: &FilePath,
    id: &str,
    role: &str,
    days: Option<u64>,
    now_ms: i64,
) -> Result<serde_json::Value, String> {
    if !matches!(role, "editor" | "viewer") {
        return Err("the role of an API key must be editor or viewer".into());
    }
    if days.is_some_and(|days| days == 0 || days > MAX_KEY_DAYS) {
        return Err(format!("--days must be from 1 to {MAX_KEY_DAYS}"));
    }
    if !path.exists() {
        return Err("create the owner first (reddington auth-entry <id> owner --write)".into());
    }
    let key = KeyConfig {
        created_ms: now_ms,
        expires_ms: days.map(|days| now_ms + days as i64 * 86_400_000),
    };
    let mut written = write_entry_at(path, id, role, Some(key))?;
    written["api_key"] = json!(true);
    written["expires_ms"] = json!(key.expires_ms);
    Ok(written)
}

fn write_entry_at(
    path: &FilePath,
    id: &str,
    role: &str,
    api_key: Option<KeyConfig>,
) -> Result<serde_json::Value, String> {
    // Another process may be editing the same file: read, check and write under its lock.
    let _lock = lock_auth_file(path)?;
    let mut entries: Vec<serde_json::Value> = if path.exists() {
        serde_json::from_slice(&read_auth_file(path)?)
            .map_err(|_| "invalid operator configuration JSON".to_owned())?
    } else {
        Vec::new()
    };
    let mut made = new_entry(id, role, api_key)?;
    entries.push(made["entry"].take());
    Identity::from_accounts(parse_entries(&entries)?).map_err(|message| match message {
        "invalid or repeated principal" => format!("a member called {id} already exists"),
        "configure at least one operator" => "the first member must be an owner".to_owned(),
        other => other.to_owned(),
    })?;
    write_auth_file(path, &entries)?;
    Ok(json!({ "token": made["token"], "id": id, "role": role, "file": path }))
}

fn studio_role(role: Role) -> Option<StudioRole> {
    match role {
        Role::Operator => Some(StudioRole::Owner),
        Role::Editor => Some(StudioRole::Editor),
        Role::Viewer => Some(StudioRole::Viewer),
        Role::Profile => None,
    }
}

impl Identity {
    /// The configured principals and whether each is signed in. No verifier or token is included.
    pub fn members(&self) -> Vec<serde_json::Value> {
        let now = Instant::now();
        let wall_ms = crate::now_ms();
        let live: HashSet<String> = self.sessions.lock().map_or_else(
            |_| HashSet::new(),
            |sessions| {
                sessions
                    .values()
                    .filter(|session| session.active(now))
                    .map(|session| session.principal.id.clone())
                    .collect()
            },
        );
        let accounts = self
            .accounts
            .read()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let mut members: Vec<_> = accounts
            .values()
            .map(|account| {
                let principal = &account.principal;
                let mut member = json!({
                    "id": principal.id,
                    "role": studio_role(principal.role).map_or("profile", StudioRole::as_str),
                    "profile": principal.profile,
                    "signed_in": live.contains(&principal.id),
                });
                // For a key, `signed_in` reads as "used in the last half hour".
                if let Some(key) = account.api_key {
                    member["api_key"] = json!({
                        "created_ms": key.created_ms,
                        "expires_ms": key.expires_ms,
                        "expired": key.expires_ms.is_some_and(|at| at <= wall_ms),
                    });
                }
                member
            })
            .collect();
        members.sort_by(|left, right| left["id"].as_str().cmp(&right["id"].as_str()));
        members
    }
}

impl Identity {
    /// Verifies a sign-in and issues its session as one step with respect to
    /// member changes: a member removed, demoted or given a new token either
    /// signs in before that change (and the change ends the session) or is
    /// judged by the new members. Returns the token, the principal and
    /// whether memory sharing applies.
    fn sign_in(&self, id: &str, token: &str) -> Result<(String, Principal, bool), StatusCode> {
        let proof = token_digest(token).ok_or(StatusCode::UNAUTHORIZED)?;
        // Held until the session exists: `adopt` takes this lock for writing
        // and ends sessions before it lets go.
        let accounts = self
            .accounts
            .read()
            .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?;
        let account = accounts.get(id).ok_or(StatusCode::UNAUTHORIZED)?;
        // A key is sent with each request; it does not sign in, and the
        // answer does not say that the name is a key.
        if account.api_key.is_some() || !bool::from(proof.ct_eq(&account.verifier)) {
            return Err(StatusCode::UNAUTHORIZED);
        }
        let token = self.issue(&account.principal)?;
        let sharing = self.memory_member(&account.principal).is_some();
        Ok((token, account.principal.clone(), sharing))
    }

    /// Swaps in the Studio members `configs` describes. Every check runs
    /// first; then `commit` records and persists the change; only then does
    /// anything change in memory. Sessions of members that were removed or
    /// whose role or token changed are ended before sign-ins can proceed.
    fn adopt(
        &self,
        configs: Vec<AccountConfig>,
        mut change: MemberChange,
        commit: impl FnOnce(&MemberChange) -> Result<(), String>,
    ) -> Result<MemberChange, MemberError> {
        let next = Self::from_accounts(configs)?;
        let next_accounts = next
            .accounts
            .into_inner()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let profile_view = |accounts: &HashMap<String, Account>| {
            accounts
                .values()
                .filter(|account| account.principal.role == Role::Profile)
                .map(|account| {
                    (
                        account.principal.id.clone(),
                        account.principal.profile.clone(),
                        account.verifier,
                    )
                })
                .collect::<BTreeSet<_>>()
        };
        let sharing = |members: &[MemoryMember]| {
            members
                .iter()
                .map(|member| {
                    (
                        member.principal.clone(),
                        member.profile.clone(),
                        member.affiliation.clone(),
                    )
                })
                .collect::<BTreeSet<_>>()
        };
        let mut current = self
            .accounts
            .write()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        // The caller is judged by the members as they are now, under the lock.
        if !current
            .get(&change.actor)
            .is_some_and(|account| account.principal.role == Role::Operator)
        {
            return Err(MemberError::Forbidden);
        }
        if profile_view(&current) != profile_view(&next_accounts)
            || sharing(&self.memory_members) != sharing(&next.memory_members)
        {
            return Err(
                "profile principals and memory sharing change only when the server restarts".into(),
            );
        }
        if !next_accounts
            .get(&change.actor)
            .is_some_and(|account| account.principal.role == Role::Operator)
        {
            return Err("you must remain an owner".into());
        }
        for (id, account) in current.iter() {
            match next_accounts.get(id) {
                None => change.removed.push(id.clone()),
                Some(next)
                    if next.principal.role != account.principal.role
                        || next.verifier != account.verifier
                        || next.api_key != account.api_key =>
                {
                    change.changed.push(id.clone());
                }
                Some(_) => {}
            }
        }
        change.added.extend(
            next_accounts
                .keys()
                .filter(|id| !current.contains_key(*id))
                .cloned(),
        );
        change.added.sort();
        change.removed.sort();
        change.changed.sort();
        commit(&change).map_err(MemberError::Failed)?;
        *current = next_accounts;
        // Still holding the members for writing: no sign-in can slip between
        // the new members taking effect and the old sessions ending.
        let mut sessions = self
            .sessions
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        sessions.retain(|_, session| {
            let stale = change.removed.contains(&session.principal.id)
                || change.changed.contains(&session.principal.id);
            if stale {
                session.revoked.store(true, Ordering::Release);
            }
            !stale
        });
        drop(sessions);
        drop(current);
        Ok(change)
    }

    /// The caller must still hold a live owner session. Checked under the edit lock.
    fn live_owner(&self, access: &Access) -> Result<String, MemberError> {
        let session = access.0.as_ref().ok_or(MemberError::Forbidden)?;
        if session.principal.role != Role::Operator || !session.active(Instant::now()) {
            return Err(MemberError::Forbidden);
        }
        Ok(session.principal.id.clone())
    }

    fn auth_file(&self) -> Result<&FilePath, MemberError> {
        self.auth_file
            .as_deref()
            .ok_or_else(|| MemberError::Refused("this server has no sign-in file to edit".into()))
    }

    /// Re-reads the sign-in file, so members added or edited there take effect
    /// without a restart. `record` writes the audit entry; if it fails, nothing changes.
    pub fn reload_members(
        &self,
        access: &Access,
        record: impl FnOnce(&MemberChange) -> Result<(), String>,
    ) -> Result<MemberChange, MemberError> {
        let _editing = self
            .editing
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let actor = self.live_owner(access)?;
        let path = self.auth_file()?;
        let _lock = lock_auth_file(path)?;
        let configs = serde_json::from_slice(&read_auth_file(path)?)
            .map_err(|_| "invalid operator configuration JSON".to_owned())?;
        let change = MemberChange {
            actor,
            action: "reload",
            member: None,
            from_role: None,
            to_role: None,
            added: Vec::new(),
            removed: Vec::new(),
            changed: Vec::new(),
        };
        self.adopt(configs, change, |change| {
            if change.is_empty() {
                Ok(())
            } else {
                record(change)
            }
        })
    }

    /// Changes a member's role (`Some`) or removes the member (`None`), in the
    /// sign-in file and in the running server. Nobody edits their own entry,
    /// which also keeps at least one owner. `record` writes the audit entry
    /// before the file is touched; if either fails, nothing changes.
    pub fn edit_member(
        &self,
        access: &Access,
        id: &str,
        role: Option<&str>,
        record: impl FnOnce(&MemberChange) -> Result<(), String>,
    ) -> Result<MemberChange, MemberError> {
        let _editing = self
            .editing
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let actor = self.live_owner(access)?;
        if id == actor {
            return Err("you cannot change or remove your own membership".into());
        }
        let path = self.auth_file()?;
        let _lock = lock_auth_file(path)?;
        let mut entries: Vec<serde_json::Value> = serde_json::from_slice(&read_auth_file(path)?)
            .map_err(|_| "invalid operator configuration JSON".to_owned())?;
        let index = entries
            .iter()
            .position(|entry| entry["id"] == json!(id))
            .ok_or(MemberError::Missing)?;
        if entries[index]["role"] == json!("profile") {
            return Err("profile principals change only when the server restarts".into());
        }
        let shown = |role: &serde_json::Value| match role.as_str() {
            Some("operator") => "owner".to_owned(),
            other => other.unwrap_or("unknown").to_owned(),
        };
        let from_role = shown(&entries[index]["role"]);
        let to_role = match role {
            Some(role) => {
                if !entries[index]["api_key"].is_null() && !matches!(role, "editor" | "viewer") {
                    return Err("an API key can be an editor or a viewer, not an owner".into());
                }
                entries[index]["role"] = json!(stored_role(role)?);
                Some(shown(&entries[index]["role"]))
            }
            None => {
                entries.remove(index);
                None
            }
        };
        let change = MemberChange {
            actor,
            action: if to_role.is_some() { "role" } else { "remove" },
            member: Some(id.to_owned()),
            from_role: Some(from_role),
            to_role,
            added: Vec::new(),
            removed: Vec::new(),
            changed: Vec::new(),
        };
        self.adopt(parse_entries(&entries)?, change, |change| {
            record(change)?;
            write_auth_file(path, &entries)
        })
    }
}

pub(crate) fn failure(status: StatusCode, message: &str) -> Response {
    let mut response = (status, Json(json!({"message":message}))).into_response();
    if status == StatusCode::UNAUTHORIZED {
        response
            .headers_mut()
            .insert(header::WWW_AUTHENTICATE, "Bearer".parse().unwrap());
    }
    response
}

pub async fn mode(Extension(config): Extension<Config>) -> Json<serde_json::Value> {
    Json(json!({"required":config.is_some()}))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Login {
    id: String,
    token: String,
}

pub async fn login(Extension(config): Extension<Config>, Json(login): Json<Login>) -> Response {
    let Some(config) = config else {
        return failure(StatusCode::FORBIDDEN, "Local sign-in is disabled");
    };
    match config.sign_in(&login.id, &login.token) {
        Ok((token, principal, memory_sharing)) => Json(json!({
            "token":token,"expires_in":TTL.as_secs(),
            "studio_role":studio_role(principal.role).map(StudioRole::as_str),
            "principal":principal,"memory_sharing":memory_sharing
        }))
        .into_response(),
        Err(StatusCode::UNAUTHORIZED) => {
            failure(StatusCode::UNAUTHORIZED, "Invalid operator credentials")
        }
        Err(status) => failure(status, "Local session unavailable"),
    }
}

pub async fn logout(
    Extension(config): Extension<Config>,
    headers: HeaderMap,
) -> Json<serde_json::Value> {
    if let (Some(config), Some(key)) = (config, bearer(&headers))
        && let Ok(mut sessions) = config.sessions.lock()
        && let Some(session) = sessions.remove(&key)
    {
        session.revoked.store(true, Ordering::Release);
    }
    Json(json!({"signed_out":true}))
}

pub async fn authorize(State(config): State<Config>, mut request: Request, next: Next) -> Response {
    if let Some(config) = config {
        let Some(session) = bearer(request.headers()).and_then(|key| config.session(key)) else {
            return failure(StatusCode::UNAUTHORIZED, "Sign in to the local workspace");
        };
        if let Some(role) =
            studio_role(session.principal.role).filter(|role| *role != StudioRole::Owner)
        {
            // Editors and viewers are held to the route policy; unlisted routes need the owner.
            let needed =
                request
                    .extensions()
                    .get::<MatchedPath>()
                    .map_or(StudioRole::Owner, |route| {
                        reddington::access_roles::required_role(
                            request.method().as_str(),
                            route.as_str(),
                        )
                    });
            if role < needed {
                return failure(
                    StatusCode::FORBIDDEN,
                    &format!(
                        "Your role is {}; this action needs the {} role",
                        role.as_str(),
                        needed.as_str()
                    ),
                );
            }
        }
        if session.principal.role == Role::Profile {
            let pattern = request
                .extensions()
                .get::<MatchedPath>()
                .map(MatchedPath::as_str);
            match pattern {
                Some(
                    "/api/models"
                    | "/api/tools"
                    | "/api/memory-shares"
                    | "/api/memory-shares/source/{key}"
                    | "/api/memory-shares/{id}"
                    | "/api/memory-shares/outgoing",
                ) => {}
                Some(
                    "/api/agents/{profile}/{session}/turns"
                    | "/api/agents/{profile}/{session}/model-turns"
                    | "/api/agents/{profile}/{session}/model-turns/{request_key}"
                    | "/api/agents/{profile}/{session}/shared-model-turns"
                    | "/api/agents/{profile}/{session}/shared-model-turns/{request_key}"
                    | "/api/agents/{profile}/goals"
                    | "/api/agents/{profile}/goals/{key}"
                    | "/api/agents/{profile}/goals/{key}/commands"
                    | "/api/agents/{profile}/goals/{key}/events"
                    | "/api/agents/{profile}/kanban/boards"
                    | "/api/agents/{profile}/kanban/boards/{key}"
                    | "/api/agents/{profile}/kanban/boards/{key}/commands"
                    | "/api/agents/{profile}/routines/schedules"
                    | "/api/agents/{profile}/routines/schedules/{key}"
                    | "/api/agents/{profile}/routines/schedules/{key}/commands"
                    | "/api/agents/{profile}/routines/schedules/{key}/delivery"
                    | "/api/agents/{profile}/routines/inbox"
                    | "/api/agents/{profile}/delegation-tools"
                    | "/api/agents/{profile}/{session}/model-turns/{parent}/delegations"
                    | "/api/agents/{profile}/{session}/model-turns/{parent}/delegations/{id}"
                    | "/api/agents/{profile}/{session}/model-turns/{parent}/delegations/{id}/cancel"
                    | "/api/agents/{profile}/{session}/model-turns/{parent}/delegations/{id}/events"
                    | "/api/memory/{profile}/{key}"
                    | "/api/memory-search/{profile}"
                    | "/api/memory-semantic-search/{profile}"
                    | "/api/agents/{profile}/skills"
                    | "/api/agents/{profile}/skills/read",
                ) => {
                    let (mut parts, body) = request.into_parts();
                    let path =
                        Path::<HashMap<String, String>>::from_request_parts(&mut parts, &()).await;
                    if !matches!(path, Ok(Path(params)) if params
                        .get("profile")
                        .is_some_and(|profile| Some(profile) == session.principal.profile.as_ref()))
                    {
                        return failure(
                            StatusCode::FORBIDDEN,
                            "This profile is outside the session scope",
                        );
                    }
                    request = Request::from_parts(parts, body);
                }
                _ => return failure(StatusCode::FORBIDDEN, "Operator access required"),
            }
        }
        request.extensions_mut().insert(Access(Some(session)));
    } else {
        request.extensions_mut().insert(Access(None));
    }
    // Name the actor for audit events recorded while this request is handled.
    let actor = request
        .extensions()
        .get::<Access>()
        .map(|access| (access.actor().to_owned(), access.role_name().to_owned()));
    match actor {
        Some(actor) => crate::REQUEST_ACTOR.scope(actor, next.run(request)).await,
        None => next.run(request).await,
    }
}

/// For the tests of other modules: members of a sign-in set up in memory,
/// signed in as the server signs them in.
#[cfg(test)]
pub(crate) mod test_members {
    use super::*;

    pub(crate) const OWNER: &str = "owner";
    pub(crate) const EDITOR: &str = "editor";

    fn secret(id: &str) -> String {
        format!("{:x}", Sha256::digest(id.as_bytes()))
    }

    fn account(id: &str, role: Role) -> AccountConfig {
        AccountConfig {
            id: id.into(),
            role,
            profile: None,
            token_sha256: format!("{:x}", Sha256::digest(secret(id).as_bytes())),
            memory_affiliation: None,
            api_key: None,
        }
    }

    /// A sign-in with one owner and one editor.
    pub(crate) fn identity() -> Arc<Identity> {
        Arc::new(
            Identity::from_accounts(vec![
                account(OWNER, Role::Operator),
                account(EDITOR, Role::Editor),
            ])
            .unwrap(),
        )
    }

    /// `id` signed in: the access a request of theirs carries.
    pub(crate) fn signed_in(identity: &Identity, id: &str) -> Access {
        let (session, _, _) = identity.sign_in(id, &secret(id)).unwrap();
        Access(identity.session(token_digest(&session).unwrap()))
    }

    /// Ends the session behind `access`, as signing out does.
    pub(crate) fn sign_out(access: &Access) {
        access
            .0
            .as_ref()
            .unwrap()
            .revoked
            .store(true, Ordering::Release);
    }

    /// A request that carries no session at all.
    pub(crate) fn nobody() -> Access {
        Access(None)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn member(id: &str, role: Role, token: &str) -> AccountConfig {
        let mut verifier = String::new();
        for byte in Sha256::digest(token.as_bytes()) {
            write!(verifier, "{byte:02x}").unwrap();
        }
        AccountConfig {
            id: id.into(),
            role,
            profile: None,
            token_sha256: verifier,
            memory_affiliation: None,
            api_key: None,
        }
    }

    fn token(seed: char) -> String {
        std::iter::repeat_n(seed, 64).collect()
    }

    fn live_sessions(identity: &Identity, id: &str) -> usize {
        let now = Instant::now();
        identity
            .sessions
            .lock()
            .unwrap()
            .values()
            .filter(|session| session.principal.id == id && session.active(now))
            .count()
    }

    fn change(actor: &str) -> MemberChange {
        MemberChange {
            actor: actor.into(),
            action: "reload",
            member: None,
            from_role: None,
            to_role: None,
            added: Vec::new(),
            removed: Vec::new(),
            changed: Vec::new(),
        }
    }

    fn access_for(identity: &Identity, id: &str, secret: &str) -> Access {
        let (session, _, _) = identity.sign_in(id, secret).unwrap();
        Access(identity.session(token_digest(&session).unwrap()))
    }

    /// An identity backed by a real sign-in file in its own directory.
    fn on_disk(name: &str, members: &[(&str, Role, char)]) -> (Arc<Identity>, PathBuf) {
        let directory =
            std::env::temp_dir().join(format!("reddington-id-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&directory);
        std::fs::create_dir_all(&directory).unwrap();
        let path = directory.join("members.json");
        let entries: Vec<_> = members
            .iter()
            .map(|(id, role, seed)| {
                let config = member(id, *role, &token(*seed));
                json!({"id": config.id, "role": config.role, "profile": null,
                       "token_sha256": config.token_sha256, "memory_affiliation": null})
            })
            .collect();
        write_auth_file(&path, &entries).unwrap();
        let configs = members
            .iter()
            .map(|(id, role, seed)| member(id, *role, &token(*seed)))
            .collect();
        let mut identity = Identity::from_accounts(configs).unwrap();
        identity.auth_file = Some(path.clone());
        (Arc::new(identity), path)
    }

    fn file_roles(path: &FilePath) -> Vec<(String, String)> {
        let entries: Vec<serde_json::Value> =
            serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap();
        entries
            .iter()
            .map(|entry| {
                (
                    entry["id"].as_str().unwrap().to_owned(),
                    entry["role"].as_str().unwrap().to_owned(),
                )
            })
            .collect()
    }

    /// Runs `after_change` 400 times while four threads keep signing `vera`
    /// in with `secret`; returns how many times it reported a violation.
    fn race_sign_ins(
        identity: &Arc<Identity>,
        secret: String,
        mut round: impl FnMut(&Identity) -> usize,
    ) -> usize {
        let stop = Arc::new(AtomicBool::new(false));
        let racers: Vec<_> = (0..4)
            .map(|_| {
                let (identity, stop, secret) = (identity.clone(), stop.clone(), secret.clone());
                std::thread::spawn(move || {
                    while !stop.load(Ordering::Relaxed) {
                        let _ = identity.sign_in("vera", &secret);
                    }
                })
            })
            .collect();
        let mut violations = 0;
        for _ in 0..400 {
            violations += round(identity);
        }
        stop.store(true, Ordering::Relaxed);
        for racer in racers {
            racer.join().unwrap();
        }
        violations
    }

    /// Sign-ins race a removal: once the removal has returned, the removed
    /// member holds no live session. No settling time is needed or given.
    #[test]
    fn a_removed_member_never_keeps_a_session_from_a_racing_sign_in() {
        let with_vera = || {
            vec![
                member("olga", Role::Operator, &token('a')),
                member("vera", Role::Viewer, &token('b')),
            ]
        };
        let identity = Arc::new(Identity::from_accounts(with_vera()).unwrap());
        let leaked = race_sign_ins(&identity, token('b'), |identity| {
            identity
                .adopt(
                    vec![member("olga", Role::Operator, &token('a'))],
                    change("olga"),
                    |_| Ok(()),
                )
                .unwrap();
            let leaked = live_sessions(identity, "vera");
            std::thread::sleep(Duration::from_millis(1));
            let late = live_sessions(identity, "vera");
            identity
                .adopt(with_vera(), change("olga"), |_| Ok(()))
                .unwrap();
            leaked + late
        });
        assert_eq!(leaked, 0, "a removed member kept {leaked} live session(s)");
    }

    /// Sign-ins race a role change: after it returns, every live session of
    /// that member carries the new role.
    #[test]
    fn a_racing_sign_in_never_keeps_the_old_role() {
        let members = |role| {
            vec![
                member("olga", Role::Operator, &token('a')),
                member("vera", role, &token('b')),
            ]
        };
        let identity = Arc::new(Identity::from_accounts(members(Role::Editor)).unwrap());
        let stale = |identity: &Identity, role: Role| {
            let now = Instant::now();
            identity
                .sessions
                .lock()
                .unwrap()
                .values()
                .filter(|session| {
                    session.principal.id == "vera"
                        && session.active(now)
                        && session.principal.role != role
                })
                .count()
        };
        let violations = race_sign_ins(&identity, token('b'), |identity| {
            identity
                .adopt(members(Role::Viewer), change("olga"), |_| Ok(()))
                .unwrap();
            let mut found = stale(identity, Role::Viewer);
            std::thread::sleep(Duration::from_millis(1));
            found += stale(identity, Role::Viewer);
            identity
                .adopt(members(Role::Editor), change("olga"), |_| Ok(()))
                .unwrap();
            found + stale(identity, Role::Editor)
        });
        assert_eq!(
            violations, 0,
            "{violations} session(s) kept a role that had been changed"
        );
    }

    /// Sign-ins with the old token race a token rotation: after it returns,
    /// the old token opens nothing and no session it opened is alive.
    #[test]
    fn a_rotated_token_never_leaves_a_session_behind() {
        let members = |seed| {
            vec![
                member("olga", Role::Operator, &token('a')),
                member("vera", Role::Viewer, &token(seed)),
            ]
        };
        let identity = Arc::new(Identity::from_accounts(members('b')).unwrap());
        let violations = race_sign_ins(&identity, token('b'), |identity| {
            identity
                .adopt(members('c'), change("olga"), |_| Ok(()))
                .unwrap();
            let mut found = live_sessions(identity, "vera");
            found += usize::from(identity.sign_in("vera", &token('b')).is_ok());
            std::thread::sleep(Duration::from_millis(1));
            found += live_sessions(identity, "vera");
            identity
                .adopt(members('b'), change("olga"), |_| Ok(()))
                .unwrap();
            found
        });
        assert_eq!(
            violations, 0,
            "the old token still worked or kept {violations} session(s)"
        );
    }

    /// Two owners act at the same instant: one demotes the other while the
    /// other removes a member. Whatever the order, a demoted owner changes nothing.
    #[test]
    fn a_demoted_owner_cannot_finish_a_change_started_as_owner() {
        for round in 0..60 {
            let (identity, path) = on_disk(
                &format!("owners-{round}"),
                &[
                    ("olga", Role::Operator, 'a'),
                    ("otto", Role::Operator, 'b'),
                    ("vera", Role::Viewer, 'c'),
                ],
            );
            let olga = access_for(&identity, "olga", &token('a'));
            let otto = access_for(&identity, "otto", &token('b'));
            let order = Arc::new(Mutex::new(Vec::new()));
            let start = Arc::new(std::sync::Barrier::new(2));
            let demote = {
                let (identity, order, start) = (identity.clone(), order.clone(), start.clone());
                std::thread::spawn(move || {
                    start.wait();
                    identity.edit_member(&olga, "otto", Some("viewer"), |change| {
                        order
                            .lock()
                            .unwrap()
                            .push(format!("{}:{}", change.actor, change.action));
                        Ok(())
                    })
                })
            };
            let remove = {
                let (identity, order, start) = (identity.clone(), order.clone(), start.clone());
                std::thread::spawn(move || {
                    start.wait();
                    identity.edit_member(&otto, "vera", None, |change| {
                        order
                            .lock()
                            .unwrap()
                            .push(format!("{}:{}", change.actor, change.action));
                        Ok(())
                    })
                })
            };
            let demoted = demote.join().unwrap();
            let removed = remove.join().unwrap();
            assert!(demoted.is_ok(), "{demoted:?}");
            let order = order.lock().unwrap().clone();
            let roles = file_roles(&path);
            match removed {
                // Otto acted first, while still an owner.
                Ok(_) => {
                    assert_eq!(order, ["otto:remove", "olga:role"]);
                    assert_eq!(
                        roles,
                        [
                            ("olga".into(), "operator".into()),
                            ("otto".into(), "viewer".into())
                        ]
                    );
                }
                // Olga acted first: Otto's change is refused under the lock and leaves no trace.
                Err(error) => {
                    assert_eq!(error, MemberError::Forbidden);
                    assert_eq!(order, ["olga:role"]);
                    assert!(
                        roles.contains(&("vera".into(), "viewer".into())),
                        "{roles:?}"
                    );
                }
            }
            assert_eq!(
                live_sessions(&identity, "otto"),
                0,
                "the demoted owner kept a session"
            );
            let _ = std::fs::remove_dir_all(path.parent().unwrap());
        }
    }

    /// A change that cannot be recorded, or cannot be written, is not made.
    #[test]
    fn a_change_that_cannot_be_recorded_or_written_changes_nothing() {
        let (identity, path) = on_disk(
            "audit",
            &[("olga", Role::Operator, 'a'), ("vera", Role::Viewer, 'b')],
        );
        let olga = access_for(&identity, "olga", &token('a'));
        let vera = access_for(&identity, "vera", &token('b'));
        let before = std::fs::read(&path).unwrap();
        let refused = identity.edit_member(&olga, "vera", Some("editor"), |_| {
            Err("audit log is full".into())
        });
        assert_eq!(
            refused,
            Err(MemberError::Failed("audit log is full".into()))
        );
        assert_eq!(
            std::fs::read(&path).unwrap(),
            before,
            "the file changed without an audit entry"
        );
        assert!(
            vera.active(),
            "the member was signed out by a change that was not made"
        );
        assert_eq!(identity.members()[1]["role"], "viewer");

        // The record succeeds but the file cannot be replaced: still nothing changes.
        let mut recorded = Vec::new();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let directory = path.parent().unwrap();
            std::fs::set_permissions(directory, std::fs::Permissions::from_mode(0o500)).unwrap();
            let blocked = identity.edit_member(&olga, "vera", None, |change| {
                recorded.push(change.clone());
                Ok(())
            });
            std::fs::set_permissions(directory, std::fs::Permissions::from_mode(0o700)).unwrap();
            // Root ignores directory permissions; the check only means something otherwise.
            if blocked.is_err() {
                assert!(
                    matches!(
                        blocked,
                        Err(MemberError::Refused(_) | MemberError::Failed(_))
                    ),
                    "{blocked:?}"
                );
                assert_eq!(std::fs::read(&path).unwrap(), before);
                assert!(vera.active());
                assert_eq!(identity.members().len(), 2);
            }
        }
        // A change that is recorded and written takes effect and ends the member's session.
        let applied = identity.edit_member(&olga, "vera", Some("editor"), |change| {
            recorded.push(change.clone());
            Ok(())
        });
        if identity.members().len() == 2 {
            let applied = applied.unwrap();
            assert_eq!((applied.actor.as_str(), applied.action), ("olga", "role"));
            assert_eq!(
                (applied.from_role.as_deref(), applied.to_role.as_deref()),
                (Some("viewer"), Some("editor"))
            );
            assert_eq!(applied.changed, ["vera"]);
            assert!(!vera.active());
        }
        let _ = std::fs::remove_dir_all(path.parent().unwrap());
    }

    /// A session that stops being an owner's, or stops being live, cannot change members.
    #[test]
    fn only_a_live_owner_session_changes_members() {
        let (identity, path) = on_disk(
            "live",
            &[
                ("olga", Role::Operator, 'a'),
                ("edu", Role::Editor, 'b'),
                ("vera", Role::Viewer, 'c'),
            ],
        );
        let edu = access_for(&identity, "edu", &token('b'));
        assert_eq!(
            identity.edit_member(&edu, "vera", None, |_| Ok(())),
            Err(MemberError::Forbidden)
        );
        assert_eq!(
            identity.reload_members(&edu, |_| Ok(())).unwrap_err(),
            MemberError::Forbidden
        );
        let first = access_for(&identity, "olga", &token('a'));
        // A newer sign-in replaces the session; the old one is no longer live.
        let second = access_for(&identity, "olga", &token('a'));
        assert_eq!(
            identity.edit_member(&first, "vera", None, |_| Ok(())),
            Err(MemberError::Forbidden)
        );
        assert!(
            identity
                .edit_member(&second, "vera", None, |_| Ok(()))
                .is_ok()
        );
        assert_eq!(file_roles(&path).len(), 2);
        let _ = std::fs::remove_dir_all(path.parent().unwrap());
    }

    /// Members added by other processes (`auth-entry --write`) while the server
    /// edits the same file are never lost: every writer takes the file's lock.
    #[test]
    fn concurrent_writers_of_the_sign_in_file_lose_nothing() {
        let (identity, path) = on_disk(
            "writers",
            &[("olga", Role::Operator, 'a'), ("vera", Role::Viewer, 'b')],
        );
        let olga = access_for(&identity, "olga", &token('a'));
        let start = Arc::new(std::sync::Barrier::new(9));
        let adders: Vec<_> = (0..8)
            .map(|index| {
                let (path, start) = (path.clone(), start.clone());
                std::thread::spawn(move || {
                    start.wait();
                    write_member_entry_at(&path, &format!("m{index}"), "editor").unwrap();
                })
            })
            .collect();
        start.wait();
        for turn in 0..20 {
            let role = if turn % 2 == 0 { "editor" } else { "viewer" };
            identity
                .edit_member(&olga, "vera", Some(role), |_| Ok(()))
                .unwrap();
        }
        for adder in adders {
            adder.join().unwrap();
        }
        let roles = file_roles(&path);
        for index in 0..8 {
            assert!(
                roles.contains(&(format!("m{index}"), "editor".into())),
                "m{index} was lost: {roles:?}"
            );
        }
        assert!(
            roles.contains(&("vera".into(), "viewer".into())),
            "{roles:?}"
        );
        assert_eq!(roles.len(), 10);
        // An edit takes in whatever the file held at that moment (and says so in
        // its audit entry); a reload takes in the rest. Either way all are known.
        identity.reload_members(&olga, |_| Ok(())).unwrap();
        assert_eq!(identity.members().len(), 10);
        let _ = std::fs::remove_dir_all(path.parent().unwrap());
    }

    #[test]
    fn replacing_login_during_delegation_discards_the_result() {
        use crate::delegation_api::dispatch_one;
        use crate::now_ms;
        use reddington::delegation::{
            DelegationOutcome, DelegationParent, DelegationRequest, DelegationTool,
        };
        use reddington::model_turns::{
            ModelFinish, ModelOutput, ModelTurnAdmission, ModelTurnPolicy, ModelTurnRequest,
        };
        use reddington::sqlite::SqliteStore;

        let identity = Identity {
            accounts: RwLock::default(),
            profiles: Vec::new(),
            editing: Mutex::default(),
            auth_file: None,
            memory_members: Vec::new(),
            sessions: Mutex::default(),
        };
        let principal = Principal {
            id: "alice".into(),
            role: Role::Profile,
            profile: Some("alpha".into()),
        };
        let profiles = BTreeSet::from(["alpha".into()]);
        let token = identity.issue(&principal).unwrap();
        let access = Access(identity.session(token_digest(&token).unwrap()));
        let store = Arc::new(Mutex::new(SqliteStore::open(":memory:").unwrap()));
        identity
            .with_live_model_login(&access, "alpha", |login| {
                let mut database = store.lock().unwrap();
                let turn = database.admit_model_turn(
                    ModelTurnLogin { ..login },
                    "session",
                    ModelTurnRequest {
                        request_key: "parent".into(),
                        input: "synthetic".into(),
                        recall_key: None,
                        skill: None,
                    },
                    ModelTurnPolicy {
                        config_id: "fixture",
                        granted: true,
                        slot_reserved: true,
                    },
                    || Ok(now_ms()),
                )?;
                let ModelTurnAdmission::Admitted(turn) = turn else {
                    panic!("expected a fresh turn")
                };
                database.complete_model_turn(
                    login,
                    turn.receipt.id,
                    ModelOutput {
                        text: "synthetic result".into(),
                        finish: ModelFinish::Stop,
                        usage: None,
                    },
                    || Ok(now_ms()),
                )
            })
            .unwrap();
        let (scope, id) = identity
            .with_delegation_authority(&profiles, Some((&access, "alpha")), |scope, authority| {
                let scope = scope.unwrap();
                let mut database = store.lock().unwrap();
                let admission = database.admit_delegation(
                    DelegationParent {
                        scope,
                        session: "session",
                        request_key: "parent",
                    },
                    DelegationRequest {
                        request_key: "child".into(),
                        tool: DelegationTool::Sum,
                        manifest_sha256: DelegationTool::Sum.manifest()?,
                        argument: json!([1, 2]),
                        approved: true,
                    },
                    authority,
                    || Ok(now_ms()),
                )?;
                Ok((scope.clone(), admission.receipt.id))
            })
            .unwrap();
        dispatch_one(&store, &identity, &profiles, |claim| {
            assert_eq!(claim.id(), id);
            assert!(store.try_lock().is_ok());
            assert!(identity.sessions.try_lock().is_ok());
            identity.issue(&principal).unwrap();
            DelegationOutcome::Succeeded(json!(3))
        })
        .unwrap();
        assert_eq!(
            identity.with_delegation_authority(&profiles, Some((&access, "alpha")), |_, _| Ok(())),
            Err(Error::Forbidden)
        );
        let fixture = DelegationAuthority {
            authorized_logins: std::slice::from_ref(&scope),
        };
        let receipt = store
            .lock()
            .unwrap()
            .delegation(
                DelegationParent {
                    scope: &scope,
                    session: "session",
                    request_key: "parent",
                },
                &fixture,
                id,
                now_ms(),
            )
            .unwrap();
        assert_eq!(
            (receipt.state.as_str(), receipt.reason.as_deref()),
            ("cancelled", Some("authorization_ended"))
        );
        assert!(receipt.result.is_none());
    }

    #[tokio::test]
    async fn captured_access_cannot_cross_a_login_replacement_or_logout() {
        let identity = Arc::new(Identity {
            accounts: RwLock::default(),
            profiles: Vec::new(),
            editing: Mutex::default(),
            auth_file: None,
            memory_members: Vec::new(),
            sessions: Mutex::default(),
        });
        let principal = Principal {
            id: "owner".into(),
            role: Role::Operator,
            profile: None,
        };
        let first = identity.issue(&principal).unwrap();
        let first_access = Access(identity.session(token_digest(&first).unwrap()));
        assert_eq!(
            identity
                .with_live_operator(&first_access, |scope| {
                    assert!(identity.sessions.try_lock().is_err());
                    Ok(scope.operator.clone())
                })
                .unwrap(),
            "owner"
        );
        let second = identity.issue(&principal).unwrap();
        assert_eq!(
            identity.with_live_operator(&first_access, |_| Ok(())),
            Err(Error::Forbidden)
        );
        let second_access = Access(identity.session(token_digest(&second).unwrap()));
        let mut headers = HeaderMap::new();
        headers.insert(
            header::AUTHORIZATION,
            format!("Bearer {second}").parse().unwrap(),
        );
        let response = logout(Extension(Some(identity.clone())), headers).await;
        assert_eq!(response.0["signed_out"], true);
        assert_eq!(
            identity.with_live_operator(&second_access, |_| Ok(())),
            Err(Error::Forbidden)
        );
    }

    #[test]
    fn profile_workspace_model_access_stays_with_the_current_profile() {
        let identity = Identity {
            accounts: RwLock::default(),
            profiles: Vec::new(),
            editing: Mutex::default(),
            auth_file: None,
            memory_members: Vec::new(),
            sessions: Mutex::default(),
        };
        let principal = Principal {
            id: "profile-user".into(),
            role: Role::Profile,
            profile: Some("alpha".into()),
        };
        let token = identity.issue(&principal).unwrap();
        let access = Access(identity.session(token_digest(&token).unwrap()));
        assert_eq!(
            identity.with_live_model_login(&access, "alpha", |scope| Ok(scope.profile.to_owned())),
            Ok("alpha".into())
        );
        assert_eq!(
            identity.with_live_model_login(&access, "beta", |_| panic!("cross-profile login")),
            Err::<(), _>(Error::Forbidden)
        );
        let _replacement = identity.issue(&principal).unwrap();
        assert_eq!(
            identity.with_live_model_login(&access, "alpha", |_| panic!("replaced login")),
            Err::<(), _>(Error::Forbidden)
        );
    }

    #[tokio::test]
    async fn skill_reading_uses_the_live_profile_scope_after_middleware() {
        let identity = Arc::new(Identity {
            accounts: RwLock::default(),
            profiles: Vec::new(),
            editing: Mutex::default(),
            auth_file: None,
            memory_members: Vec::new(),
            sessions: Mutex::default(),
        });
        let principal = Principal {
            id: "notes-user".into(),
            role: Role::Profile,
            profile: Some("notes".into()),
        };
        let token = identity.issue(&principal).unwrap();
        let captured = Access(identity.session(token_digest(&token).unwrap()));
        assert!(
            identity
                .with_live_skill_access(&captured, |scope| {
                    assert!(identity.sessions.try_lock().is_err());
                    Ok(matches!(scope, SkillAccess::Profile("notes")))
                })
                .unwrap()
        );
        let replacement = identity.issue(&principal).unwrap();
        assert_eq!(
            identity.with_live_skill_access(&captured, |_| Ok(())),
            Err(Error::Forbidden)
        );
        let current = Access(identity.session(token_digest(&replacement).unwrap()));
        let mut headers = HeaderMap::new();
        headers.insert(
            header::AUTHORIZATION,
            format!("Bearer {replacement}").parse().unwrap(),
        );
        let response = logout(Extension(Some(identity.clone())), headers).await;
        assert_eq!(response.0["signed_out"], true);
        assert_eq!(
            identity.with_live_skill_access(&current, |_| Ok(())),
            Err(Error::Forbidden)
        );
    }

    #[tokio::test]
    async fn memory_access_requires_a_current_login_with_profile_scope() {
        let identity = Arc::new(Identity {
            accounts: RwLock::default(),
            profiles: Vec::new(),
            editing: Mutex::default(),
            auth_file: None,
            memory_members: vec![MemoryMember {
                principal: "notes-user".into(),
                profile: "notes".into(),
                affiliation: "notes-member".into(),
            }],
            sessions: Mutex::default(),
        });
        let profile = Principal {
            id: "notes-user".into(),
            role: Role::Profile,
            profile: Some("notes".into()),
        };
        let operator = Principal {
            id: "owner".into(),
            role: Role::Operator,
            profile: None,
        };
        let notes_token = identity.issue(&profile).unwrap();
        let operator_token = identity.issue(&operator).unwrap();
        let notes = Access(identity.session(token_digest(&notes_token).unwrap()));
        let owner = Access(identity.session(token_digest(&operator_token).unwrap()));

        assert_eq!(
            identity.with_live_memory_sharing(&notes, |actor, members| {
                assert!(identity.sessions.try_lock().is_err());
                assert_eq!(members, std::slice::from_ref(actor));
                Ok(actor.affiliation.clone())
            }),
            Ok("notes-member".into())
        );
        assert_eq!(
            identity.with_live_memory_sharing(&owner, |_, _| panic!("operator sharing scope")),
            Err::<(), _>(Error::Forbidden)
        );

        assert_eq!(
            identity.with_live_memory_access(&notes, "notes", || {
                assert!(identity.sessions.try_lock().is_err());
                Ok(())
            }),
            Ok(())
        );
        assert_eq!(
            identity.with_live_memory_access(&notes, "neighbor", || panic!("cross-profile access")),
            Err::<(), _>(Error::Forbidden)
        );
        assert_eq!(
            identity.with_live_memory_access(&owner, "neighbor", || Ok(())),
            Ok(())
        );
        assert_eq!(
            identity.with_live_memory_access(&Access(None), "notes", || panic!("legacy access")),
            Err::<(), _>(Error::Forbidden)
        );
        let replacement = identity.issue(&profile).unwrap();
        assert_eq!(
            identity.with_live_memory_sharing(&notes, |_, _| panic!("stale sharing scope")),
            Err::<(), _>(Error::Forbidden)
        );
        assert_eq!(
            identity.with_live_memory_access(&notes, "notes", || panic!("stale access")),
            Err::<(), _>(Error::Forbidden)
        );
        let current = Access(identity.session(token_digest(&replacement).unwrap()));
        let mut profile_headers = HeaderMap::new();
        profile_headers.insert(
            header::AUTHORIZATION,
            format!("Bearer {replacement}").parse().unwrap(),
        );
        let response = logout(Extension(Some(identity.clone())), profile_headers).await;
        assert_eq!(response.0["signed_out"], true);
        assert_eq!(
            identity
                .with_live_memory_sharing(&current, |_, _| panic!("shared access after logout")),
            Err::<(), _>(Error::Forbidden)
        );
        let mut headers = HeaderMap::new();
        headers.insert(
            header::AUTHORIZATION,
            format!("Bearer {operator_token}").parse().unwrap(),
        );
        assert_eq!(
            logout(Extension(Some(identity.clone())), headers).await.0["signed_out"],
            true
        );
        assert_eq!(
            identity.with_live_memory_access(&owner, "notes", || panic!("access after logout")),
            Err::<(), _>(Error::Forbidden)
        );
    }
    fn key(id: &str, role: Role, token: &str, expires_ms: Option<i64>) -> AccountConfig {
        AccountConfig {
            api_key: Some(KeyConfig {
                created_ms: 1_000,
                expires_ms,
            }),
            ..member(id, role, token)
        }
    }

    const WALL: i64 = 2_000_000;

    /// A key opens its own session with its role, and does not sign in.
    #[test]
    fn an_api_key_is_its_own_sign_in_with_its_role() {
        let identity = Identity::from_accounts(vec![
            member("olga", Role::Operator, &token('a')),
            key("ci", Role::Editor, &token('c'), None),
            key("scraper", Role::Viewer, &token('d'), Some(WALL + 60_000)),
        ])
        .unwrap();
        let proof = token_digest(&token('c')).unwrap();
        assert_eq!(live_sessions(&identity, "ci"), 0);
        let session = identity.key_session(proof, WALL).unwrap();
        assert_eq!(session.principal.id, "ci");
        assert!(session.principal.role == Role::Editor && session.active(Instant::now()));
        // Later requests use the session that is open; there is never a second one.
        let again = identity.key_session(proof, WALL).unwrap();
        assert!(Arc::ptr_eq(&session.revoked, &again.revoked));
        assert_eq!(live_sessions(&identity, "ci"), 1);
        let access = Access(Some(session));
        assert_eq!(access.studio_role(), Some(StudioRole::Editor));
        assert!(access.authenticated_operator() && access.approval_scope().is_none());
        assert!(identity.with_live_session(&access, |_| Ok(())).is_ok());
        // The name and the key do not sign in, and the answer is that of a wrong token.
        assert_eq!(
            identity.sign_in("ci", &token('c')).err(),
            Some(StatusCode::UNAUTHORIZED)
        );
        assert_eq!(
            identity.sign_in("ci", &token('e')).err(),
            Some(StatusCode::UNAUTHORIZED)
        );
        // A person's token opens nothing by itself, and neither does an unknown one.
        for other in ['a', 'e'] {
            assert!(
                identity
                    .key_session(token_digest(&token(other)).unwrap(), WALL)
                    .is_none()
            );
        }
        // The list says which entries are keys, and nothing about their tokens.
        let listed = identity.members();
        let ci = listed.iter().find(|entry| entry["id"] == "ci").unwrap();
        assert_eq!(ci["role"], "editor");
        assert_eq!(ci["signed_in"], true);
        assert_eq!(ci["api_key"]["expires_ms"], json!(null));
        assert!(listed.iter().find(|entry| entry["id"] == "olga").unwrap()["api_key"].is_null());
        let text = serde_json::to_string(&listed).unwrap();
        assert!(
            !text.contains(&token('c')) && !text.contains("sha256") && !text.contains("verifier")
        );
    }

    /// A key stops at its end: no session is opened after it, and a session
    /// opened before it does not last past it.
    #[test]
    fn an_api_key_does_not_outlive_its_end() {
        let identity = Identity::from_accounts(vec![
            member("olga", Role::Operator, &token('a')),
            key("scraper", Role::Viewer, &token('d'), Some(WALL + 50)),
        ])
        .unwrap();
        let proof = token_digest(&token('d')).unwrap();
        assert!(identity.key_session(proof, WALL + 50).is_none());
        assert!(identity.key_session(proof, WALL + 9_999_999).is_none());
        assert_eq!(live_sessions(&identity, "scraper"), 0);
        // Fifty milliseconds before the end: a session of at most fifty milliseconds.
        let session = identity.key_session(proof, WALL).unwrap();
        assert!(session.expires <= Instant::now() + Duration::from_millis(50));
        std::thread::sleep(Duration::from_millis(60));
        assert!(!session.active(Instant::now()));
        assert!(identity.key_session(proof, WALL + 60).is_none());
        // A key with no end opens sessions of the usual length, again and again.
        let lasting = Identity::from_accounts(vec![
            member("olga", Role::Operator, &token('a')),
            key("ci", Role::Viewer, &token('c'), None),
        ])
        .unwrap();
        let session = lasting
            .key_session(token_digest(&token('c')).unwrap(), i64::MAX - 1)
            .unwrap();
        assert!(session.expires > Instant::now() + TTL - Duration::from_secs(5));
    }

    /// Removing a key, changing its role or its end closes its session
    /// before the change returns, as for a person.
    #[test]
    fn a_removed_or_changed_api_key_loses_its_session_at_once() {
        let with = |entry: Option<AccountConfig>| {
            let mut entries = vec![member("olga", Role::Operator, &token('a'))];
            entries.extend(entry);
            entries
        };
        let proof = token_digest(&token('c')).unwrap();
        for next in [
            None,
            Some(key("ci", Role::Viewer, &token('c'), None)),
            Some(key("ci", Role::Editor, &token('c'), Some(WALL + 1))),
            Some(member("ci", Role::Editor, &token('c'))),
        ] {
            let identity =
                Identity::from_accounts(with(Some(key("ci", Role::Editor, &token('c'), None))))
                    .unwrap();
            let session = identity.key_session(proof, WALL).unwrap();
            let gone = next.is_none();
            let change = identity
                .adopt(with(next), change("olga"), |_| Ok(()))
                .unwrap();
            assert_eq!(change.removed.len() + change.changed.len(), 1);
            assert!(
                !session.active(Instant::now()),
                "the old session is still live"
            );
            assert_eq!(live_sessions(&identity, "ci"), 0);
            assert!(
                identity
                    .with_live_session(&Access(Some(session)), |_| Ok(()))
                    .is_err()
            );
            if gone {
                assert!(identity.key_session(proof, WALL).is_none());
            }
        }
        // The same key again is no change: the session stays.
        let identity =
            Identity::from_accounts(with(Some(key("ci", Role::Editor, &token('c'), None))))
                .unwrap();
        let session = identity.key_session(proof, WALL).unwrap();
        let same = with(Some(key("ci", Role::Editor, &token('c'), None)));
        assert!(
            identity
                .adopt(same, change("olga"), |_| Ok(()))
                .unwrap()
                .is_empty()
        );
        assert!(session.active(Instant::now()));
    }

    /// A key never owns the instance, never stands for a profile, and its
    /// end is after its start.
    #[test]
    fn an_api_key_is_an_editor_or_a_viewer() {
        let owner = || member("olga", Role::Operator, &token('a'));
        let refused = |entry: AccountConfig| Identity::from_accounts(vec![owner(), entry]).err();
        let message = Some("an API key is an editor or a viewer, with an end after its start");
        assert_eq!(
            refused(key("root", Role::Operator, &token('c'), None)),
            message
        );
        let mut profile = key("agent", Role::Profile, &token('c'), None);
        profile.profile = Some("notes".into());
        assert_eq!(refused(profile), message);
        assert_eq!(
            refused(key("old", Role::Viewer, &token('c'), Some(1_000))),
            message
        );
        assert_eq!(
            refused(key("old", Role::Viewer, &token('c'), Some(999))),
            message
        );
        // A key alone is not an instance: there must be an owner who is a person.
        assert_eq!(
            Identity::from_accounts(vec![key("ci", Role::Editor, &token('c'), None)]).err(),
            Some("configure at least one operator")
        );
        // A key and a person cannot share a token or a name.
        assert!(refused(key("ci", Role::Editor, &token('a'), None)).is_some());
        assert!(refused(key("olga", Role::Editor, &token('c'), None)).is_some());
        // A file written before keys existed reads as people only.
        let old: Vec<AccountConfig> = serde_json::from_value(json!([
            {"id": "olga", "role": "operator", "profile": null, "token_sha256": "a".repeat(64), "memory_affiliation": null}
        ]))
        .unwrap();
        assert!(old[0].api_key.is_none());
    }

    /// The command line writes a key next to the people, with only its hash.
    #[test]
    fn the_command_line_writes_a_key_with_only_its_hash() {
        let folder = std::env::temp_dir().join(format!("reddington-keys-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        let path = folder.join("members.json");
        let _ = std::fs::remove_file(&path);
        // There is no key before there is an owner.
        let early = write_key_entry_at(&path, "ci", "editor", None, WALL).unwrap_err();
        assert!(early.contains("create the owner first"), "{early}");
        assert!(!path.exists());
        write_member_entry_at(&path, "olga", "owner").unwrap();
        for (role, days, why) in [
            ("owner", None, "editor or viewer"),
            ("operator", None, "editor or viewer"),
            ("profile", None, "editor or viewer"),
            ("viewer", Some(0), "--days must be from 1 to 3650"),
            ("viewer", Some(3_651), "--days must be from 1 to 3650"),
        ] {
            let error = write_key_entry_at(&path, "ci", role, days, WALL).unwrap_err();
            assert!(error.contains(why), "{error}");
        }
        let forever = write_key_entry_at(&path, "ci", "editor", None, WALL).unwrap();
        let dated = write_key_entry_at(&path, "scraper", "viewer", Some(30), WALL).unwrap();
        assert_eq!(forever["expires_ms"], json!(null));
        assert_eq!(dated["expires_ms"], json!(WALL + 30 * 86_400_000));
        assert_eq!(dated["api_key"], json!(true));
        let again = write_key_entry_at(&path, "ci", "viewer", None, WALL).unwrap_err();
        assert!(again.contains("already exists"), "{again}");
        let stored = String::from_utf8(read_auth_file(&path).unwrap()).unwrap();
        for written in [&forever, &dated] {
            let secret = written["token"].as_str().unwrap();
            assert_eq!(secret.len(), 64);
            assert!(!stored.contains(secret), "a key was written to the file");
        }
        // The person's entry is written as before; the keys carry their dates.
        let entries: Vec<serde_json::Value> = serde_json::from_str(&stored).unwrap();
        assert!(entries[0].get("api_key").is_none());
        assert_eq!(
            entries[1]["api_key"],
            json!({"created_ms": WALL, "expires_ms": null})
        );
        assert_eq!(
            entries[2]["api_key"],
            json!({"created_ms": WALL, "expires_ms": WALL + 30 * 86_400_000})
        );
        // What was written is what a server loads, and the key it printed opens a session.
        let identity = Identity::from_accounts(parse_entries(&entries).unwrap()).unwrap();
        let proof = token_digest(dated["token"].as_str().unwrap()).unwrap();
        assert_eq!(
            identity.key_session(proof, WALL + 1).unwrap().principal.id,
            "scraper"
        );
        std::fs::remove_dir_all(&folder).unwrap();
    }
}
