//! Real PostgreSQL on loopback, with disposable peer credentials and Unix admin.

use super::{client_as, counts, fixture, postgres_authority::grant_fixture_roles, request};
use openssl::ssl::{SslAcceptor, SslFiletype, SslMethod};
use reddington::model::{Error, Publication};
use reddington::ports::{ExecutionEvents, ExecutionQueue, WorkflowStore};
use reddington::postgres_admission::{
    ClientCertificate, LocalWorkerSession, PostgresAdmissionStore, TcpTlsEndpoint, migrate,
};
use std::fs;
use std::net::{Ipv4Addr, SocketAddr, TcpListener};
use std::os::unix::fs::{PermissionsExt, symlink};
use std::path::PathBuf;
use std::time::{Duration, Instant};

#[test]
#[ignore = "requires the isolated disposable PostgreSQL TLS fixture"]
fn postgres_loopback_tls_contract() {
    const COORDINATOR: &str = "rdd_coordinator";
    const WORKER: &str = "rdd_worker";
    let mut admin = client_as(&std::env::var("REDDINGTON_TEST_PG_ROLE").unwrap());
    let socket = PathBuf::from(std::env::var_os("REDDINGTON_TEST_PG_SOCKET").unwrap());
    let root = socket.parent().unwrap();
    let port: u16 = std::env::var("REDDINGTON_TEST_PG_PORT")
        .unwrap()
        .parse()
        .unwrap();
    let settings = admin
        .query_one(
            "SELECT current_setting('listen_addresses'), current_setting('data_directory')",
            &[],
        )
        .unwrap();
    assert_eq!(settings.get::<_, String>(0), "127.0.0.1");
    assert_eq!(
        PathBuf::from(settings.get::<_, String>(1)),
        root.join("data")
    );
    migrate(&mut admin).unwrap();
    grant_fixture_roles(&mut admin);

    let ca = root.join("ca.pem");
    let chain = root.join("coordinator.pem");
    let key = root.join("coordinator.key");
    let coordinator = ClientCertificate {
        chain: &chain,
        private_key: &key,
    };
    let endpoint = TcpTlsEndpoint {
        address: SocketAddr::from((Ipv4Addr::LOCALHOST, port)),
        server_name: "db.reddington.test",
        database: "postgres",
        ca_bundle: &ca,
    };
    let open = |endpoint: &_, credential: Option<&_>| {
        PostgresAdmissionStore::connect_tcp_tls(endpoint, COORDINATOR, credential)
    };
    let before = counts(&mut admin);
    let foreign_ca = root.join("wrong-ca.pem");
    let wrong_name = TcpTlsEndpoint {
        server_name: "wrong.reddington.test",
        ..endpoint
    };
    let wrong_trust = TcpTlsEndpoint {
        ca_bundle: &foreign_ca,
        ..endpoint
    };
    for target in [&wrong_name, &wrong_trust] {
        assert!(matches!(
            open(target, Some(&coordinator)),
            Err(Error::Storage(_))
        ));
    }
    assert!(matches!(open(&endpoint, None), Err(Error::Storage(_))));
    let untrusted_chain = root.join("untrusted.pem");
    let untrusted_key = root.join("untrusted.key");
    let untrusted = ClientCertificate {
        chain: &untrusted_chain,
        private_key: &untrusted_key,
    };
    assert!(matches!(
        open(&endpoint, Some(&untrusted)),
        Err(Error::Storage(_))
    ));

    let worker_chain = root.join("worker.pem");
    let worker_key = root.join("worker.key");
    let worker = ClientCertificate {
        chain: &worker_chain,
        private_key: &worker_key,
    };
    assert!(matches!(
        open(&endpoint, Some(&worker)),
        Err(Error::Storage(_))
    ));
    fs::set_permissions(&key, fs::Permissions::from_mode(0o644)).unwrap();
    assert!(matches!(
        open(&endpoint, Some(&coordinator)),
        Err(Error::Invalid(_))
    ));
    fs::set_permissions(&key, fs::Permissions::from_mode(0o600)).unwrap();
    let link = root.join("credential-link");
    symlink(&key, &link).unwrap();
    let linked = ClientCertificate {
        chain: &chain,
        private_key: &link,
    };
    assert!(matches!(
        open(&endpoint, Some(&linked)),
        Err(Error::Invalid(_))
    ));
    assert!(
        postgres::Config::new()
            .hostaddr(Ipv4Addr::LOCALHOST.into())
            .port(port)
            .dbname("postgres")
            .user(COORDINATOR)
            .ssl_mode(postgres::config::SslMode::Disable)
            .connect(postgres::NoTls)
            .is_err()
    );
    assert_eq!(counts(&mut admin), before);

    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    let wrong_protocol = TcpTlsEndpoint {
        address: listener.local_addr().unwrap(),
        ..endpoint
    };
    let mut acceptor = SslAcceptor::mozilla_intermediate(SslMethod::tls_server()).unwrap();
    acceptor
        .set_certificate_chain_file(root.join("server.pem"))
        .unwrap();
    acceptor
        .set_private_key_file(root.join("server.key"), SslFiletype::PEM)
        .unwrap();
    let acceptor = acceptor.build();
    let peer = std::thread::spawn(move || {
        let (stream, _) = listener.accept().unwrap();
        stream
            .set_read_timeout(Some(Duration::from_secs(4)))
            .unwrap();
        stream
            .set_write_timeout(Some(Duration::from_secs(4)))
            .unwrap();
        assert!(acceptor.accept(stream).is_err());
    });
    assert!(matches!(
        open(&wrong_protocol, Some(&coordinator)),
        Err(Error::Storage(_))
    ));
    peer.join().unwrap();

    // A socket that accepts but sends nothing exercises the startup deadline.
    let silent = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    let dormant = TcpTlsEndpoint {
        address: silent.local_addr().unwrap(),
        ..endpoint
    };
    let started = Instant::now();
    assert!(matches!(
        open(&dormant, Some(&coordinator)),
        Err(Error::Storage(_))
    ));
    let startup_ms = started.elapsed().as_millis();
    assert!((2500..6000).contains(&startup_ms), "{startup_ms}");
    drop(silent);

    let mut queue = open(&endpoint, Some(&coordinator)).unwrap();
    let row = admin
        .query_one(
            "SELECT a.pid, s.ssl, s.client_dn FROM pg_stat_activity a JOIN pg_stat_ssl s USING(pid)
         WHERE a.usename=$1",
            &[&COORDINATOR],
        )
        .unwrap();
    let pid: i32 = row.get(0);
    assert!(row.get::<_, bool>(1));
    assert!(row.get::<_, String>(2).contains("rdd_fixture_coordinator"));
    queue
        .publish(Publication {
            workflow: fixture(88),
            expected_revision: None,
        })
        .unwrap();
    let admission = queue
        .submit(request("pure", Some("tls-stable")), 1)
        .unwrap();
    let accepted_counts = counts(&mut admin);
    let events = queue.events(admission.run_id, 0, 100).unwrap().len();

    let terminated: bool = admin
        .query_one("SELECT pg_terminate_backend($1, 2000)", &[&pid])
        .unwrap()
        .get(0);
    assert!(terminated);
    assert!(matches!(
        queue.submit(request("pure", Some("tls-stable")), 2),
        Err(Error::Storage(_))
    ));
    drop(queue);
    let mut queue = open(&endpoint, Some(&coordinator)).unwrap();
    let reused = queue
        .submit(request("pure", Some("tls-stable")), 3)
        .unwrap();
    assert!(reused.reused);
    assert_eq!(reused.run_id, admission.run_id);
    assert_eq!(
        queue.events(admission.run_id, 0, 100).unwrap().len(),
        events
    );
    assert_eq!(counts(&mut admin), accepted_counts);

    let unix = PostgresAdmissionStore::connect_unix(
        &socket,
        port,
        "postgres",
        &std::env::var("REDDINGTON_TEST_PG_ROLE").unwrap(),
    )
    .unwrap();
    let sample = |store: &PostgresAdmissionStore| {
        let started = Instant::now();
        assert_eq!(store.stats().unwrap().queued, 1);
        started.elapsed().as_micros()
    };
    for _ in 0..8 {
        sample(&unix);
        sample(&queue);
    }
    let mut unix_samples = Vec::new();
    let mut tls_samples = Vec::new();
    for index in 0..48 {
        if index % 2 == 0 {
            unix_samples.push(sample(&unix));
            tls_samples.push(sample(&queue));
        } else {
            tls_samples.push(sample(&queue));
            unix_samples.push(sample(&unix));
        }
    }
    let summarize = |mut samples: Vec<u128>| {
        samples.sort_unstable();
        [samples[23], samples[45]]
    };
    let unix_us = summarize(unix_samples);
    let tls_us = summarize(tls_samples);
    drop(unix);
    let mut session = LocalWorkerSession::connect_tcp_tls(
        &endpoint,
        (COORDINATOR, &coordinator),
        (WORKER, &worker),
    )
    .unwrap();
    let claim = session.claim().unwrap().unwrap();
    assert_eq!(claim.run_id, admission.run_id);
    assert_eq!(claim.worker, WORKER);
    session.heartbeat(&claim).unwrap();
    session.finish(&claim, &claim.input).unwrap();

    let before_lock = counts(&mut admin);
    let mut lock = admin.transaction().unwrap();
    lock.batch_execute("SELECT version FROM reddington_pure.metadata WHERE singleton FOR UPDATE")
        .unwrap();
    assert!(
        matches!(queue.submit(request("pure", Some("tls-locked")), 5), Err(Error::Storage(reason)) if reason.contains("55P03"))
    );
    lock.rollback().unwrap();
    assert_eq!(counts(&mut admin), before_lock);
    println!(
        "{}",
        serde_json::json!({"stalled_handshake_ms":startup_ms,
        "stats_samples_per_transport":48, "stats_us_p50_p95":{"unix": unix_us,"tls":tls_us}})
    );
}
