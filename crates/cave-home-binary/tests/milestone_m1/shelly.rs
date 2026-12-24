// SPDX-License-Identifier: Apache-2.0
//! `shelly:` in the program: a plug stands in `configuration.yaml` with its address
//! and its password, a sensor with a battery calls by itself, and a rule goes from
//! one to the other. What else such devices say and take is tested in
//! cave-home-shelly.
//!
//! Both are imitated. They speak as the maker documents it
//! (<https://shelly-api-docs.shelly.cloud/gen2/>), and nobody has connected a real
//! one yet.

use crate::address::own_address;
use crate::browser::Phone;
use crate::program::{Program, says};
use crate::scratch::Scratch;
use crate::support::{TestError, TestResult, within};
use futures_util::{SinkExt, StreamExt};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::fmt::Write;
use std::fs;
use std::net::SocketAddr;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender, unbounded_channel};
use tokio::task::{JoinHandle, JoinSet};
use tokio::time::sleep;
use tokio_tungstenite::WebSocketStream;
use tokio_tungstenite::tungstenite::Message;

/// The port at which sensors with a battery find a home.
const DOOR: u16 = 8126;

/// What the plug calls itself in the network.
const PLUG: &str = "shellyplusplugs-00005e005331";
const PASSWORD: &str = "nine-green-apples";
const NONCE: u32 = 1_766_570_400;

const SENSOR: &str = "shellyhtg3-00005e005332";

/// What happens at the plug.
#[derive(Debug, PartialEq, Eq)]
enum Event {
    /// Somebody with its password asks how it is, for the first time.
    Heard,
    /// Somebody has tried another one.
    Refused,
    Switched(bool),
    /// Whoever had connected has gone.
    Alone,
}

/// A plug with a fan behind it.
struct Plug {
    address: SocketAddr,
    events: UnboundedReceiver<Event>,
    running: JoinHandle<()>,
}

impl Drop for Plug {
    fn drop(&mut self) {
        self.running.abort();
    }
}

impl Plug {
    async fn plug_in() -> Result<Self, TestError> {
        let listener = TcpListener::bind((own_address(), 0)).await?;
        let address = listener.local_addr()?;
        let (tell, events) = unbounded_channel();
        let running = tokio::spawn(async move {
            let is_on = Arc::<AtomicBool>::default();
            let mut guests = JoinSet::new();
            while let Ok((stream, _)) = listener.accept().await {
                guests.spawn(receive(stream, is_on.clone(), tell.clone()));
            }
        });
        Ok(Self {
            address,
            events,
            running,
        })
    }

    async fn event(&mut self) -> Result<Event, TestError> {
        let event = within("something at the plug", self.events.recv()).await?;
        event.ok_or_else(|| "the plug has ended".into())
    }
}

/// What everybody may ask at one of them.
fn info(id: &str, model: &str, is_locked: bool) -> Value {
    let mac = id.rsplit('-').next().unwrap_or_default().to_uppercase();
    json!({
        "id": id, "mac": mac, "model": model, "gen": 3, "app": "Test", "ver": "1.7.1",
        "auth_en": is_locked, "auth_domain": is_locked.then_some(id),
    })
}

/// Take one guest of the plug: a question for a page, or a line that stays open.
async fn receive(mut stream: TcpStream, is_on: Arc<AtomicBool>, tell: UnboundedSender<Event>) {
    let mut head = [0; 8];
    while stream.peek(&mut head).await.is_ok_and(|count| count < 8) {
        sleep(Duration::from_millis(5)).await;
    }
    if &head == b"GET /rpc" {
        if let Ok(line) = tokio_tungstenite::accept_async(stream).await {
            let _ = talk(line, &is_on, &tell).await;
            let _ = tell.send(Event::Alone);
        }
        return;
    }
    let _ = stream.read(&mut [0; 1024]).await;
    let body = info(PLUG, "S3PL-00112EU", true).to_string();
    let length = body.len();
    let answer = format!("HTTP/1.1 200 OK\r\nContent-Length: {length}\r\n\r\n{body}");
    let _ = stream.write_all(answer.as_bytes()).await;
}

