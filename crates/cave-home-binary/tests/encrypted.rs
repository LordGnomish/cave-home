// SPDX-License-Identifier: Apache-2.0
//! `cave-home run` with its encrypted page and the encrypted port for its devices, as
//! a process, and what a person learns from what it prints. The certificates are made
//! while the tests run.

mod address;
mod scratch;

use address::own_address;
use cave_home_tls::{Authority, Files, provider};
use rcgen::{BasicConstraints, CertificateParams, CertifiedIssuer, IsCa, KeyPair};
use rustls::pki_types::{CertificateDer, ServerName};
use rustls::{ClientConfig, RootCertStore};
use scratch::Scratch;
use std::fs;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{Ipv4Addr, SocketAddr, TcpListener, TcpStream};
use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::sync::Arc;
use std::sync::mpsc::{Receiver, channel};
use std::thread;
use std::time::{Duration, Instant, SystemTime};

type TestError = Box<dyn std::error::Error>;
type TestResult = Result<(), TestError>;

/// Upper bound for any single step. No test expects one to be quick.
const WAIT: Duration = Duration::from_secs(60);
const DAY: Duration = Duration::from_secs(24 * 60 * 60);
const DOMAIN: &str = "home.example.org";

/// A home that runs, on an address of its own.
struct Home {
    process: Child,
    lines: Receiver<String>,
    printed: Vec<String>,
    address: Ipv4Addr,
    page: u16,
    /// The port for devices without encryption, and the one with it.
    plain: u16,
    encrypted: u16,
}

impl Drop for Home {
    fn drop(&mut self) {
        let _ = self.process.kill();
        let _ = self.process.wait();
    }
}

/// Ports that nobody uses on `address`.
fn free_ports(address: Ipv4Addr) -> std::io::Result<[u16; 4]> {
    let open = [(); 4].map(|()| TcpListener::bind((address, 0)));
    let mut ports = [0; 4];
    for (port, listener) in ports.iter_mut().zip(open) {
        *port = listener?.local_addr()?.port();
    }
    Ok(ports)
}

impl Home {
    /// Start the home in `folder`. `http` and `mqtt` are what stands in these
    /// sections. An `encrypted_port` is a free one unless one stands there; `<page>` is
    /// that of the page.
    fn start(folder: &Path, http: &str, mqtt: &str) -> Result<Self, TestError> {
        Self::start_as(folder, "", http, mqtt)
    }

    /// The same for one with these `others` as further sections.
    fn start_with(folder: &Path, others: &str) -> Result<Self, TestError> {
        Self::start_as(folder, others, "", "")
    }

    fn start_as(folder: &Path, others: &str, http: &str, mqtt: &str) -> Result<Self, TestError> {
        let address = own_address();
        let [own, plain, encrypted, page] = free_ports(address)?;
        let mqtt = if mqtt.contains("encrypted_port") {
            mqtt.replace("<page>", &page.to_string())
        } else {
            format!("encrypted_port: {encrypted}, {mqtt}")
        };
        let settings = folder.join("configuration.yaml");
        fs::write(
            &settings,
            format!("{others}http: {{{http}}}\nmqtt: {{server: {{{mqtt}}}}}\n"),
        )?;
        fs::set_permissions(folder, PermissionsExt::from_mode(0o700))?;
        let host = address.to_string();
        let [own, for_devices, for_the_page] = [own, plain, page].map(|port| port.to_string());
        let mut process = Command::new("sh")
            .args(["-c", "exec \"$0\" \"$@\" 2>&1"])
            .arg(env!("CARGO_BIN_EXE_cave-home"))
            .args(["run", "--bind", &host, "--port", &own])
            .args(["--device-bind", &host, "--device-port", &for_devices])
            .args(["--portal-bind", &host, "--portal-port", &for_the_page])
            .arg("--data-dir")
            .arg(folder)
            .stdout(Stdio::piped())
            .spawn()?;
        let output = process.stdout.take().ok_or("no output")?;
        let (sender, lines) = channel();
        thread::spawn(move || {
            for line in BufReader::new(output).lines().map_while(Result::ok) {
                if sender.send(line).is_err() {
                    break;
                }
            }
        });
        let mut home = Self {
            process,
            lines,
            printed: Vec::new(),
            address,
            page,
            plain,
            encrypted,
        };
        home.wait_for("the page of your home is at")?;
        Ok(home)
    }

    /// The next line with `text` in it.
    fn wait_for(&mut self, text: &str) -> Result<String, TestError> {
        loop {
            let line = self.lines.recv_timeout(WAIT);
            let line = line.map_err(|_| format!("no `{text}`: {:#?}", self.printed))?;
            self.printed.push(line.clone());
            if line.contains(text) {
                return Ok(line);
            }
        }
    }

