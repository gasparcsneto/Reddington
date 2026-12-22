//! Explicit PostgreSQL 17+ TCP/TLS without plaintext negotiation or operation replay.

use super::{PostgresAdmissionStore, SESSION_OPTIONS, storage_error};
use crate::model::{Error, Result};
use openssl::pkey::PKey;
use openssl::ssl::{SslConnector, SslMethod, SslVerifyMode, SslVersion};
use openssl::x509::{X509, X509StoreContext, store::X509StoreBuilder};
use postgres::config::{SslMode, SslNegotiation};
use postgres::tls::{MakeTlsConnect, TlsConnect};
use postgres::{Client, Config, Socket};
use postgres_openssl::{MakeTlsConnector, TlsConnector};
use std::fs::OpenOptions;
use std::future::Future;
use std::io::{self, Read};
use std::net::SocketAddr;
use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
use std::path::Path;
use std::pin::Pin;
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};
use std::task::{Context, Poll};
use std::time::Duration;
use tokio::io::{AsyncRead, AsyncWrite, ReadBuf};
use tokio::time::{Instant, Sleep, sleep_until};
use zeroize::Zeroizing;

const STARTUP_LIMIT: Duration = Duration::from_secs(3);
const INACTIVITY_LIMIT: Duration = Duration::from_secs(8);
const MAX_PEM_BYTES: u64 = 256 * 1024;

pub struct TcpTlsEndpoint<'a> {
    pub address: SocketAddr,
    pub server_name: &'a str,
    pub database: &'a str,
    pub ca_bundle: &'a Path,
}

pub struct ClientCertificate<'a> {
    pub chain: &'a Path,
    pub private_key: &'a Path,
}

impl PostgresAdmissionStore {
    /// Make one explicit connection attempt. Reopening after loss never replays a request.
    pub fn connect_tcp_tls(
        endpoint: &TcpTlsEndpoint<'_>,
        role: &str,
        certificate: Option<&ClientCertificate<'_>>,
    ) -> Result<Self> {
        Self::attach(connect_tcp_tls(endpoint, role, certificate)?)
    }
}

pub(super) fn connect_tcp_tls(
    endpoint: &TcpTlsEndpoint<'_>,
    role: &str,
    certificate: Option<&ClientCertificate<'_>>,
) -> Result<Client> {
    if endpoint.address.port() == 0
        || endpoint.address.ip().is_unspecified()
        || !dns_name(endpoint.server_name)
        || endpoint.database.is_empty()
        || role.is_empty()
    {
        return Err(Error::Invalid("invalid PostgreSQL TLS endpoint".into()));
    }
    let tls = connector(endpoint.ca_bundle, certificate)?;
    let established = Arc::new(AtomicBool::new(false));
    let client = Config::new()
        .host(endpoint.server_name)
        .hostaddr(endpoint.address.ip())
        .port(endpoint.address.port())
        .dbname(endpoint.database)
        .user(role)
        .ssl_mode(SslMode::Require)
        .ssl_negotiation(SslNegotiation::Direct)
        .connect_timeout(STARTUP_LIMIT)
        .tcp_user_timeout(INACTIVITY_LIMIT)
        .options(SESSION_OPTIONS)
        .notice_callback(|_| {})
        .connect(DeadlineConnector {
            tls,
            deadline: Instant::now() + STARTUP_LIMIT,
            established: Arc::clone(&established),
        })
        .map_err(storage_error)?;
    established.store(true, Ordering::Relaxed);
    Ok(client)
}

fn dns_name(name: &str) -> bool {
    name.len() <= 253
        && !name
            .as_bytes()
            .iter()
            .all(|byte| byte.is_ascii_digit() || *byte == b'.')
        && name.split('.').all(|label| {
            !label.is_empty()
                && label.len() <= 63
                && !label.starts_with('-')
                && !label.ends_with('-')
                && label
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-')
        })
}

fn read_pem(path: &Path, private: bool) -> Result<Zeroizing<Vec<u8>>> {
    let invalid = || Error::Invalid("invalid PostgreSQL TLS credential file".into());
    if !path.is_absolute() {
        return Err(invalid());
    }
    let file = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)
        .map_err(|_| invalid())?;
    let info = file.metadata().map_err(|_| invalid())?;
    // SAFETY: This call only reads the effective UID of this process.
    let euid = unsafe { libc::geteuid() };
    if !info.is_file() || (private && (info.mode() & 0o077 != 0 || info.uid() != euid)) {
        return Err(invalid());
    }
    let mut bytes = Zeroizing::new(Vec::new());
    file.take(MAX_PEM_BYTES + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| invalid())?;
    if bytes.is_empty() || bytes.len() as u64 > MAX_PEM_BYTES {
        return Err(invalid());
    }
    Ok(bytes)
}

