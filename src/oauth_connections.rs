//! OAuth2 connections. SQLite stores only endpoint URLs, scopes and the
//! *names* of the environment variables that hold the client id, client
//! secret and (optionally) a long-lived refresh token. Access tokens and
//! refresh tokens obtained at runtime live in process memory only: they are
//! never written to SQLite, logs, API responses, or workflow output.
use crate::integrations_hub::credential_template;
use crate::model::{Error, Result, valid_id, valid_text};
use crate::model_providers::{contains_secret_material, valid_env_name};
use crate::sqlite::SqliteStore;
use rusqlite::{OptionalExtension, params};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::ffi::OsString;
use std::path::PathBuf;
use std::process::Stdio;
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use tokio::io::AsyncWriteExt;
use tokio::process::Command;

/// Prefix of the virtual environment variable a connection's token is exposed
/// under to helper subprocesses.
pub const TOKEN_ENV_PREFIX: &str = "REDDINGTON_OAUTH_TOKEN_";
const MAX_CONNECTIONS: i64 = 64;
const PENDING_TTL_MS: i64 = 600_000;
const REFRESH_MARGIN_MS: i64 = 60_000;
const SELECT: &str =
    "SELECT id,workspace_id,name,template_id,grant_type,authorize_url,token_url,scopes,
    client_id_env,client_secret_env,refresh_token_env,created_ms,updated_ms FROM oauth_connections";

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct OAuthConnection {
    pub id: String,
    pub workspace_id: String,
    pub name: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub template_id: Option<String>,
    pub grant_type: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub authorize_url: Option<String>,
    pub token_url: String,
    pub scopes: String,
    pub client_id_env: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub client_secret_env: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub refresh_token_env: Option<String>,
    pub created_at: i64,
    pub updated_at: i64,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct OAuthDraft {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub workspace_id: Option<String>,
    #[serde(default)]
    pub template_id: Option<String>,
    #[serde(default)]
    pub grant_type: Option<String>,
    #[serde(default)]
    pub authorize_url: Option<String>,
    #[serde(default)]
    pub token_url: Option<String>,
    #[serde(default)]
    pub scopes: Option<String>,
    pub client_id_env: String,
    #[serde(default)]
    pub client_secret_env: Option<String>,
    #[serde(default)]
    pub refresh_token_env: Option<String>,
}

struct Token {
    access: String,
    refresh: Option<String>,
    expires_ms: i64,
}

struct Pending {
    connection_id: String,
    verifier: String,
    redirect_uri: String,
    created_ms: i64,
}

#[derive(Default)]
struct Runtime {
    connections: BTreeMap<String, OAuthConnection>,
    tokens: BTreeMap<String, Token>,
    pending: BTreeMap<String, Pending>,
}

fn runtime() -> std::sync::MutexGuard<'static, Runtime> {
    static RUNTIME: OnceLock<Mutex<Runtime>> = OnceLock::new();
    RUNTIME
        .get_or_init(Default::default)
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|elapsed| elapsed.as_millis() as i64)
        .unwrap_or(0)
}

/// Name of the virtual environment variable for a connection's access token.
pub fn token_env_name(id: &str) -> String {
    let suffix: String = id
        .chars()
        .map(|ch| {
            if ch.is_ascii_alphanumeric() {
                ch.to_ascii_uppercase()
            } else {
                '_'
            }
        })
        .collect();
    format!("{TOKEN_ENV_PREFIX}{suffix}")
}

/// Resolves a secret by environment variable name. OAuth token names resolve
/// to the in-memory access token; everything else reads the process env.
pub fn secret_value(name: &str) -> Option<OsString> {
    if name.starts_with(TOKEN_ENV_PREFIX) {
        let runtime = runtime();
        return runtime
            .tokens
            .get(name)
            .filter(|token| token.expires_ms > now_ms())
            .map(|token| OsString::from(&token.access));
    }
    std::env::var_os(name).filter(|value| !value.is_empty())
}