    fn said(&self, text: &str) -> bool {
        self.printed.iter().any(|line| line.contains(text))
    }

    fn at(&self, port: u16) -> SocketAddr {
        (self.address, port).into()
    }

    /// What is answered to `GET path`, over a plain connection.
    fn plain(&self, path: &str) -> Result<String, TestError> {
        let mut stream = connect(self.at(self.page))?;
        ask(&mut stream, &self.at(self.page).to_string(), path)
    }

    /// The same over HTTPS, for somebody who trusts `authority` and has opened `name`.
    fn encrypted(&self, authority: &[u8], name: &str, path: &str) -> Result<String, TestError> {
        let mut stream = trusting(authority, name, connect(self.at(self.page))?)?;
        ask(&mut stream, &format!("{name}:{}", self.page), path)
    }

    /// Press Ctrl-C and wait for the end.
    fn stop(mut self) -> TestResult {
        let sent = Command::new("kill")
            .args(["-s", "INT", &self.process.id().to_string()])
            .status()?;
        assert!(sent.success());
        self.wait_for("home stopped cleanly")?;
        assert!(self.process.wait()?.success());
        Ok(())
    }
}

fn connect(address: SocketAddr) -> Result<TcpStream, TestError> {
    let stream = TcpStream::connect(address)?;
    stream.set_read_timeout(Some(WAIT))?;
    Ok(stream)
}

type Encrypted = rustls::StreamOwned<rustls::ClientConnection, TcpStream>;

/// `stream`, encrypted by somebody who trusts `authority` and calls the home `name`.
fn trusting(authority: &[u8], name: &str, stream: TcpStream) -> Result<Encrypted, TestError> {
    let mut roots = RootCertStore::empty();
    roots.add(CertificateDer::from(authority.to_vec()))?;
    let config = ClientConfig::builder_with_provider(provider())
        .with_safe_default_protocol_versions()?
        .with_root_certificates(roots)
        .with_no_client_auth();
    let name = ServerName::try_from(name.to_owned())?;
    let mut stream = rustls::StreamOwned::new(
        rustls::ClientConnection::new(Arc::new(config), name)?,
        stream,
    );
    while stream.conn.is_handshaking() {
        stream.conn.complete_io(&mut stream.sock)?;
    }
    Ok(stream)
}

fn ask(stream: &mut (impl Read + Write), host: &str, path: &str) -> Result<String, TestError> {
    write!(
        stream,
        "GET {path} HTTP/1.1\r\nHost: {host}\r\nConnection: close\r\n\r\n"
    )?;
    stream.flush()?;
    let mut answer = Vec::new();
    stream.read_to_end(&mut answer)?;
    Ok(String::from_utf8_lossy(&answer).into_owned())
}

/// Whether the broker lets in a device that signs in with `password` (MQTT 3.1.1,
/// section 3.1).
fn signs_in(stream: &mut (impl Read + Write), password: &str) -> Result<bool, TestError> {
    let mut body = b"\x00\x04MQTT\x04\xc2\x00\x3c".to_vec();
    for text in ["lamp", "home", password] {
        body.extend(u16::try_from(text.len())?.to_be_bytes());
        body.extend(text.bytes());
    }
    let mut packet = vec![0x10, u8::try_from(body.len())?];
    packet.extend(body);
    stream.write_all(&packet)?;
    stream.flush()?;
    let mut answer = [0; 4];
    Ok(stream.read_exact(&mut answer).is_ok() && answer == [0x20, 2, 0, 0])
}

fn password_of_the_devices(folder: &Path) -> Result<String, TestError> {
    let text = fs::read_to_string(folder.join("device-sign-in.txt"))?;
    let password = text.lines().find_map(|line| line.strip_prefix("password:"));
    Ok(password.ok_or("no password")?.trim().to_owned())
}

/// What `cave-home <arguments>` prints about the home in `folder`, and whether it
/// ended well.
fn says(folder: &Path, arguments: &[&str]) -> Result<(String, bool), TestError> {
    let output = Command::new(env!("CARGO_BIN_EXE_cave-home"))
        .args(arguments)
        .arg("--data-dir")
        .arg(folder)
        .output()?;
    let all = [output.stdout, output.stderr].concat();
    Ok((String::from_utf8(all)?, output.status.success()))
}

