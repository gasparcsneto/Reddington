//! The `reddington doctor` command: the checks of
//! `reddington::studio_doctor`, with the two things only the command knows
//! put first: the address the server would listen on and the members file.
//!
//! Exit code 0 when nothing failed (warnings included), 1 when something
//! did, 64 for a wrong way of calling it.
use crate::{container_bind_allowed, identity};
use reddington::studio_doctor;
use reddington::studio_system::{Level, SelfCheckItem};
use std::net::{IpAddr, Ipv4Addr, SocketAddr, TcpStream};
use std::path::Path;
use std::time::Duration;

const USAGE: &str = "usage: reddington doctor [--json]";

/// Whether the report is wanted as JSON.
pub(crate) fn parse(arguments: &[String]) -> Result<bool, String> {
    match arguments {
        [] => Ok(false),
        [flag] if flag == "--json" => Ok(true),
        _ => Err(USAGE.into()),
    }
}

pub(crate) fn abort(message: &str) -> ! {
    eprintln!("{message}");
    std::process::exit(64);
}

/// The address the server would listen on, read as the server reads it,
/// and whether anything answers there now.
fn address(raw: Option<String>, in_container: bool) -> (SelfCheckItem, Option<SocketAddr>) {
    let raw = raw.unwrap_or_else(|| "127.0.0.1:3217".into());
    let Ok(address) = raw.parse::<SocketAddr>() else {
        return (
            SelfCheckItem::new(
                "listen_address",
                Level::Failed,
                "REDDINGTON_ADDR is not an address and a port",
                Some("write it as 127.0.0.1:3217: the server does not start while it is wrong"),
            ),
            None,
        );
    };
    if !address.ip().is_loopback() && !in_container {
        return (
            SelfCheckItem::new(
                "listen_address",
                Level::Failed,
                format!(
                    "{address} is not an address of this machine alone: the server refuses to listen there"
                ),
                Some(
                    "use 127.0.0.1 and a port; inside a container that publishes the port on 127.0.0.1 only, set REDDINGTON_CONTAINER=1",
                ),
            ),
            Some(address),
        );
    }
    // An address of every interface is reached on this machine itself.
    let reached = if address.ip().is_unspecified() {
        SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), address.port())
    } else {
        address
    };
    let answers = TcpStream::connect_timeout(&reached, Duration::from_millis(400)).is_ok();
    let said = if answers {
        "something answers there now (a server is running)"
    } else {
        "nothing answers there now (no server is running)"
    };
    (
        SelfCheckItem::new(
            "listen_address",
            Level::Ok,
            format!("{address}; {said}"),
            None,
        ),
        Some(address),
    )
}

/// The members file, read as the server reads it.
fn members(loaded: Result<bool, String>, address: Option<SocketAddr>) -> SelfCheckItem {
    match loaded {
        Err(message) => SelfCheckItem::new(
            "members",
            Level::Failed,
            format!("the members file is not read: {message}"),
            Some(
                "correct the file REDDINGTON_AUTH_FILE names (reddington auth-entry <id> <role> --write adds an entry): the server does not start while it is wrong",
            ),
        ),
        Ok(true) => SelfCheckItem::new(
            "members",
            Level::Ok,
            "sign-in is set up: the members file is read",
            None,
        ),
        Ok(false) => {
            let open = address
                .and_then(|address| reddington::ops_guard::open_without_sign_in(address, false));
            match open {
                Some(warning) => SelfCheckItem::new(
                    "members",
                    Level::Warning,
                    warning,
                    Some("set REDDINGTON_AUTH_FILE to a members file, or listen on 127.0.0.1 only"),
                ),
                None => SelfCheckItem::new(
                    "members",
                    Level::Ok,
                    "no sign-in is set up: whoever reaches the address is the operator, and it is reached from this machine only",
                    None,
                ),
            }
        }
    }
}