/// Answer what somebody asks the plug, and do what they want.
async fn talk(
    mut line: WebSocketStream<TcpStream>,
    is_on: &AtomicBool,
    tell: &UnboundedSender<Event>,
) -> TestResult {
    let mut is_known = false;
    while let Some(said) = line.next().await {
        let Message::Text(text) = said? else {
            continue;
        };
        let asked: Value = serde_json::from_str(&text)?;
        let method = asked["method"].as_str().unwrap_or_default();
        let answer = |name: &str, what: Value| {
            let mut answer = json!({"id": asked["id"], "src": PLUG, "dst": asked["src"]});
            answer[name] = what;
            Message::Text(answer.to_string().into())
        };
        if method != "Shelly.GetDeviceInfo" && !is_right(&asked["auth"]) {
            if asked["auth"].is_object() {
                tell.send(Event::Refused)?;
            }
            let wanted = json!({
                "auth_type": "digest", "nonce": NONCE, "nc": 1, "realm": PLUG,
                "algorithm": "SHA-256",
            });
            let error = json!({"code": 401, "message": wanted.to_string()});
            line.send(answer("error", error)).await?;
            continue;
        }
        let state = |is_on: bool| json!({"id": 0, "output": is_on, "apower": 0.0});
        let result = match method {
            "Shelly.GetDeviceInfo" => info(PLUG, "S3PL-00112EU", true),
            "Shelly.GetConfig" => json!({
                "sys": {"device": {"name": "Fan"}, "cfg_rev": 4},
                "switch:0": {"id": 0, "name": null},
            }),
            "Shelly.GetStatus" => {
                // It is asked now and then.
                if !std::mem::replace(&mut is_known, true) {
                    tell.send(Event::Heard)?;
                }
                json!({
                    "sys": {"cfg_rev": 4, "available_updates": {}},
                    "switch:0": state(is_on.load(Ordering::Relaxed)),
                })
            }
            "Switch.Set" => {
                let wanted = asked["params"]["on"].as_bool().ok_or("no command")?;
                tell.send(Event::Switched(wanted))?;
                let was_on = is_on.swap(wanted, Ordering::Relaxed);
                line.send(answer("result", json!({"was_on": was_on})))
                    .await?;
                // It says to everybody how it is now.
                let news = json!({
                    "src": PLUG, "dst": asked["src"], "method": "NotifyStatus",
                    "params": {"ts": 1_766_570_500.5, "switch:0": state(wanted)},
                });
                line.send(Message::Text(news.to_string().into())).await?;
                continue;
            }
            _ => {
                let error = json!({"code": 404, "message": format!("No handler for {method}")});
                line.send(answer("error", error)).await?;
                continue;
            }
        };
        line.send(answer("result", result)).await?;
    }
    Ok(())
}

/// Whether this is the answer of somebody who knows the password.
fn is_right(auth: &Value) -> bool {
    let text = |name: &str| auth[name].as_str().unwrap_or_default();
    let secret = hash(&format!("admin:{PLUG}:{PASSWORD}"));
    let what = hash("dummy_method:dummy_uri");
    let (count, own) = (text("nc"), &auth["cnonce"]);
    text("response") == hash(&format!("{secret}:{NONCE}:{count}:{own}:auth:{what}"))
}

fn hash(text: &str) -> String {
    let mut written = String::new();
    for byte in Sha256::digest(text.as_bytes()) {
        let _ = write!(written, "{byte:02x}");
    }
    written
}

