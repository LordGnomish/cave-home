// SPDX-License-Identifier: Apache-2.0
//! The heat pump in the home of the program, by way of its maker: what stands in
//! `configuration.yaml`, a person who signs in, and what they read when that has
//! ended or the maker does not answer.
//!
//! The maker is a small server of its own on this computer. No real heat pump and
//! no real account has a part in it.

mod address;
mod scratch;

use address::own_address;
use scratch::Scratch;
use serde_json::{Value, json};
use std::fs::{self, Permissions};
use std::future::Future;
use std::net::{SocketAddr, TcpListener as Listener};
use std::os::unix::fs::PermissionsExt as _;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use tokio::io::{AsyncBufReadExt as _, AsyncReadExt as _, AsyncWriteExt as _, BufReader, Lines};
use tokio::net::{TcpListener, TcpStream};
use tokio::process::{Child, ChildStdin, ChildStdout, Command};
use tokio::task::JoinHandle;
use tokio::time::{sleep, timeout};

type TestError = Box<dyn std::error::Error + Send + Sync>;
type TestResult = Result<(), TestError>;

/// Upper bound for any single step. No test expects anything to happen quickly.
const WAIT: Duration = Duration::from_secs(60);

async fn within<F: Future>(what: &str, step: F) -> Result<F::Output, TestError> {
    timeout(WAIT, step)
        .await
        .map_err(|_| format!("{what}: not within {} seconds", WAIT.as_secs()).into())
}

/// What nobody reads anywhere: the client, and what the maker hands out.
const CLIENT: &str = "client-of-the-test";
const SECRETS: [&str; 4] = [CLIENT, "access-1", "refresh-1", "code-1"];
const TOKENS: &str = "heat-pump-sign-in.json";

/// What has happened at the maker.
#[derive(Default)]
struct Inner {
    /// Whether it takes a sign-in, and what goes with each question.
    is_signed_out: bool,
    /// Whether it answers questions about the heat pump.
    is_away: bool,
    questions: Vec<String>,
    commands: Vec<String>,
    /// How often somebody wanted to sign in, or to stay so.
    grants: usize,
}

struct Maker {
    inner: Arc<Mutex<Inner>>,
    address: SocketAddr,
    running: JoinHandle<()>,
}

impl Drop for Maker {
    fn drop(&mut self) {
        self.running.abort();
    }
}

fn locked(inner: &Mutex<Inner>) -> MutexGuard<'_, Inner> {
    inner.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Maker {
    async fn open() -> Result<Self, TestError> {
        let listener = TcpListener::bind("127.0.0.1:0").await?;
        let address = listener.local_addr()?;
        let inner = Arc::<Mutex<Inner>>::default();
        let shared = inner.clone();
        let running = tokio::spawn(async move {
            while let Ok((stream, _)) = listener.accept().await {
                let inner = shared.clone();
                tokio::spawn(async move { serve(stream, &inner).await });
            }
        });
        Ok(Self {
            inner,
            address,
            running,
        })
    }

    fn with<T>(&self, look: impl FnOnce(&mut Inner) -> T) -> T {
        look(&mut locked(&self.inner))
    }

    /// Wait until somebody has asked for the heat pump itself.
    async fn is_asked(&self) -> TestResult {
        within("a question about the heat pump", async {
            while !self.with(|inner| inner.questions.iter().any(|one| one.contains("/features/"))) {
                sleep(Duration::from_millis(5)).await;
            }
        })
        .await
    }

    /// Somebody opens `address` in a browser and signs in. Where it goes then.
    fn signs_in(&self, address: &str) -> Result<String, TestError> {
        let (page, query) = address.split_once('?').ok_or("no question")?;
        assert_eq!(page, format!("http://{}/authorize", self.address));
        let of = |name: &str| {
            let mut fields = query.split('&').filter_map(|field| field.split_once('='));
            let found = fields.find(|(known, _)| *known == name);
            found.map(|(_, value)| value.to_owned())
        };
        assert_eq!(of("client_id").as_deref(), Some(CLIENT));
        assert_eq!(of("code_challenge_method").as_deref(), Some("S256"));
        let state = of("state").ok_or("no state")?;
        let back = of("redirect_uri").ok_or("no way back")?;
        let back = back.replace("%3A", ":").replace("%2F", "/");
        Ok(format!("{back}?code=code-1&state={state}"))
    }
}