fn clean_url(url: Option<&str>, what: &str, required: bool) -> Result<Option<String>> {
    let Some(url) = url.map(str::trim).filter(|url| !url.is_empty()) else {
        return if required {
            Err(Error::Invalid(format!("{what} is required")))
        } else {
            Ok(None)
        };
    };
    let local = url.strip_prefix("http://").is_some_and(|rest| {
        let host = rest.split(['/', ':', '?', '#']).next().unwrap_or("");
        host == "127.0.0.1" || host == "localhost"
    });
    if !valid_text(url, 512, false)
        || !(url.starts_with("https://") || local)
        || url.contains('@')
        || contains_secret_material(url)
    {
        return Err(Error::Invalid(format!(
            "{what} must be an https URL without credentials"
        )));
    }
    Ok(Some(url.to_owned()))
}

fn clean_env(name: Option<&str>, what: &str) -> Result<Option<String>> {
    match name.map(str::trim).filter(|name| !name.is_empty()) {
        None => Ok(None),
        Some(name) if valid_env_name(name) && !name.starts_with(TOKEN_ENV_PREFIX) => {
            Ok(Some(name.to_owned()))
        }
        Some(_) => Err(Error::Invalid(format!(
            "{what} must be an environment variable name, not a secret value"
        ))),
    }
}

fn read(row: &rusqlite::Row<'_>) -> rusqlite::Result<OAuthConnection> {
    Ok(OAuthConnection {
        id: row.get(0)?,
        workspace_id: row.get(1)?,
        name: row.get(2)?,
        template_id: row.get(3)?,
        grant_type: row.get(4)?,
        authorize_url: row.get(5)?,
        token_url: row.get(6)?,
        scopes: row.get(7)?,
        client_id_env: row.get(8)?,
        client_secret_env: row.get(9)?,
        refresh_token_env: row.get(10)?,
        created_at: row.get(11)?,
        updated_at: row.get(12)?,
    })
}

/// Loads every connection into the in-memory registry used at dispatch time.
pub(crate) fn sync_registry(connection: &rusqlite::Connection) -> Result<()> {
    let mut statement = connection.prepare(SELECT)?;
    let rows = statement
        .query_map([], read)?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    let mut runtime = runtime();
    for row in rows {
        runtime.connections.insert(token_env_name(&row.id), row);
    }
    Ok(())
}