/// Nobody has written anything: the page is there as before, and encrypted as well.
#[test]
fn a_new_home_has_its_page_and_its_port_for_devices_in_both_ways() -> TestResult {
    let folder = Scratch::new()?;
    let (said, is_well) = says(folder.path(), &["certificate"])?;
    assert!(
        !is_well && said.contains("makes one when it starts"),
        "{said}"
    );

    let home = Home::start(folder.path(), "", "")?;
    let authority = Authority::load(folder.path())?.ok_or("no authority")?;
    assert!(home.said(&format!("is at http://{}:{}", home.address, home.page)));
    assert!(home.said(&format!("takes port {}", home.encrypted)));
    assert!(home.plain("/sign-in")?.starts_with("HTTP/1.1 200"));
    let host = home.address.to_string();
    let answer = home.encrypted(authority.der(), &host, "/sign-in")?;
    assert!(answer.starts_with("HTTP/1.1 200"), "{answer}");
    assert!(answer.contains("__Host-cave-home-session="), "{answer}");
    assert!(
        home.plain("/certificate")?
            .contains(&authority.fingerprint())
    );

    let password = password_of_the_devices(folder.path())?;
    assert!(signs_in(&mut connect(home.at(home.plain))?, &password)?);
    let device = connect(home.at(home.encrypted))?;
    assert!(signs_in(
        &mut trusting(authority.der(), &host, device)?,
        &password
    )?);
    let device = connect(home.at(home.encrypted))?;
    assert!(!signs_in(
        &mut trusting(authority.der(), &host, device)?,
        "wrong"
    )?);

    for (language, expected) in [
        ("en", "Certificate Trust Settings"),
        ("de", "Zertifikatsvertrauenseinstellungen"),
        ("tr", "Sertifika Güven Ayarları"),
    ] {
        let (said, is_well) = says(folder.path(), &["certificate", "--language", language])?;
        assert!(is_well, "{said}");
        for expected in [
            expected,
            &authority.fingerprint(),
            &authority.thumbprint(),
            &authority.title(),
        ] {
            assert!(said.contains(expected), "{expected}: {said}");
        }
    }
    home.stop()
}

#[test]
fn a_household_can_do_without_plain_connections() -> TestResult {
    let folder = Scratch::new()?;
    let home = Home::start(folder.path(), "https_only: true", "unencrypted: false")?;
    let authority = Authority::load(folder.path())?.ok_or("no authority")?;
    let at = format!("https://{}:{}", home.address, home.page);
    assert!(home.said(&format!("the page of your home is at {at} ")));
    let answer = home.plain("/")?;
    assert!(answer.starts_with("HTTP/1.1 307"), "{answer}");
    assert!(answer.contains(&format!("location: {at}/\r\n")), "{answer}");
    assert!(home.plain("/certificate")?.starts_with("HTTP/1.1 200"));
    assert!(TcpStream::connect(home.at(home.plain)).is_err());
    let password = password_of_the_devices(folder.path())?;
    let device = connect(home.at(home.encrypted))?;
    let host = home.address.to_string();
    assert!(signs_in(
        &mut trusting(authority.der(), &host, device)?,
        &password
    )?);
    assert!(home.said("they have to encrypt the connection"));
    home.stop()
}

/// An address inside the home says nothing about the names of the page outside, under
/// which somebody may have a proxy.
#[test]
fn only_a_name_in_the_internet_says_that_there_is_no_other() -> TestResult {
    let folder = Scratch::new()?;
    for (written, status) in [
        ("internal_url: \"http://192.168.1.20:8123\"", "200"),
        ("external_url: \"https://home.example.org\"", "421"),
    ] {
        let home = Home::start_with(folder.path(), &format!("homeassistant: {{{written}}}\n"))?;
        let mut stream = connect(home.at(home.page))?;
        let answer = ask(&mut stream, "home.example.net", "/sign-in")?;
        let expected = format!("HTTP/1.1 {status}");
        assert!(answer.starts_with(&expected), "{written}: {answer}");
        home.stop()?;
    }
    Ok(())
}

/// Only the old lamps are let in without encryption.
#[test]
fn a_household_can_keep_the_plain_port_to_some_devices() -> TestResult {
    let folder = Scratch::new()?;
    // The connections of a test come from 127.0.0.1.
    for (who, is_let_in) in [("127.0.0.1", true), ("192.0.2.30", false)] {
        let home = Home::start(folder.path(), "", &format!("unencrypted: [{who}]"))?;
        let password = password_of_the_devices(folder.path())?;
        let mut device = connect(home.at(home.plain))?;
        let is_in = signs_in(&mut device, &password).unwrap_or_default();
        assert_eq!(is_in, is_let_in, "{who}");
        home.stop()?;
    }
    Ok(())
}