/// One request after the other, until the other side has enough.
async fn serve(mut stream: TcpStream, inner: &Mutex<Inner>) -> Option<()> {
    let mut read = Vec::new();
    loop {
        let end = loop {
            if let Some(end) = read.windows(4).position(|end| end == b"\r\n\r\n") {
                break end + 4;
            }
            if stream.read_buf(&mut read).await.ok()? == 0 {
                return None;
            }
        };
        let head = String::from_utf8(read.drain(..end).collect()).ok()?;
        let head = head.to_ascii_lowercase();
        let length = head
            .lines()
            .find_map(|line| line.strip_prefix("content-length: "));
        let length: usize = length.map_or(Some(0), |length| length.parse().ok())?;
        while read.len() < length {
            if stream.read_buf(&mut read).await.ok()? == 0 {
                return None;
            }
        }
        let body = String::from_utf8(read.drain(..length).collect()).ok()?;
        let mut words = head.split(' ');
        let (method, path) = (words.next()?, words.next()?);
        let is_signed = head.contains("authorization: bearer access-1");
        let (status, answer) = answer(&mut locked(inner), method, path, is_signed, &body);
        let text = answer.to_string();
        let answer = format!(
            "HTTP/1.1 {status} X\r\nContent-Length: {}\r\n\r\n{text}",
            text.len()
        );
        stream.write_all(answer.as_bytes()).await.ok()?;
    }
}

fn answer(
    inner: &mut Inner,
    method: &str,
    path: &str,
    is_signed: bool,
    body: &str,
) -> (u16, Value) {
    if path == "/token" {
        inner.grants += 1;
        let is_right = body.contains("code=code-1") || body.contains("refresh_token=refresh-1");
        if inner.is_signed_out || !is_right {
            return (400, json!({ "error": "invalid_grant" }));
        }
        let tokens = json!({
            "access_token": "access-1", "refresh_token": "refresh-1", "expires_in": 3600,
        });
        return (200, tokens);
    }
    if method == "post" {
        inner.commands.push(path.to_owned());
        return (200, json!({ "data": { "success": true } }));
    }
    inner.questions.push(path.to_owned());
    if inner.is_away {
        return (503, json!({}));
    }
    if !is_signed || inner.is_signed_out {
        return (401, json!({ "error": "EXPIRED TOKEN" }));
    }
    if path.contains("/equipment/") {
        let device = json!({
            "id": "0", "modelId": "E3_Vitocal", "status": "Online", "deviceType": "heating",
        });
        let gateway = json!({ "serial": "7000000000000001", "devices": [device] });
        return (
            200,
            json!({ "data": [{ "id": 4711, "gateways": [gateway] }] }),
        );
    }
    let limits = json!({ "min": 10, "max": 60, "stepping": 1 });
    let set = json!({ "setTargetTemperature": { "params": {
        "temperature": { "constraints": limits },
    } } });
    let feature = |name: &str, value: f64, commands: &Value| {
        json!({
            "feature": name, "properties": { "value": { "value": value, "unit": "celsius" } },
            "commands": commands,
        })
    };
    let features = [
        feature("heating.dhw.temperature.main", 47.0, &set),
        feature("heating.sensors.temperature.outside", -3.5, &json!({})),
    ];
    (200, json!({ "data": features }))
}

/// A folder with the settings for `maker`, and with `more` of them.
fn home_with(maker: &Maker, more: &str) -> Result<Scratch, TestError> {
    let folder = Scratch::new()?;
    fs::set_permissions(folder.path(), Permissions::from_mode(0o700))?;
    let address = maker.address;
    let text = format!(
        "vicare:
  client_id: !secret client
  data_goes_to_the_maker: true
{more}
  servers:
    authorize: http://{address}/authorize
    token: http://{address}/token
    api: http://{address}/iot/v2
"
    );
    fs::write(folder.path().join("configuration.yaml"), text)?;
    let path = folder.path().join("secrets.yaml");
    fs::write(&path, format!("client: {CLIENT}\n"))?;
    fs::set_permissions(path, Permissions::from_mode(0o600))?;
    Ok(folder)
}

