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

#[derive(Clone)]
struct Account {
    principal: Principal,
    verifier: DigestBytes,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct AccountConfig {
    id: String,
    role: Role,
    profile: Option<String>,
    token_sha256: String,
    memory_affiliation: Option<String>,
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
}

/// Why a change to the members was not made.
#[derive(Debug, PartialEq, Eq)]
pub enum MemberError {
    Missing,
    Refused(String),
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
        let data = read_auth_file(&auth_path()?)?;
        let configs: Vec<AccountConfig> =
            serde_json::from_slice(&data).map_err(|_| "invalid operator configuration JSON")?;
        Ok(Some(Arc::new(Self::from_accounts(configs)?)))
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
        } in configs
        {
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
        })
    }

    fn session(&self, key: DigestBytes) -> Option<Session> {
        self.sessions
            .lock()
            .ok()?
            .get(&key)
            .filter(|session| session.active(Instant::now()))
            .cloned()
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
    Ok(json!({
        "token": token,
        "entry": {"id": id, "role": role, "profile": null, "token_sha256": verifier, "memory_affiliation": null},
    }))
}

/// Creates a member and appends it to the sign-in file (creating the file for
/// the first owner). Returns the one-time token and the file path; a running
/// server takes the member in when an owner reloads the members.
pub fn write_member_entry(id: &str, role: &str) -> Result<serde_json::Value, String> {
    let path = auth_path()?;
    let mut entries: Vec<serde_json::Value> = if path.exists() {
        serde_json::from_slice(&read_auth_file(&path)?)
            .map_err(|_| "invalid operator configuration JSON".to_owned())?
    } else {
        Vec::new()
    };
    let mut made = new_member_entry(id, role)?;
    entries.push(made["entry"].take());
    Identity::from_accounts(parse_entries(&entries)?).map_err(|message| match message {
        "invalid or repeated principal" => format!("a member called {id} already exists"),
        "configure at least one operator" => "the first member must be an owner".to_owned(),
        other => other.to_owned(),
    })?;
    write_auth_file(&path, &entries)?;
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
                json!({
                    "id": principal.id,
                    "role": studio_role(principal.role).map_or("profile", StudioRole::as_str),
                    "profile": principal.profile,
                    "signed_in": live.contains(&principal.id),
                })
            })
            .collect();
        members.sort_by(|left, right| left["id"].as_str().cmp(&right["id"].as_str()));
        members
    }
}

impl Identity {
    /// Swaps in the Studio members `configs` describes. `commit` runs after
    /// every check has passed and before anything changes in memory. Sessions
    /// of members that were removed or whose role or token changed are ended.
    fn adopt(
        &self,
        configs: Vec<AccountConfig>,
        actor: &str,
        commit: impl FnOnce() -> Result<(), String>,
    ) -> Result<serde_json::Value, MemberError> {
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
        if profile_view(&current) != profile_view(&next_accounts)
            || sharing(&self.memory_members) != sharing(&next.memory_members)
        {
            return Err(
                "profile principals and memory sharing change only when the server restarts".into(),
            );
        }
        if !next_accounts
            .get(actor)
            .is_some_and(|account| account.principal.role == Role::Operator)
        {
            return Err("you must remain an owner".into());
        }
        let (mut added, mut removed, mut changed) = (Vec::new(), Vec::new(), Vec::new());
        for (id, account) in current.iter() {
            match next_accounts.get(id) {
                None => removed.push(id.clone()),
                Some(next)
                    if next.principal.role != account.principal.role
                        || next.verifier != account.verifier =>
                {
                    changed.push(id.clone());
                }
                Some(_) => {}
            }
        }
        added.extend(
            next_accounts
                .keys()
                .filter(|id| !current.contains_key(*id))
                .cloned(),
        );
        commit()?;
        *current = next_accounts;
        drop(current);
        if let Ok(mut sessions) = self.sessions.lock() {
            sessions.retain(|_, session| {
                let stale = removed.contains(&session.principal.id)
                    || changed.contains(&session.principal.id);
                if stale {
                    session.revoked.store(true, Ordering::Release);
                }
                !stale
            });
        }
        added.sort();
        removed.sort();
        changed.sort();
        Ok(json!({ "added": added, "removed": removed, "changed": changed }))
    }

    /// Re-reads the sign-in file, so members added or edited there take effect without a restart.
    pub fn reload_members(&self, actor: &str) -> Result<serde_json::Value, MemberError> {
        let _editing = self
            .editing
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let data = read_auth_file(&auth_path()?)?;
        let configs = serde_json::from_slice(&data)
            .map_err(|_| "invalid operator configuration JSON".to_owned())?;
        self.adopt(configs, actor, || Ok(()))
    }

    /// Changes a member's role (`Some`) or removes the member (`None`), in the
    /// sign-in file and in the running server. Nobody edits their own entry,
    /// which also keeps at least one owner.
    pub fn edit_member(
        &self,
        actor: &str,
        id: &str,
        role: Option<&str>,
    ) -> Result<serde_json::Value, MemberError> {
        if id == actor {
            return Err("you cannot change or remove your own membership".into());
        }
        let _editing = self
            .editing
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let path = auth_path()?;
        let mut entries: Vec<serde_json::Value> =
            serde_json::from_slice(&read_auth_file(&path)?)
                .map_err(|_| "invalid operator configuration JSON".to_owned())?;
        let index = entries
            .iter()
            .position(|entry| entry["id"] == json!(id))
            .ok_or(MemberError::Missing)?;
        if entries[index]["role"] == json!("profile") {
            return Err("profile principals change only when the server restarts".into());
        }
        match role {
            Some(role) => entries[index]["role"] = json!(stored_role(role)?),
            None => {
                entries.remove(index);
            }
        }
        self.adopt(parse_entries(&entries)?, actor, || {
            write_auth_file(&path, &entries)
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
    let account = config
        .accounts
        .read()
        .ok()
        .and_then(|accounts| accounts.get(&login.id).cloned());
    let (Some(proof), Some(account)) = (token_digest(&login.token), account) else {
        return failure(StatusCode::UNAUTHORIZED, "Invalid operator credentials");
    };
    if !bool::from(proof.ct_eq(&account.verifier)) {
        return failure(StatusCode::UNAUTHORIZED, "Invalid operator credentials");
    }
    match config.issue(&account.principal) {
        Ok(token) => Json(json!({
            "token":token,"principal":account.principal,"expires_in":TTL.as_secs(),
            "studio_role":studio_role(account.principal.role).map(StudioRole::as_str),
            "memory_sharing":config.memory_member(&account.principal).is_some()
        }))
        .into_response(),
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

#[cfg(test)]
mod tests {
    use super::*;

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

    #[tokio::test]
    async fn skill_reading_uses_the_live_profile_scope_after_middleware() {
        let identity = Arc::new(Identity {
            accounts: RwLock::default(),
            profiles: Vec::new(),
            editing: Mutex::default(),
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
}