impl SqliteStore {
    pub fn create_oauth_connection(
        &mut self,
        draft: OAuthDraft,
        now: i64,
    ) -> Result<OAuthConnection> {
        if !valid_id(&draft.id) || !valid_text(&draft.name, 120, false) {
            return Err(Error::Invalid("invalid OAuth connection id or name".into()));
        }
        let workspace_id =
            crate::studio_workspaces::resolve_workspace_id(draft.workspace_id.as_deref())?;
        self.require_workspace(&workspace_id)?;
        let template = match draft.template_id.as_deref() {
            None => None,
            Some(id) => Some(
                credential_template(id)
                    .and_then(|template| template.oauth.map(|oauth| (template.id, oauth)))
                    .ok_or_else(|| Error::Invalid("template has no OAuth2 settings".into()))?,
            ),
        };
        let grant_type = draft.grant_type.as_deref().unwrap_or("authorization_code");
        if !matches!(
            grant_type,
            "authorization_code" | "client_credentials" | "refresh_token"
        ) {
            return Err(Error::Invalid(
                "grant_type must be authorization_code, client_credentials, or refresh_token"
                    .into(),
            ));
        }
        let authorize_url = clean_url(
            draft
                .authorize_url
                .as_deref()
                .or(template.map(|(_, oauth)| oauth.authorize_url)),
            "authorize_url",
            grant_type == "authorization_code",
        )?;
        let token_url = clean_url(
            draft
                .token_url
                .as_deref()
                .or(template.map(|(_, oauth)| oauth.token_url)),
            "token_url",
            true,
        )?
        .unwrap_or_default();
        let scopes = draft
            .scopes
            .as_deref()
            .or(template.map(|(_, oauth)| oauth.scopes))
            .unwrap_or("")
            .trim()
            .to_owned();
        if scopes.len() > 1_000 || contains_secret_material(&scopes) {
            return Err(Error::Invalid("invalid scopes".into()));
        }
        let client_id_env = clean_env(Some(&draft.client_id_env), "client_id_env")?
            .ok_or_else(|| Error::Invalid("client_id_env is required".into()))?;
        let client_secret_env = clean_env(draft.client_secret_env.as_deref(), "client_secret_env")?;
        let refresh_token_env = clean_env(draft.refresh_token_env.as_deref(), "refresh_token_env")?;
        if grant_type == "client_credentials" && client_secret_env.is_none() {
            return Err(Error::Invalid(
                "client_credentials requires client_secret_env".into(),
            ));
        }
        if grant_type == "refresh_token" && refresh_token_env.is_none() {
            return Err(Error::Invalid(
                "refresh_token grant requires refresh_token_env".into(),
            ));
        }
        let count: i64 =
            self.connection
                .query_row("SELECT COUNT(*) FROM oauth_connections", [], |row| {
                    row.get(0)
                })?;
        if count >= MAX_CONNECTIONS {
            return Err(Error::Capacity);
        }
        // Ids share a namespace with credential profiles so nodes can reference either.
        let taken: i64 = self.connection.query_row(
            "SELECT (SELECT COUNT(*) FROM oauth_connections WHERE id=?1)
                  + (SELECT COUNT(*) FROM credential_profiles WHERE id=?1)",
            [&draft.id],
            |row| row.get(0),
        )?;
        if taken > 0 {
            return Err(Error::Conflict(
                "an OAuth connection or credential profile already uses this id".into(),
            ));
        }
        // `acme-api`, `acme_api` and `Acme-Api` would keep their token under
        // one name, and a node bound to one would send the other's token.
        let slot = token_env_name(&draft.id);
        let mut others = self
            .connection
            .prepare("SELECT id FROM oauth_connections")?;
        let shared = others
            .query_map([], |row| row.get::<_, String>(0))?
            .filter_map(|id| id.ok())
            .any(|id| token_env_name(&id) == slot);
        drop(others);
        if shared {
            return Err(Error::Conflict(
                "another OAuth connection has an id that differs only in case or punctuation"
                    .into(),
            ));
        }
        self.connection.execute(
            "INSERT INTO oauth_connections(id,workspace_id,name,template_id,grant_type,authorize_url,token_url,
                scopes,client_id_env,client_secret_env,refresh_token_env,created_ms,updated_ms)
             VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?12)",
            params![draft.id, workspace_id, draft.name.trim(), template.map(|(id, _)| id), grant_type,
                    authorize_url, token_url, scopes, client_id_env, client_secret_env, refresh_token_env, now],
        )?;
        let created = self.oauth_connection(&draft.id)?;
        runtime()
            .connections
            .insert(token_env_name(&created.id), created.clone());
        Ok(created)
    }

    pub fn oauth_connection(&self, id: &str) -> Result<OAuthConnection> {
        self.find_oauth_connection(id)?.ok_or(Error::NotFound)
    }

    pub(crate) fn find_oauth_connection(&self, id: &str) -> Result<Option<OAuthConnection>> {
        Ok(self
            .connection
            .query_row(&format!("{SELECT} WHERE id=?1"), [id], read)
            .optional()?)
    }

    pub fn list_oauth_connections(&self) -> Result<Vec<OAuthConnection>> {
        let mut statement = self
            .connection
            .prepare(&format!("{SELECT} ORDER BY name,id"))?;
        let rows = statement.query_map([], read)?;
        Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
    }

    pub fn delete_oauth_connection(&mut self, id: &str) -> Result<()> {
        if self
            .connection
            .execute("DELETE FROM oauth_connections WHERE id=?1", [id])?
            != 1
        {
            return Err(Error::NotFound);
        }
        let name = token_env_name(id);
        let mut runtime = runtime();
        runtime.connections.remove(&name);
        runtime.tokens.remove(&name);
        runtime
            .pending
            .retain(|_, pending| pending.connection_id != id);
        Ok(())
    }
}