/// Somebody has signed in, some time ago if it `is_old`.
fn signed_in(folder: &Scratch, is_old: bool) -> Result<PathBuf, TestError> {
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH)?;
    let until = if is_old { 0 } else { now.as_secs() + 3000 };
    let tokens = json!({
        "client_id": CLIENT, "access": "access-1", "refresh": "refresh-1", "until": until,
    });
    let path = folder.path().join(TOKENS);
    fs::write(&path, tokens.to_string())?;
    fs::set_permissions(&path, Permissions::from_mode(0o600))?;
    Ok(path)
}

/// A `cave-home` and what it says. It is ended when this is dropped.
struct Program {
    process: Child,
    input: ChildStdin,
    lines: Lines<BufReader<ChildStdout>>,
    printed: Vec<String>,
}

impl Program {
    fn start(arguments: &[&str], folder: &Path, more: &[String]) -> Result<Self, TestError> {
        let mut command = Command::new("sh");
        // What it says on its error output is for the same person.
        command
            .args(["-c", "exec \"$0\" \"$@\" 2>&1"])
            .arg(env!("CARGO_BIN_EXE_cave-home"))
            .args(arguments)
            .arg("--data-dir")
            .arg(folder)
            .args(more);
        command.stdin(Stdio::piped()).stdout(Stdio::piped());
        let mut process = command.kill_on_drop(true).spawn()?;
        let input = process.stdin.take().ok_or("no input")?;
        let output = process.stdout.take().ok_or("no output")?;
        Ok(Self {
            process,
            input,
            lines: BufReader::new(output).lines(),
            printed: Vec::new(),
        })
    }

    /// `cave-home run`, for this computer alone.
    async fn run(folder: &Path) -> Result<Self, TestError> {
        let address = own_address();
        // All of them are open at the same time, so they differ.
        let open = [(); 3].map(|()| Listener::bind((address, 0)));
        let mut more = Vec::new();
        for (part, listener) in ["", "device-", "portal-"].into_iter().zip(&open) {
            let listener = listener.as_ref().map_err(ToString::to_string)?;
            let port = listener.local_addr()?.port();
            more.extend([format!("--{part}bind"), address.to_string()]);
            more.extend([format!("--{part}port"), port.to_string()]);
        }
        drop(open);
        let mut program = Self::start(&["run"], folder, &more)?;
        program.says("the page of your home is at").await?;
        Ok(program)
    }

    /// Wait until it has printed a line with `text` in it, and return that.
    async fn says(&mut self, text: &str) -> Result<String, TestError> {
        loop {
            let found = self.printed.iter().find(|line| line.contains(text));
            if let Some(line) = found {
                return Ok(line.clone());
            }
            let line = within(text, self.lines.next_line()).await??;
            let line = line.ok_or_else(|| format!("no `{text}`: {:#?}", self.printed))?;
            self.printed.push(line);
        }
    }

    async fn types(&mut self, line: &str) -> TestResult {
        self.input.write_all(format!("{line}\n").as_bytes()).await?;
        Ok(self.input.flush().await?)
    }

    /// Have the home stop as the system does. Nobody has read a secret until then.
    async fn stop(mut self) -> Result<Vec<String>, TestError> {
        let id = self.process.id().ok_or("it has ended")?;
        let sent = Command::new("kill").arg(id.to_string()).status().await?;
        assert!(sent.success());
        self.says("home stopped cleanly").await?;
        assert!(within("its end", self.process.wait()).await??.success());
        for line in &self.printed {
            for word in SECRETS.iter().chain(&["did not end in time"]) {
                assert!(!line.contains(word), "{line}");
            }
        }
        Ok(self.printed)
    }
}

/// What `cave-home <command>` says about the home in `folder`, and whether it has
/// done what it is for.
async fn said(command: &[&str], folder: &Path) -> Result<(String, bool), TestError> {
    let mut program = Command::new(env!("CARGO_BIN_EXE_cave-home"));
    let program = program.args(command).arg("--data-dir").arg(folder);
    let output = program.stdin(Stdio::null()).output().await?;
    let said = String::from_utf8([output.stdout, output.stderr].concat())?;
    for word in SECRETS {
        assert!(!said.contains(word), "{said}");
    }
    Ok((said, output.status.success()))
}

