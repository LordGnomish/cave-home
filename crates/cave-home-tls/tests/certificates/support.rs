// SPDX-License-Identifier: Apache-2.0
//! What the tests share: a data folder, somebody who gives certificates to
//! households, and a phone.

use cave_home_tls::{Certificates, Files, Name, provider};
use rcgen::{BasicConstraints, CertificateParams, CertifiedIssuer, IsCa, KeyPair};
use rustls::pki_types::{CertificateDer, ServerName};
use rustls::{ClientConfig, RootCertStore};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use tokio::io::{AsyncReadExt, AsyncWriteExt, DuplexStream, duplex};
use tokio_rustls::TlsConnector;
use tokio_rustls::client::TlsStream;

pub type TestError = Box<dyn std::error::Error + Send + Sync>;
pub type TestResult = Result<(), TestError>;

pub const DAY: Duration = Duration::from_secs(24 * 60 * 60);

/// 1 July 2026.
pub fn today() -> SystemTime {
    UNIX_EPOCH + DAY * 20_635
}

/// A folder of its own for a test, removed when it is over.
pub struct Scratch(PathBuf);

impl Scratch {
    pub fn new() -> std::io::Result<Self> {
        static NUMBER: AtomicU32 = AtomicU32::new(0);
        let number = NUMBER.fetch_add(1, Ordering::Relaxed);
        let name = format!("cave-home-tls-test-{}-{number}", std::process::id());
        let path = std::env::temp_dir().join(name);
        let _ = std::fs::remove_dir_all(&path);
        std::fs::create_dir_all(&path)?;
        Ok(Self(path))
    }

    pub fn path(&self) -> &Path {
        &self.0
    }

    pub fn kept(&self, name: &str) -> PathBuf {
        self.0.join("certificates").join(name)
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

pub fn names(names: &[&str]) -> Result<Vec<Name>, TestError> {
    names.iter().map(|name| Ok(name.parse()?)).collect()
}

/// A home with its certificates, and what it has said.
pub struct Home {
    pub certificates: Certificates,
    pub names: Vec<Name>,
    /// Those of them that somebody has written.
    pub written: Vec<Name>,
    said: Vec<String>,
}

impl Home {
    pub fn start(
        folder: &Scratch,
        files: Option<&Files>,
        called: &[&str],
        now: SystemTime,
    ) -> Result<Self, TestError> {
        let names = names(called)?;
        let mut said = Vec::new();
        let files = files.cloned();
        let certificates = Certificates::prepare(folder.path(), files, &names, &[], now, |line| {
            said.push(line);
        })?;
        Ok(Self {
            certificates,
            names,
            written: Vec::new(),
            said,
        })
    }

    pub fn look(&mut self, now: SystemTime) {
        let said = &mut self.said;
        self.certificates
            .look(&self.names, &self.written, now, |line| said.push(line));
    }

    /// What it has said since this was asked last.
    pub fn said(&mut self) -> Vec<String> {
        std::mem::take(&mut self.said)
    }

    /// Open an encrypted connection as a phone that trusts `authority` and has the
    /// address `name`.
    pub async fn open(&self, authority: &[u8], name: &str) -> Result<Connection, TestError> {
        let (phone, hub) = duplex(64 * 1024);
        let acceptor = self.certificates.acceptor();
        tokio::spawn(async move {
            let mut stream = acceptor.accept(hub).await?;
            let mut byte = [0];
            while stream.read(&mut byte).await? > 0 {
                stream.write_all(&byte).await?;
                stream.flush().await?;
            }
            stream.shutdown().await
        });
        let mut roots = RootCertStore::empty();
        roots.add(CertificateDer::from(authority.to_vec()))?;
        let config = ClientConfig::builder_with_provider(provider())
            .with_safe_default_protocol_versions()?
            .with_root_certificates(roots)
            .with_no_client_auth();
        let name = ServerName::try_from(name.to_owned())?;
        let stream = TlsConnector::from(Arc::new(config))
            .connect(name, phone)
            .await?;
        Ok(Connection(stream))
    }

    /// The same for a phone that trusts the authority of this home.
    pub async fn open_own(&self, name: &str) -> Result<Connection, TestError> {
        let authority = self.certificates.authority().der().to_vec();
        self.open(&authority, name).await
    }
}

pub struct Connection(TlsStream<DuplexStream>);

impl Connection {
    /// Whether the hub still answers.
    pub async fn works(&mut self) -> TestResult {
        self.0.write_all(b"!").await?;
        self.0.flush().await?;
        assert_eq!(self.0.read_u8().await?, b'!');
        Ok(())
    }

    /// The certificate that the hub has shown.
    pub fn shown(&self) -> Result<Vec<u8>, TestError> {
        let shown = self.0.get_ref().1.peer_certificates();
        let first = shown.and_then(<[_]>::first).ok_or("no certificate")?;
        Ok(first.to_vec())
    }
}

/// Somebody who gives certificates to households, and whom every phone trusts.
pub struct Giver(CertifiedIssuer<'static, KeyPair>);

impl Giver {
    pub fn new() -> Result<Self, TestError> {
        let mut params = CertificateParams::default();
        params.is_ca = IsCa::Ca(BasicConstraints::Unconstrained);
        Ok(Self(CertifiedIssuer::self_signed(
            params,
            KeyPair::generate()?,
        )?))
    }

    pub fn der(&self) -> &[u8] {
        self.0.der()
    }

    /// A certificate for `names` until `ends`, and its key, as PEM.
    pub fn give(&self, names: &[&str], ends: SystemTime) -> Result<[String; 2], TestError> {
        let key = KeyPair::generate()?;
        let names: Vec<String> = names.iter().map(|&name| name.to_owned()).collect();
        let mut params = CertificateParams::new(names)?;
        params.not_before = (today() - 60 * DAY).into();
        params.not_after = ends.into();
        let certificate = params.signed_by(&key, &self.0)?;
        Ok([certificate.pem(), key.serialize_pem()])
    }
}

/// Puts a certificate and its key into two files.
pub fn write(folder: &Scratch, [certificate, key]: &[String; 2]) -> Result<Files, TestError> {
    let files = Files {
        certificate: folder.path().join("fullchain.pem"),
        key: folder.path().join("privkey.pem"),
    };
    std::fs::write(&files.certificate, certificate)?;
    std::fs::write(&files.key, key)?;
    Ok(files)
}