/// The sensor in the cellar wakes up, calls the home at `door`, says how damp it is
/// and answers what it is asked, until `done`.
async fn the_cellar_is<T>(
    door: &str,
    damp: f64,
    done: impl Future<Output = Result<T, TestError>>,
) -> TestResult {
    let host = door.trim_start_matches("ws://").trim_end_matches('/');
    let stream = TcpStream::connect(host).await?;
    let (mut line, _) = tokio_tungstenite::client_async(door, stream).await?;
    let status = json!({
        "ts": 1_766_570_600.5,
        "sys": {"cfg_rev": 9, "wakeup_period": 7200, "available_updates": {}},
        "humidity:0": {"id": 0, "rh": damp},
        "devicepower:0": {"id": 0, "battery": {"V": 5.4, "percent": 76}},
    });
    let first = json!({
        "src": SENSOR, "dst": "ws", "method": "NotifyFullStatus", "params": status,
    });
    line.send(Message::Text(first.to_string().into())).await?;
    let answers = async {
        while let Some(said) = line.next().await {
            let Message::Text(text) = said? else {
                continue;
            };
            let asked: Value = serde_json::from_str(&text)?;
            let result = match asked["method"].as_str().unwrap_or_default() {
                "Shelly.GetDeviceInfo" => info(SENSOR, "S3SN-0U12A", false),
                "Shelly.GetConfig" => json!({
                    "sys": {"device": {"name": "Cellar"}, "cfg_rev": 9},
                    "humidity:0": {"id": 0, "name": null},
                }),
                other => return Err(format!("it sleeps, and is asked for {other}").into()),
            };
            let answer = json!({
                "id": asked["id"], "src": SENSOR, "dst": asked["src"], "result": result,
            });
            line.send(Message::Text(answer.to_string().into())).await?;
        }
        Err::<T, TestError>("the home has hung up".into())
    };
    tokio::select! {
        done = done => done,
        answers = answers => answers,
    }?;
    Ok(())
}

/// Write `text` into the file `name` of the home, for its owner only.
fn write(folder: &Path, name: &str, text: &str) -> TestResult {
    let path = folder.join(name);
    fs::write(&path, text)?;
    fs::set_permissions(&path, fs::Permissions::from_mode(0o600))?;
    Ok(())
}

/// A home with `settings` and with the password of the plug as a secret.
fn home_with(settings: &str, password: &str) -> Result<Scratch, TestError> {
    let scratch = Scratch::new()?;
    let folder = scratch.path();
    fs::set_permissions(folder, fs::Permissions::from_mode(0o700))?;
    write(folder, "configuration.yaml", settings)?;
    write(folder, "secrets.yaml", &format!("fan: {password}\n"))?;
    Ok(scratch)
}

/// The address and the password of the plug are all there is to write, and nothing
/// for the sensor. When it is damp in the cellar, the fan goes on.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_plug_and_a_sensor_that_sleeps_are_in_the_home_and_in_a_rule() -> TestResult {
    let mut plug = Plug::plug_in().await?;
    let settings = format!(
        "\
recorder:
shelly:
  - host: {}
    password: !secret fan
automation:
  - alias: Dry the cellar
    triggers: [{{trigger: numeric_state, entity_id: sensor.cellar_humidity, above: 70}}]
    actions: [{{action: switch.turn_on, target: {{entity_id: switch.fan}}}}]
",
        plug.address
    );
    let scratch = home_with(&settings, PASSWORD)?;
    let place = scratch.path().to_string_lossy();
    let checked = says(&["check-config", "--data-dir", &place])?;
    assert!(checked.contains("is all right"), "{checked}");

    let home = Program::run(scratch.path(), &[]).await?;
    home.said("cave-home: your home connects to your Shelly device")?;
    assert_eq!(plug.event().await?, Event::Heard);
    // What a person enters in the app of the sensor.
    let door = home.said("sensors with a battery find your home at ws://")?;
    let door = door.split_whitespace().last().ok_or("no address")?;
    assert!(door.ends_with(&format!(":{DOOR}/")), "{door}");
    let mut phone = Phone::new(home.page()?);
    phone.sign_in(&home.for_people()?).await?;
    let mut page = phone.leave_open().await?;
    phone.sees(&mut page, "Fan", "Off").await?;

    let is_dry = phone.sees(&mut page, "Cellar Humidity", "48.5 %");
    the_cellar_is(door, 48.5, is_dry).await?;
    let is_damp = phone.sees(&mut page, "Cellar Humidity", "81.5 %");
    the_cellar_is(door, 81.5, is_damp).await?;
    assert_eq!(plug.event().await?, Event::Switched(true));
    phone.sees(&mut page, "Fan", "On").await?;
    // Somebody presses the button on the page.
    phone.press("Fan").await?;
    assert_eq!(plug.event().await?, Event::Switched(false));

    let printed = home.stop().await?.join("\n");
    // It has let go of the plug, and nothing has come after that.
    assert_eq!(plug.event().await?, Event::Alone);
    assert!(plug.events.try_recv().is_err());
    for word in [PASSWORD, "error", "cave_home_shelly"] {
        assert!(!printed.contains(word), "{word}: {printed}");
    }
    let names = says(&["devices", "--data-dir", &place])?;
    for id in ["switch.fan", "sensor.cellar_humidity"] {
        assert!(names.contains(id), "{id}: {names}");
    }

    // It may be tomorrow until the sensor calls again.
    let home = Program::run(scratch.path(), &[]).await?;
    let mut phone = Phone::new(home.page()?);
    phone.sign_in(&home.for_people()?).await?;
    let mut page = phone.leave_open().await?;
    phone.sees(&mut page, "Cellar Humidity", "81.5 %").await?;
    home.stop().await?;
    the_password_is_nowhere_else(scratch.path())
}