/// Status for API responses: which variables are set and whether a token is
/// held. Never includes a secret or a token.
pub fn status(connection: &OAuthConnection) -> Value {
    let present = |name: &Option<String>| {
        name.as_deref()
            .is_some_and(|name| std::env::var_os(name).is_some_and(|value| !value.is_empty()))
    };
    let name = token_env_name(&connection.id);
    let runtime = runtime();
    let token = runtime.tokens.get(&name);
    let now = now_ms();
    let has_refresh = token.is_some_and(|token| token.refresh.is_some())
        || present(&connection.refresh_token_env);
    let authorized = token.is_some_and(|token| token.expires_ms > now);
    json!({
        "client_id_present": present(&Some(connection.client_id_env.clone())),
        "client_secret_present": present(&connection.client_secret_env),
        "refresh_token_env_present": present(&connection.refresh_token_env),
        "authorized": authorized,
        "renewable": has_refresh || connection.grant_type == "client_credentials",
        "expires_at": token.filter(|token| token.expires_ms > now).map(|token| token.expires_ms),
        "token_env_var": name,
    })
}

fn random_token() -> Result<String> {
    use std::io::Read;
    let mut bytes = [0_u8; 32];
    std::fs::File::open("/dev/urandom")
        .and_then(|mut file| file.read_exact(&mut bytes))
        .map_err(|_| Error::Invalid("no secure random source is available".into()))?;
    Ok(base64url(&bytes))
}

fn base64url(bytes: &[u8]) -> String {
    const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";
    let mut out = String::new();
    for chunk in bytes.chunks(3) {
        let block = [
            chunk[0],
            *chunk.get(1).unwrap_or(&0),
            *chunk.get(2).unwrap_or(&0),
        ];
        let word = u32::from(block[0]) << 16 | u32::from(block[1]) << 8 | u32::from(block[2]);
        for index in 0..=chunk.len() {
            out.push(ALPHABET[(word >> (18 - 6 * index) & 63) as usize] as char);
        }
    }
    out
}

fn percent(text: &str) -> String {
    text.bytes()
        .map(|byte| match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                (byte as char).to_string()
            }
            other => format!("%{other:02X}"),
        })
        .collect()
}

/// Starts the authorization-code flow (with PKCE) and returns the URL the
/// operator must open. The client id is read from its environment variable.
pub fn begin_authorization(connection: &OAuthConnection, redirect_uri: &str) -> Result<String> {
    let authorize_url = connection
        .authorize_url
        .as_deref()
        .filter(|_| connection.grant_type == "authorization_code")
        .ok_or_else(|| {
            Error::Invalid("this connection does not use the authorization-code flow".into())
        })?;
    let client_id = std::env::var(&connection.client_id_env)
        .ok()
        .filter(|value| !value.is_empty())
        .ok_or_else(|| {
            Error::Invalid(format!(
                "{} is not set on the server",
                connection.client_id_env
            ))
        })?;
    let state = random_token()?;
    let verifier = random_token()?;
    let challenge = base64url(&Sha256::digest(verifier.as_bytes()));
    let now = now_ms();
    let mut runtime = runtime();
    runtime
        .pending
        .retain(|_, pending| now - pending.created_ms < PENDING_TTL_MS);
    if runtime.pending.len() >= 32 {
        return Err(Error::Capacity);
    }
    runtime.pending.insert(
        state.clone(),
        Pending {
            connection_id: connection.id.clone(),
            verifier,
            redirect_uri: redirect_uri.to_owned(),
            created_ms: now,
        },
    );
    let separator = if authorize_url.contains('?') {
        '&'
    } else {
        '?'
    };
    let mut url = format!(
        "{authorize_url}{separator}response_type=code&client_id={}&redirect_uri={}&state={state}&code_challenge={challenge}&code_challenge_method=S256",
        percent(&client_id),
        percent(redirect_uri),
    );
    if !connection.scopes.is_empty() {
        url.push_str(&format!("&scope={}", percent(&connection.scopes)));
    }
    Ok(url)
}

fn helper_path() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("integrations/oauth_token.py")
}

enum Grant {
    Code {
        code: String,
        verifier: String,
        redirect_uri: String,
    },
    Refresh(Option<String>),
    ClientCredentials,
}

