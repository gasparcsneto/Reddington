use postgres::config::SslMode;
use postgres::{Config, NoTls};
use std::error::Error;
use std::path::Path;
use std::time::{Duration, Instant};

fn verify(arguments: Vec<String>) -> Result<serde_json::Value, Box<dyn Error + Send + Sync>> {
    let [socket, port, user, database] = arguments.as_slice() else {
        return Err("expected the disposable cluster's socket, port, user and database".into());
    };
    if !Path::new(socket).is_absolute() {
        return Err("the local probe requires an absolute Unix socket directory".into());
    }
    let mut config = Config::new();
    config
        .host_path(socket)
        .port(port.parse()?)
        .user(user)
        .dbname(database)
        .ssl_mode(SslMode::Disable)
        .connect_timeout(Duration::from_secs(2));
    let mut first = config.connect(NoTls)?;
    let mut other = config.connect(NoTls)?;
    let listen: String = first.query_one("SHOW listen_addresses", &[])?.get(0);
    assert!(listen.is_empty());
    first.batch_execute("CREATE TABLE driver_probe(id int PRIMARY KEY, value int); INSERT INTO driver_probe VALUES (1, 7);")?;
    other.batch_execute("SET statement_timeout='150ms'; SET lock_timeout='100ms';")?;

    let start = Instant::now();
    let cancelled = other.query("SELECT pg_sleep(5)", &[]).unwrap_err();
    let statement_ms = start.elapsed().as_secs_f64() * 1_000.0;
    assert_eq!(cancelled.code().map(|code| code.code()), Some("57014"));
    let mut held = first.transaction()?;
    held.query_one("SELECT value FROM driver_probe WHERE id=1 FOR UPDATE", &[])?;
    let start = Instant::now();
    let locked = other
        .execute("UPDATE driver_probe SET value=99 WHERE id=1", &[])
        .unwrap_err();
    let lock_ms = start.elapsed().as_secs_f64() * 1_000.0;
    assert_eq!(locked.code().map(|code| code.code()), Some("55P03"));
    held.rollback()?;
    let value: i32 = other
        .query_one("SELECT value FROM driver_probe WHERE id=1", &[])?
        .get(0);
    assert_eq!(value, 7);
    assert_eq!(
        other.execute("UPDATE driver_probe SET value=8 WHERE id=1", &[])?,
        1
    );
    Ok(serde_json::json!({
        "unix_socket_peer": true, "blocking_pool": true, "listener_disabled": true,
        "statement_timeout_sqlstate": "57014", "statement_observed_ms": statement_ms,
        "lock_timeout_sqlstate": "55P03", "lock_observed_ms": lock_ms,
        "timed_out_write_preserved_value": true, "session_reused_after_timeout": true
    }))
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn Error + Send + Sync>> {
    let arguments = std::env::args().skip(1).collect();
    let result = tokio::task::spawn_blocking(move || verify(arguments)).await??;
    println!("{result}");
    Ok(())
}