/// Nobody is asked anything before somebody has signed in, and nothing is written
/// to the heat pump when the home starts.
#[tokio::test]
async fn somebody_signs_in_once_and_the_heat_pump_is_in_the_home() -> TestResult {
    let maker = Maker::open().await?;
    let folder = home_with(&maker, "")?;
    let (checked, is_right) = said(&["check-config"], folder.path()).await?;
    assert!(is_right, "{checked}");
    let mut home = Program::run(folder.path()).await?;
    home.says("sign in with `cave-home vicare sign-in`").await?;
    home.stop().await?;
    assert_eq!(maker.with(|inner| inner.questions.len() + inner.grants), 0);

    let mut sign_in = Program::start(&["vicare", "sign-in"], folder.path(), &[])?;
    let address = sign_in.says("/authorize?").await?;
    sign_in.says("paste it here").await?;
    sign_in.types("http://localhost:4200/").await?;
    sign_in.says("copy all of it").await?;
    let back = maker.signs_in(&address)?;
    assert!(back.starts_with("http://localhost:4200/?"), "{back}");
    sign_in.types(&back).await?;
    sign_in.says("You are signed in.").await?;
    sign_in.says("sudo systemctl restart cave-home").await?;
    assert!(within("its end", sign_in.process.wait()).await??.success());
    let path = folder.path().join(TOKENS);
    assert_eq!(fs::metadata(path)?.permissions().mode() & 0o777, 0o600);

    let home = Program::run(folder.path()).await?;
    maker.is_asked().await?;
    let target = "number.e3_vitocal_hot_water_target_temperature";
    within("the heat pump", async {
        while !said(&["devices"], folder.path()).await?.0.contains(target) {
            sleep(Duration::from_millis(50)).await;
        }
        Ok::<_, TestError>(())
    })
    .await??;
    home.stop().await?;
    // Which there are, and how the only one is.
    assert_eq!(maker.with(|inner| inner.questions.len()), 2);
    assert_eq!(maker.with(|inner| inner.commands.clone()), [""; 0]);

    let (said, is_done) = said(&["vicare", "sign-out"], folder.path()).await?;
    assert!(is_done && said.contains("nothing any more"), "{said}");
    assert!(!folder.path().join(TOKENS).exists());
    Ok(())
}

/// The browser comes back to this computer, and nobody has to copy anything.
#[tokio::test]
async fn the_browser_can_come_back_by_itself() -> TestResult {
    let maker = Maker::open().await?;
    let address = own_address();
    let port = Listener::bind((address, 0))?.local_addr()?.port();
    let more = format!("  redirect_uri: http://{address}:{port}/\n  token_file: maker.json");
    let folder = home_with(&maker, &more)?;
    let mut sign_in = Program::start(&["vicare", "sign-in"], folder.path(), &[])?;
    let page = sign_in.says("/authorize?").await?;
    sign_in.says("paste it here").await?;
    let back = maker.signs_in(&page)?;
    let path = back.strip_prefix(&format!("http://{address}:{port}"));
    let path = path.ok_or("it goes somewhere else")?;
    let mut browser = TcpStream::connect((address, port)).await?;
    let asks = format!("GET {path} HTTP/1.1\r\nHost: a\r\n\r\n");
    browser.write_all(asks.as_bytes()).await?;
    let mut answer = String::new();
    within("the page", browser.read_to_string(&mut answer)).await??;
    assert!(answer.contains("You are signed in."), "{answer}");
    assert!(within("its end", sign_in.process.wait()).await??.success());
    assert!(folder.path().join("maker.json").exists());
    Ok(())
}

/// The maker ends a sign-in after a while, or somebody does on its page.
#[tokio::test]
async fn a_sign_in_that_has_ended_is_a_line_with_what_to_do() -> TestResult {
    let maker = Maker::open().await?;
    maker.with(|inner| inner.is_signed_out = true);
    let folder = home_with(&maker, "")?;
    signed_in(&folder, true)?;
    let mut home = Program::run(folder.path()).await?;
    home.says("sign in with `cave-home vicare sign-in`").await?;
    let printed = home.stop().await?;
    let lines = printed.iter().filter(|line| line.contains("vicare"));
    assert_eq!(lines.count(), 1, "{printed:#?}");
    let (checked, is_right) = said(&["check-config"], folder.path()).await?;
    let line = "sign in again with `sudo cave-home vicare sign-in`";
    assert!(checked.contains(line), "{checked}");
    // The settings themselves are all right.
    assert!(is_right, "{checked}");
    assert!(checked.contains("is all right"), "{checked}");
    Ok(())
}