async fn request_token(connection: &OAuthConnection, grant: Grant) -> Result<()> {
    let grant_type = match &grant {
        Grant::Code { .. } => "authorization_code",
        Grant::Refresh(_) => "refresh_token",
        Grant::ClientCredentials => "client_credentials",
    };
    let mut request = json!({
        "token_url": connection.token_url,
        "grant_type": grant_type,
        "scopes": connection.scopes,
        "client_id_env": connection.client_id_env,
        "client_secret_env": connection.client_secret_env,
        "refresh_token_env": connection.refresh_token_env,
    });
    let mut command = Command::new("/usr/bin/python3");
    command
        .args(["-I", "-u"])
        .arg(helper_path())
        .env_clear()
        .env("PATH", "/usr/bin:/bin")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .kill_on_drop(true);
    for name in [
        Some(&connection.client_id_env),
        connection.client_secret_env.as_ref(),
        connection.refresh_token_env.as_ref(),
    ]
    .into_iter()
    .flatten()
    {
        if let Some(value) = std::env::var_os(name) {
            command.env(name, value);
        }
    }
    let mut previous_refresh = None;
    match grant {
        Grant::Code {
            code,
            verifier,
            redirect_uri,
        } => {
            request["redirect_uri"] = json!(redirect_uri);
            command.env("REDDINGTON_OAUTH_CODE", code);
            command.env("REDDINGTON_OAUTH_VERIFIER", verifier);
        }
        Grant::Refresh(held) => {
            if let Some(held) = &held {
                command.env("REDDINGTON_OAUTH_REFRESH", held);
            }
            previous_refresh = held;
        }
        Grant::ClientCredentials => {}
    }
    let failed = |message: &str| Error::Invalid(format!("OAuth2 token request failed: {message}"));
    let mut child = command
        .spawn()
        .map_err(|_| failed("helper did not start"))?;
    let mut stdin = child
        .stdin
        .take()
        .ok_or_else(|| failed("helper did not start"))?;
    stdin
        .write_all(request.to_string().as_bytes())
        .await
        .map_err(|_| failed("helper did not start"))?;
    drop(stdin);
    let output = tokio::time::timeout(Duration::from_secs(20), child.wait_with_output())
        .await
        .map_err(|_| failed("timed out"))?
        .map_err(|_| failed("helper failed"))?;
    let reply: Value =
        serde_json::from_slice(&output.stdout).map_err(|_| failed("invalid helper reply"))?;
    if reply.get("ok") != Some(&json!(true)) {
        // The helper reports only its own fixed messages and the provider's error code.
        let message: String = reply["error"]
            .as_str()
            .unwrap_or("unknown error")
            .chars()
            .take(160)
            .collect();
        return Err(failed(&message));
    }
    let access = reply["access_token"]
        .as_str()
        .ok_or_else(|| failed("no access token"))?;
    let expires_ms = now_ms() + reply["expires_in"].as_i64().unwrap_or(3_600) * 1_000;
    runtime().tokens.insert(
        token_env_name(&connection.id),
        Token {
            access: access.to_owned(),
            refresh: reply["refresh_token"]
                .as_str()
                .map(str::to_owned)
                .or(previous_refresh),
            expires_ms,
        },
    );
    Ok(())
}

/// Finishes the authorization-code flow. Returns the connection id.
pub async fn complete_authorization(state: &str, code: &str) -> Result<String> {
    let (pending, connection) = {
        let mut runtime = runtime();
        let pending = runtime
            .pending
            .remove(state)
            .filter(|pending| now_ms() - pending.created_ms < PENDING_TTL_MS)
            .ok_or_else(|| Error::Invalid("unknown or expired OAuth2 state".into()))?;
        let connection = runtime
            .connections
            .get(&token_env_name(&pending.connection_id))
            .cloned()
            .ok_or(Error::NotFound)?;
        (pending, connection)
    };
    if code.is_empty() || code.len() > 2_048 {
        return Err(Error::Invalid("invalid authorization code".into()));
    }
    request_token(
        &connection,
        Grant::Code {
            code: code.to_owned(),
            verifier: pending.verifier,
            redirect_uri: pending.redirect_uri,
        },
    )
    .await?;
    Ok(connection.id)
}

/// Makes sure a usable access token is held for the connection, renewing it
/// with the refresh token or the client-credentials grant when needed.
pub async fn ensure_token(connection: &OAuthConnection, force: bool) -> Result<()> {
    let name = token_env_name(&connection.id);
    let held_refresh = {
        let runtime = runtime();
        let token = runtime.tokens.get(&name);
        if !force && token.is_some_and(|token| token.expires_ms - REFRESH_MARGIN_MS > now_ms()) {
            return Ok(());
        }
        token.and_then(|token| token.refresh.clone())
    };
    if connection.grant_type == "client_credentials" {
        return request_token(connection, Grant::ClientCredentials).await;
    }
    if held_refresh.is_some() || connection.refresh_token_env.is_some() {
        return request_token(connection, Grant::Refresh(held_refresh)).await;
    }
    Err(Error::Invalid(
        "OAuth2 connection is not authorized; open its authorize URL first".into(),
    ))
}