/// Somebody who gives certificates to households.
struct Giver(CertifiedIssuer<'static, KeyPair>);

impl Giver {
    fn new() -> Result<Self, TestError> {
        let mut params = CertificateParams::default();
        params.is_ca = IsCa::Ca(BasicConstraints::Unconstrained);
        let key = KeyPair::generate()?;
        Ok(Self(CertifiedIssuer::self_signed(params, key)?))
    }

    /// Put a certificate that lasts `days` into `files`.
    fn give(&self, files: &Files, days: u32) -> TestResult {
        let key = KeyPair::generate()?;
        let mut params = CertificateParams::new(vec![DOMAIN.to_owned()])?;
        params.not_before = (SystemTime::now() - 100 * DAY).into();
        params.not_after = (SystemTime::now() - 50 * DAY + days * DAY).into();
        let certificate = params.signed_by(&key, &self.0)?;
        fs::write(&files.certificate, certificate.pem())?;
        fs::write(&files.key, key.serialize_pem())?;
        Ok(())
    }
}

#[test]
fn a_household_brings_a_certificate_and_renews_it_while_the_home_runs() -> TestResult {
    let (folder, giver) = (Scratch::new()?, Giver::new()?);
    let files = Files {
        certificate: folder.path().join("fullchain.pem"),
        key: folder.path().join("privkey.pem"),
    };
    let http = "ssl_certificate: fullchain.pem, ssl_key: privkey.pem, \
                strict_transport_security: true";
    // It has ended: the home starts, says which file it is, and stays encrypted.
    giver.give(&files, 10)?;
    let (said, is_well) = {
        fs::write(
            folder.path().join("configuration.yaml"),
            format!("http: {{{http}}}\n"),
        )?;
        says(folder.path(), &["check-config"])?
    };
    assert!(
        !is_well && said.contains("fullchain.pem` ended on"),
        "{said}"
    );
    let mut home = Home::start(folder.path(), http, "")?;
    assert!(home.said("fullchain.pem` ended on"), "{:#?}", home.printed);
    let authority = Authority::load(folder.path())?.ok_or("no authority")?;
    let own = home.address.to_string();
    let answer = home.encrypted(authority.der(), &own, "/sign-in")?;
    assert!(answer.starts_with("HTTP/1.1 200"), "{answer}");
    assert!(!answer.contains("strict-transport-security"), "{answer}");
    assert!(home.plain("/")?.starts_with("HTTP/1.1 307"));

    // Somebody renews it.
    giver.give(&files, 100)?;
    home.wait_for("your home shows the certificate in")?;
    let begun = Instant::now();
    let answer = home.encrypted(giver.0.der(), DOMAIN, "/sign-in")?;
    assert!(answer.starts_with("HTTP/1.1 200"), "{answer}");
    assert!(
        answer.contains("strict-transport-security: max-age="),
        "{answer}"
    );
    // The page knows its name now, and no other one in the internet.
    let mut stream = trusting(giver.0.der(), DOMAIN, connect(home.at(home.page))?)?;
    let answer = ask(&mut stream, "home.example.net", "/sign-in")?;
    assert!(answer.starts_with("HTTP/1.1 421"), "{answer}");
    assert!(begun.elapsed() < WAIT);
    // The devices are shown the same one.
    let password = password_of_the_devices(folder.path())?;
    let device = connect(home.at(home.encrypted))?;
    assert!(signs_in(
        &mut trusting(giver.0.der(), DOMAIN, device)?,
        &password
    )?);
    let (said, is_well) = says(folder.path(), &["certificate", "--language", "en"])?;
    assert!(
        is_well && said.contains("trusts your home already"),
        "{said}"
    );
    // Those that were set up with the authority of the home go on.
    assert!(said.contains(&authority.fingerprint()), "{said}");
    let device = connect(home.at(home.encrypted))?;
    assert!(signs_in(
        &mut trusting(authority.der(), &own, device)?,
        &password
    )?);
    home.stop()
}

/// Somebody has written the port of the page after `encrypted_port`.
#[test]
fn a_port_for_devices_that_is_taken_does_not_keep_the_home_from_starting() -> TestResult {
    let folder = Scratch::new()?;
    let home = Home::start(folder.path(), "", "encrypted_port: <page>")?;
    assert!(home.said("your devices cannot connect encrypted"));
    assert!(home.plain("/sign-in")?.starts_with("HTTP/1.1 200"));
    let password = password_of_the_devices(folder.path())?;
    assert!(signs_in(&mut connect(home.at(home.plain))?, &password)?);
    home.stop()?;

    // Without the plain port there is still the usual one.
    let mqtt = "encrypted_port: <page>, unencrypted: false";
    let home = Home::start(folder.path(), "", mqtt)?;
    assert!(home.said("your devices connect at the usual port, 8883"));
    let authority = Authority::load(folder.path())?.ok_or("no authority")?;
    let device = connect(home.at(8883))?;
    let host = home.address.to_string();
    assert!(signs_in(
        &mut trusting(authority.der(), &host, device)?,
        &password
    )?);
    home.stop()
}

/// The key is gone, or the household has brought back a copy from before there was one.
#[test]
fn a_household_hears_when_its_phones_have_to_be_set_up_once_more() -> TestResult {
    const ONCE_MORE: &str = "has to be set up once more";
    let folder = Scratch::new()?;
    let home = Home::start(folder.path(), "", "")?;
    // There is no phone yet.
    assert!(!home.said(ONCE_MORE), "{:#?}", home.printed);
    home.stop()?;

    let kept = folder.path().join("certificates");
    fs::remove_file(kept.join("authority.key"))?;
    let home = Home::start(folder.path(), "", "")?;
    assert!(home.said("authority.key` is not there any more"));
    // What this run has made is gone tomorrow.
    let answer = home.plain("/certificate")?;
    assert!(answer.starts_with("HTTP/1.1 503"), "{answer}");
    assert!(answer.contains("journalctl -u cave-home"), "{answer}");
    home.stop()?;

    fs::remove_file(kept.join("authority.crt"))?;
    let home = Home::start(folder.path(), "", "")?;
    assert!(home.said(ONCE_MORE), "{:#?}", home.printed);
    assert!(home.plain("/certificate")?.starts_with("HTTP/1.1 200"));
    home.stop()?;
    let home = Home::start(folder.path(), "", "")?;
    assert!(!home.said(ONCE_MORE), "{:#?}", home.printed);
    home.stop()
}

/// The settings come from Home Assistant, and the file is on the computer it runs on.
#[test]
fn a_certificate_that_was_never_here_takes_the_page_from_nobody() -> TestResult {
    let (folder, giver) = (Scratch::new()?, Giver::new()?);
    let tls = folder.path().join("tls");
    let http = "ssl_certificate: tls/fullchain.pem, ssl_key: tls/privkey.pem";
    let home = Home::start(folder.path(), http, "")?;
    assert!(home.said("tls/fullchain.pem`, a file for the certificate"));
    assert!(home.plain("/sign-in")?.starts_with("HTTP/1.1 200"));
    home.stop()?;

    // Somebody brings it. When it is missing later, nothing goes back to a plain page.
    fs::create_dir(&tls)?;
    let files = Files {
        certificate: tls.join("fullchain.pem"),
        key: tls.join("privkey.pem"),
    };
    giver.give(&files, 100)?;
    for is_there in [true, false] {
        if !is_there {
            fs::remove_dir_all(&tls)?;
        }
        let home = Home::start(folder.path(), http, "")?;
        let answer = home.plain("/sign-in")?;
        assert!(answer.starts_with("HTTP/1.1 307"), "{is_there}: {answer}");
        home.stop()?;
    }
    Ok(())
}

/// A port that only root can open, as it stands in files for Home Assistant, or one
/// that another program has.
#[test]
fn a_port_that_cannot_be_opened_does_not_take_the_page_away() -> TestResult {
    let folder = Scratch::new()?;
    // Nobody else has this address, so the usual port is free there.
    let address = own_address().to_string();
    let taken = TcpListener::bind((&*address, 0))?;
    let port = taken.local_addr()?.port();
    let http = format!("http: {{server_port: {port}}}\n");
    fs::write(folder.path().join("configuration.yaml"), http)?;
    let [own, devices, ..] = free_ports(address.parse()?)?.map(|port| port.to_string());
    let mut process = Command::new(env!("CARGO_BIN_EXE_cave-home"))
        .args(["run", "--bind", &address, "--port", &own])
        .args(["--device-bind", &address, "--device-port", &devices])
        .args(["--portal-bind", &address])
        .arg("--data-dir")
        .arg(folder.path())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()?;
    let output = process.stdout.take().ok_or("no output")?;
    let mut lines = BufReader::new(output).lines().map_while(Result::ok);
    // It says it before it says where the page is.
    let said = lines
        .find(|line| line.contains("is corrected") || line.contains("the page of your home is at"));
    process.kill()?;
    process.wait()?;
    let said = said.ok_or("it says nothing about the port")?;
    assert!(said.contains(&port.to_string()), "{said}");
    assert!(said.contains("at its usual port, 8123"), "{said}");
    Ok(())
}