/// The first pause is half a minute, and it grows from there.
#[tokio::test]
async fn a_maker_that_does_not_answer_is_left_alone_for_a_while() -> TestResult {
    let maker = Maker::open().await?;
    maker.with(|inner| inner.is_away = true);
    let folder = home_with(&maker, "")?;
    signed_in(&folder, false)?;
    let mut home = Program::run(folder.path()).await?;
    home.says("the maker of the heat pump does not answer")
        .await?;
    sleep(Duration::from_secs(3)).await;
    assert_eq!(maker.with(|inner| inner.questions.len()), 1);
    home.stop().await?;
    Ok(())
}

#[tokio::test]
async fn whoever_has_not_written_anything_yet_is_told_what() -> TestResult {
    let folder = Scratch::new()?;
    let (told, is_done) = said(&["vicare", "sign-in"], folder.path()).await?;
    assert!(!is_done);
    assert!(told.contains("write `vicare:`"), "{told}");
    let path = folder.path().join("configuration.yaml");
    let agreed = "  data_goes_to_the_maker: true\n  scan_interval: 1\n";
    for (more, expected) in [("", "nobody has agreed yet"), (agreed, "check-config")] {
        fs::write(&path, format!("vicare:\n  client_id: an-id\n{more}"))?;
        let (told, is_done) = said(&["vicare", "sign-in"], folder.path()).await?;
        assert!(!is_done);
        assert!(told.contains(expected), "{told}");
    }
    Ok(())
}

/// Somebody has agreed, and does not any more.
#[tokio::test]
async fn a_no_ends_the_questions_at_the_next_start() -> TestResult {
    let maker = Maker::open().await?;
    let folder = home_with(&maker, "")?;
    signed_in(&folder, false)?;
    let home = Program::run(folder.path()).await?;
    maker.is_asked().await?;
    home.stop().await?;
    let path = folder.path().join("configuration.yaml");
    let text = fs::read_to_string(&path)?;
    let line = "  data_goes_to_the_maker: true\n";
    for no in ["  data_goes_to_the_maker: false\n", ""] {
        fs::write(&path, text.replace(line, no))?;
        maker.with(|inner| inner.questions.clear());
        let mut home = Program::run(folder.path()).await?;
        home.says("nobody has agreed yet").await?;
        sleep(Duration::from_secs(1)).await;
        let printed = home.stop().await?;
        let asks = |line: &String| line.contains("asks the maker");
        assert!(!printed.iter().any(asks), "{printed:#?}");
        assert_eq!(maker.with(|inner| inner.questions.len()), 0);
        let (told, is_done) = said(&["vicare", "sign-in"], folder.path()).await?;
        assert!(!is_done && told.contains("nobody has agreed"), "{told}");
    }
    Ok(())
}

/// Somebody has taken it out of the settings first, or there is a mistake.
#[tokio::test]
async fn signing_out_works_whatever_the_settings_say() -> TestResult {
    let maker = Maker::open().await?;
    let folder = home_with(&maker, "")?;
    let path = folder.path().join("configuration.yaml");
    let other = "vicare:\n  client_id: a\n  token_file: maker.json\n  scan_interval: 1\n";
    for (settings, name) in [("", TOKENS), ("vicare:\n", TOKENS), (other, "maker.json")] {
        let tokens = signed_in(&folder, false)?;
        fs::rename(&tokens, folder.path().join(name))?;
        fs::write(&path, settings)?;
        let (told, is_done) = said(&["vicare", "sign-out"], folder.path()).await?;
        assert!(is_done && told.contains("nothing any more"), "{told}");
        assert!(!folder.path().join(name).exists(), "{name}");
    }
    // What is no sign-in stays, whatever its name.
    fs::write(folder.path().join("maker.json"), "a letter")?;
    let (told, is_done) = said(&["vicare", "sign-out"], folder.path()).await?;
    assert!(!is_done, "{told}");
    assert!(folder.path().join("maker.json").exists());
    Ok(())
}