fn connector(
    ca_bundle: &Path,
    identity: Option<&ClientCertificate<'_>>,
) -> Result<MakeTlsConnector> {
    let invalid = |_| Error::Invalid("invalid PostgreSQL TLS trust or identity".into());
    let ca = read_pem(ca_bundle, false)?;
    let roots = X509::stack_from_pem(&ca).map_err(invalid)?;
    if roots.is_empty() {
        return Err(Error::Invalid("empty PostgreSQL TLS trust store".into()));
    }
    let mut store = X509StoreBuilder::new().map_err(invalid)?;
    for root in roots {
        store.add_cert(root).map_err(invalid)?;
    }
    let mut tls = SslConnector::builder(SslMethod::tls_client()).map_err(invalid)?;
    tls.set_cert_store(store.build());
    let ssl_index = X509StoreContext::ssl_idx().map_err(invalid)?;
    tls.set_verify_callback(SslVerifyMode::PEER, move |verified, context| {
        verified
            && context
                .ex_data(ssl_index)
                .is_some_and(|ssl| ssl.selected_alpn_protocol() == Some(b"postgresql".as_slice()))
    });
    tls.set_min_proto_version(Some(SslVersion::TLS1_2))
        .map_err(invalid)?;
    tls.set_alpn_protos(b"\x0apostgresql").map_err(invalid)?;
    if let Some(identity) = identity {
        let chain = read_pem(identity.chain, false)?;
        let chain = X509::stack_from_pem(&chain).map_err(invalid)?;
        let (leaf, intermediates) = chain
            .split_first()
            .ok_or_else(|| Error::Invalid("empty PostgreSQL client chain".into()))?;
        tls.set_certificate(leaf).map_err(invalid)?;
        for certificate in intermediates {
            tls.add_extra_chain_cert(certificate.to_owned())
                .map_err(invalid)?;
        }
        let key = read_pem(identity.private_key, true)?;
        let key = PKey::private_key_from_pem_passphrase(&key, b"").map_err(invalid)?;
        tls.set_private_key(&key).map_err(invalid)?;
        tls.check_private_key().map_err(invalid)?;
    }
    let mut connector = MakeTlsConnector::new(tls.build());
    connector.set_callback(|config, _| {
        config.set_verify_hostname(true);
        Ok(())
    });
    Ok(connector)
}

struct DeadlineConnector {
    tls: MakeTlsConnector,
    deadline: Instant,
    established: Arc<AtomicBool>,
}

impl MakeTlsConnect<Socket> for DeadlineConnector {
    type Stream = <TlsConnector as TlsConnect<DeadlineIo>>::Stream;
    type TlsConnect = DeadlineHandshake;
    type Error = openssl::error::ErrorStack;

    fn make_tls_connect(
        &mut self,
        host: &str,
    ) -> std::result::Result<Self::TlsConnect, Self::Error> {
        let tls = <MakeTlsConnector as MakeTlsConnect<DeadlineIo>>::make_tls_connect(
            &mut self.tls,
            host,
        )?;
        Ok(DeadlineHandshake {
            tls,
            deadline: self.deadline,
            established: Arc::clone(&self.established),
        })
    }
}

struct DeadlineHandshake {
    tls: TlsConnector,
    deadline: Instant,
    established: Arc<AtomicBool>,
}

impl TlsConnect<Socket> for DeadlineHandshake {
    type Stream = <TlsConnector as TlsConnect<DeadlineIo>>::Stream;
    type Error = <TlsConnector as TlsConnect<DeadlineIo>>::Error;
    type Future = <TlsConnector as TlsConnect<DeadlineIo>>::Future;

    fn connect(self, socket: Socket) -> Self::Future {
        self.tls.connect(DeadlineIo {
            socket,
            deadline: self.deadline,
            established: self.established,
            reads: Wait::default(),
            writes: Wait::default(),
        })
    }
}

#[derive(Debug)]
struct DeadlineIo {
    socket: Socket,
    deadline: Instant,
    established: Arc<AtomicBool>,
    reads: Wait,
    writes: Wait,
}

#[derive(Debug, Default)]
struct Wait {
    timer: Option<Pin<Box<Sleep>>>,
    established: bool,
}

impl Wait {
    fn poll<T>(
        &mut self,
        result: Poll<io::Result<T>>,
        startup: Instant,
        established: bool,
        cx: &mut Context<'_>,
    ) -> Poll<io::Result<T>> {
        if self.established != established {
            self.established = established;
            self.timer = None;
        }
        if !established && Instant::now() >= startup {
            return Poll::Ready(Err(io::Error::from(io::ErrorKind::TimedOut)));
        }
        if result.is_ready() {
            self.timer = None;
            return result;
        }
        let timer = self.timer.get_or_insert_with(|| {
            Box::pin(sleep_until(if established {
                Instant::now() + INACTIVITY_LIMIT
            } else {
                startup
            }))
        });
        if timer.as_mut().poll(cx).is_ready() {
            return Poll::Ready(Err(io::Error::from(io::ErrorKind::TimedOut)));
        }
        Poll::Pending
    }
}

impl AsyncRead for DeadlineIo {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        let io = &mut *self;
        let result = Pin::new(&mut io.socket).poll_read(cx, buf);
        io.reads.poll(
            result,
            io.deadline,
            io.established.load(Ordering::Relaxed),
            cx,
        )
    }
}

impl AsyncWrite for DeadlineIo {
    fn poll_write(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<io::Result<usize>> {
        let io = &mut *self;
        let result = Pin::new(&mut io.socket).poll_write(cx, buf);
        io.writes.poll(
            result,
            io.deadline,
            io.established.load(Ordering::Relaxed),
            cx,
        )
    }

    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        let io = &mut *self;
        let result = Pin::new(&mut io.socket).poll_flush(cx);
        io.writes.poll(
            result,
            io.deadline,
            io.established.load(Ordering::Relaxed),
            cx,
        )
    }

    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        let io = &mut *self;
        let result = Pin::new(&mut io.socket).poll_shutdown(cx);
        io.writes.poll(
            result,
            io.deadline,
            io.established.load(Ordering::Relaxed),
            cx,
        )
    }
}