/// Makes every check, prints the report, and returns the exit code.
pub(crate) fn run(path: &Path, json: bool) -> i32 {
    let (listen, listens_on) = address(
        std::env::var("REDDINGTON_ADDR").ok(),
        container_bind_allowed(),
    );
    let loaded = identity::Identity::load()
        .map(|identity| identity.is_some())
        .map_err(|error| error.to_string());
    let mut checks = vec![listen, members(loaded, listens_on)];
    // The sandbox settings are read before the database is opened, as the server does.
    checks.extend(studio_doctor::settings());
    checks.extend(studio_doctor::database(path));
    let report = studio_doctor::report(checks);
    if !studio_doctor::shows_no_secret(&report) {
        eprintln!("the report held what looks like a secret and is not shown");
        return 1;
    }
    if json {
        match serde_json::to_string_pretty(&report) {
            Ok(text) => println!("{text}"),
            Err(_) => return 1,
        }
    } else {
        print!("{}", studio_doctor::lines(&report));
    }
    if report.ok { 0 } else { 1 }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn strings(words: &[&str]) -> Vec<String> {
        words.iter().map(|word| (*word).to_owned()).collect()
    }

    #[test]
    fn it_takes_one_flag_and_nothing_else() {
        assert_eq!(parse(&[]), Ok(false));
        assert_eq!(parse(&strings(&["--json"])), Ok(true));
        for wrong in [
            vec!["--yaml"],
            vec!["--json", "--json"],
            vec!["json"],
            vec!["--json", "more"],
            vec![""],
        ] {
            assert_eq!(parse(&strings(&wrong)), Err(USAGE.to_owned()), "{wrong:?}");
        }
    }

    #[test]
    fn the_address_is_read_as_the_server_reads_it() {
        // Nothing set: the server's own default, on this machine alone.
        let (found, at) = address(None, false);
        assert_eq!(found.level, Level::Ok);
        assert!(found.detail.starts_with("127.0.0.1:3217; "), "{found:?}");
        assert_eq!(at, Some("127.0.0.1:3217".parse().unwrap()));
        // Not an address.
        for wrong in [
            "",
            "localhost",
            "127.0.0.1",
            "3217",
            "127.0.0.1:port",
            "http://127.0.0.1:3217",
        ] {
            let (found, at) = address(Some(wrong.into()), false);
            assert_eq!((found.level, at), (Level::Failed, None), "{wrong}");
            assert!(found.fix.is_some());
        }
        // Every interface: refused outside a container, taken inside one.
        let (found, at) = address(Some("0.0.0.0:3217".into()), false);
        assert_eq!(found.level, Level::Failed);
        assert!(
            found.detail.contains("refuses to listen there"),
            "{found:?}"
        );
        assert_eq!(at, Some("0.0.0.0:3217".parse().unwrap()));
        let (found, _) = address(Some("0.0.0.0:3217".into()), true);
        assert_eq!(found.level, Level::Ok, "{found:?}");
        let (found, _) = address(Some("[::1]:4000".into()), false);
        assert_eq!(found.level, Level::Ok, "{found:?}");
    }

    #[test]
    fn it_says_whether_something_answers_at_the_address() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let (found, _) = address(Some(format!("127.0.0.1:{port}")), false);
        assert!(
            found
                .detail
                .ends_with("something answers there now (a server is running)"),
            "{found:?}"
        );
        // Every interface is reached on this machine itself.
        let (found, _) = address(Some(format!("0.0.0.0:{port}")), true);
        assert!(
            found
                .detail
                .ends_with("something answers there now (a server is running)"),
            "{found:?}"
        );
        drop(listener);
        let (found, _) = address(Some(format!("127.0.0.1:{port}")), false);
        assert!(
            found
                .detail
                .ends_with("nothing answers there now (no server is running)"),
            "{found:?}"
        );
    }

    #[test]
    fn the_members_file_is_fine_missing_or_wrong() {
        let here: Option<SocketAddr> = Some("127.0.0.1:3217".parse().unwrap());
        let everywhere: Option<SocketAddr> = Some("0.0.0.0:3217".parse().unwrap());
        assert_eq!(members(Ok(true), here).level, Level::Ok);
        assert_eq!(members(Ok(true), everywhere).level, Level::Ok);
        assert_eq!(members(Ok(false), here).level, Level::Ok);
        // Open to every interface with no sign-in: the server's own warning.
        let open = members(Ok(false), everywhere);
        assert_eq!(open.level, Level::Warning);
        assert!(open.detail.contains("without sign-in"), "{open:?}");
        // An address that could not be read says nothing about who reaches it.
        assert_eq!(members(Ok(false), None).level, Level::Ok);
        let wrong = members(Err("invalid operator configuration JSON".into()), here);
        assert_eq!(wrong.level, Level::Failed);
        assert_eq!(
            wrong.detail,
            "the members file is not read: invalid operator configuration JSON"
        );
    }
}