/// The home keeps what was all right, for a day on which nobody can read the file.
/// What it keeps is the no.
#[tokio::test]
async fn a_no_stays_a_no_when_the_file_is_broken() -> TestResult {
    let maker = Maker::open().await?;
    let folder = home_with(&maker, "")?;
    signed_in(&folder, false)?;
    let home = Program::run(folder.path()).await?;
    maker.is_asked().await?;
    home.stop().await?;
    let path = folder.path().join("configuration.yaml");
    let text = fs::read_to_string(&path)?;
    let no = text.replace("maker: true", "maker: false");
    maker.with(|inner| inner.questions.clear());
    for settings in [no.clone(), format!("{no}knx: [")] {
        fs::write(&path, settings)?;
        let mut home = Program::run(folder.path()).await?;
        home.says("nobody has agreed yet").await?;
        sleep(Duration::from_secs(1)).await;
        home.stop().await?;
        assert_eq!(maker.with(|inner| inner.questions.len()), 0);
    }
    Ok(())
}

/// Nobody sets the hot water back then.
#[tokio::test]
async fn a_no_during_extra_heat_says_what_stays() -> TestResult {
    let maker = Maker::open().await?;
    let folder = home_with(&maker, "")?;
    let path = folder.path().join("configuration.yaml");
    let text = fs::read_to_string(&path)?;
    fs::write(&path, text.replace("maker: true", "maker: false"))?;
    let (checked, _) = said(&["check-config"], folder.path()).await?;
    assert!(!checked.contains("Extra heat"), "{checked}");
    fs::write(folder.path().join("heat-pump-extra-heat.json"), "{}")?;
    let mut home = Program::run(folder.path()).await?;
    home.says("Extra heat was on").await?;
    home.stop().await?;
    Ok(())
}

/// That is of use for some days. Somebody has set the water by then.
#[tokio::test]
async fn a_no_long_after_extra_heat_says_nothing_of_it() -> TestResult {
    let maker = Maker::open().await?;
    let folder = home_with(&maker, "")?;
    let path = folder.path().join("configuration.yaml");
    let text = fs::read_to_string(&path)?;
    fs::write(&path, text.replace("maker: true", "maker: false"))?;
    let now = SystemTime::now().duration_since(UNIX_EPOCH)?.as_secs();
    let day = 24 * 60 * 60;
    let note = folder.path().join("heat-pump-extra-heat.json");
    for (until, is_told) in [(now + 600, true), (now - day, true), (now - 8 * day, false)] {
        let raised = r#"{"point":{"what":"hot_water_target","part":0},"before":47.0,"to":52.0}"#;
        let record = format!(r#"{{"1":{{"until":{until},"lasts":7200,"raised":[{raised}]}}}}"#);
        fs::write(&note, record)?;
        let (checked, _) = said(&["check-config"], folder.path()).await?;
        assert!(checked.contains("nobody has agreed yet"), "{checked}");
        assert_eq!(checked.contains("Extra heat was on"), is_told, "{checked}");
        // The way back is still known when somebody agrees again.
        assert!(note.exists());
    }
    Ok(())
}

/// The home does not say that it asks the maker while it does not.
#[tokio::test]
async fn a_note_of_the_way_back_that_is_damaged_is_told_once() -> TestResult {
    let maker = Maker::open().await?;
    let folder = home_with(&maker, "")?;
    signed_in(&folder, false)?;
    let note = folder.path().join("heat-pump-extra-heat.json");
    fs::write(&note, "a letter")?;
    let mut home = Program::run(folder.path()).await?;
    home.says("how warm it was before the extra heat").await?;
    // It is tried again after one second, and after two more.
    sleep(Duration::from_secs(4)).await;
    fs::remove_file(note)?;
    home.says("your heat pump works now").await?;
    maker.is_asked().await?;
    let printed = home.stop().await?;
    let count = |text: &str| printed.iter().filter(|line| line.contains(text)).count();
    assert_eq!(count("how warm it was before the extra heat"), 1);
    assert_eq!(count("asks the maker"), 1, "{printed:#?}");
    Ok(())
}