/// Neither the history nor anything else that the home has written has it.
fn the_password_is_nowhere_else(folder: &Path) -> TestResult {
    let mut folders = vec![folder.to_owned()];
    while let Some(folder) = folders.pop() {
        for file in fs::read_dir(folder)? {
            let path = file?.path();
            if path.is_dir() {
                folders.push(path);
                continue;
            }
            let bytes = fs::read(&path)?;
            let mut parts = bytes.windows(PASSWORD.len());
            let has_it = parts.any(|part| part == PASSWORD.as_bytes());
            let is_secret = path.ends_with("secrets.yaml");
            assert_eq!(has_it, is_secret, "{}", path.display());
        }
    }
    Ok(())
}

/// A device that hears a wrong one again and again lets nobody in for a while. One
/// without power is a line as well, and neither holds up the home.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_wrong_password_is_one_line_and_is_tried_once() -> TestResult {
    let mut plug = Plug::plug_in().await?;
    let nobody = TcpListener::bind((own_address(), 0)).await?.local_addr()?;
    let settings = format!(
        "shelly:\n  - {{host: \"{}\", password: !secret fan}}\n  - {nobody}\n",
        plug.address
    );
    let wrong = "eight-red-pears";
    let scratch = home_with(&settings, wrong)?;
    let mut home = Program::run(scratch.path(), &[]).await?;
    home.said("cave-home: your home connects to your 2 Shelly devices")?;
    let is_wrong = format!(
        "the Shelly device at {} is not in your home: Its password is another one. Tell your home \
         the right one.",
        plug.address
    );
    let is_silent = format!(
        "the Shelly device at {nobody} is not in your home: It does not answer. Check that it has \
         power, and that this is still its address."
    );
    for line in [&is_wrong, &is_silent] {
        if home.said(line).is_err() {
            home.wait_for(line).await?;
        }
    }
    assert_eq!(plug.event().await?, Event::Refused);
    assert_eq!(plug.event().await?, Event::Alone);
    // One that does not answer is asked again after a second, and after two more.
    sleep(Duration::from_secs(4)).await;
    assert!(plug.events.try_recv().is_err());
    let printed = home.stop().await?;
    for line in [is_wrong, is_silent] {
        let count = printed.iter().filter(|one| one.contains(&line)).count();
        assert_eq!(count, 1, "{line}: {printed:#?}");
    }
    let printed = printed.join("\n");
    assert!(!printed.contains(wrong), "{printed}");
    Ok(())
}

/// The sensors do not find the home then, and that is said. The rest is there.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_port_that_is_taken_is_a_line_and_the_rest_goes_on() -> TestResult {
    let mut plug = Plug::plug_in().await?;
    let address = own_address();
    let _other = TcpListener::bind((address, DOOR)).await?;
    let settings = format!(
        "shelly: {{host: \"{}\", password: !secret fan}}\n",
        plug.address
    );
    let scratch = home_with(&settings, PASSWORD)?;
    let home = Program::run(scratch.path(), &["--device-bind", &address.to_string()]).await?;
    home.said(&format!(
        "battery sensors by Shelly do not find your home: another program listens at \
         {address}:{DOOR} already — stop it, and start your home again"
    ))?;
    assert_eq!(plug.event().await?, Event::Heard);
    let printed = home.stop().await?.join("\n");
    assert!(!printed.contains("ws://"), "{printed}");
    Ok(())
}