/// Whether a connection's token can be used: held and current, or held with
/// a refresh token that renews it on the next call.
pub fn token_known(name: &str) -> bool {
    runtime()
        .tokens
        .get(name)
        .is_some_and(|token| token.expires_ms > now_ms() || token.refresh.is_some())
}

/// Called before a helper is spawned with a credential: when the variable is
/// an OAuth token name, renew the token if it is missing or about to expire.
/// Failures are left for the helper to report as a missing credential.
pub async fn refresh_for_env(name: &str) {
    if !name.starts_with(TOKEN_ENV_PREFIX) {
        return;
    }
    let connection = runtime().connections.get(name).cloned();
    if let Some(connection) = connection {
        let _ = ensure_token(&connection, false).await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn token_names_and_encoding_are_stable() {
        assert_eq!(
            token_env_name("google-main"),
            "REDDINGTON_OAUTH_TOKEN_GOOGLE_MAIN"
        );
        assert_eq!(base64url(b"hello"), "aGVsbG8");
        assert_eq!(base64url(&[0xfb, 0xff]), "-_8");
        // RFC 7636 appendix B.
        let challenge = base64url(&Sha256::digest(
            b"dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk",
        ));
        assert_eq!(challenge, "E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM");
        assert_eq!(percent("a b&c/d"), "a%20b%26c%2Fd");
        assert!(secret_value("REDDINGTON_OAUTH_TOKEN_NOT_AUTHORIZED").is_none());
    }

    #[test]
    fn drafts_take_env_names_and_https_urls_only() {
        assert!(
            clean_env(Some("GOOGLE_CLIENT_SECRET"), "x")
                .unwrap()
                .is_some()
        );
        assert!(clean_env(Some("sk-abcdefghijklmnopqrstuvwxyz123456"), "x").is_err());
        assert!(clean_env(Some("REDDINGTON_OAUTH_TOKEN_X"), "x").is_err());
        assert!(clean_url(Some("http://evil.example/token"), "token_url", true).is_err());
        assert!(clean_url(Some("https://user:pw@example.com/token"), "token_url", true).is_err());
        assert!(
            clean_url(Some("https://example.com/token"), "token_url", true)
                .unwrap()
                .is_some()
        );
        assert!(
            clean_url(Some("http://127.0.0.1:9/token"), "token_url", true)
                .unwrap()
                .is_some()
        );
        assert!(
            clean_url(
                Some("http://localhost.evil.example/token"),
                "token_url",
                true
            )
            .is_err()
        );
        assert!(clean_url(None, "token_url", true).is_err());
    }

    #[test]
    fn a_connection_token_counts_as_a_configured_secret() {
        let held = |name: &str, expires_ms: i64, refresh: Option<&str>| {
            runtime().tokens.insert(
                name.to_owned(),
                Token {
                    access: "access-value".into(),
                    refresh: refresh.map(str::to_owned),
                    expires_ms,
                },
            );
        };
        let configured = |name: &str| crate::model_providers::secret_configured(Some(name));
        held("REDDINGTON_OAUTH_TOKEN_P71_LIVE", now_ms() + 60_000, None);
        held(
            "REDDINGTON_OAUTH_TOKEN_P71_RENEWABLE",
            1,
            Some("refresh-value"),
        );
        held("REDDINGTON_OAUTH_TOKEN_P71_SPENT", 1, None);
        // A connector or profile that uses the token is shown as configured.
        assert!(configured("REDDINGTON_OAUTH_TOKEN_P71_LIVE"));
        assert!(configured("REDDINGTON_OAUTH_TOKEN_P71_RENEWABLE"));
        assert!(!configured("REDDINGTON_OAUTH_TOKEN_P71_SPENT"));
        assert!(!configured("REDDINGTON_OAUTH_TOKEN_P71_NEVER_AUTHORIZED"));
    }
}
