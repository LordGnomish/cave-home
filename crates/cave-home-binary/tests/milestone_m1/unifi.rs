// SPDX-License-Identifier: Apache-2.0
//! `unifi:`: a console that stands in `configuration.yaml` says who is at home,
//! who rings and who comes in, and what is secret about it or nobody's business
//! is nowhere. What else comes from a console is tested in cave-home-unifi, whose
//! simulated one this is. No real one has been connected yet.

use crate::address::own_address;
use crate::browser::Phone;
use crate::helpers;
use crate::ports::free_port;
use crate::program::{Program, says};
use crate::scratch::Scratch;
use crate::support::{TestError, TestResult, within};
use cave_home_history::store::{self, History};
use cave_home_unifi::home::FILE_NAME;
use cave_home_unifi::testing::console::seconds_ago;
use cave_home_unifi::testing::console::{
    ACCESS, Console, Identity, Mind, NAME, PASSWORD, TOKEN, Things,
};
use cave_home_unifi::testing::console::{Fault, NETWORK, PROTECT};
use cave_home_unifi::testing::house::{EDDA, JONAS, MIRA, TELEVISION, VISITOR, phone, things};
use serde_json::{Value, json};
use std::fs;
use std::io::{Read, Write};
use std::net::{SocketAddr, TcpStream};
use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::process::Command;
use std::time::Duration;
use tokio::time::sleep;

/// The switch for the guests, at the console.
const GUESTS: &str = "/proxy/network/api/s/default/rest/wlanconf/wifi-2";
const SIGN_IN: &str = "/api/auth/login";

/// Mira has agreed to be followed. The Wi-Fi for the guests goes on when she comes
/// home and when somebody rings, and off when somebody has come in.
const SETTINGS: &str = "\
recorder:
unifi:
  host: ADDRESS
  username: hub
  password: !secret console
  phones:
    - name: Mira phone
      mac: 00:00:5E:00:53:01
  guest_wifi: true
  cameras: true
  doors:
    api_token: !secret doors
    port: PORT
person:
  - name: Mira
    followed: true
    device_trackers: device_tracker.mira_phone
automation:
  - alias: Mira comes home
    triggers:
      - trigger: state
        entity_id: person.mira
        from: not_home
        to: home
    actions:
      - action: switch.turn_on
        target: {entity_id: switch.kestrel_guests}
  - alias: Somebody rings
    triggers:
      - trigger: state
        entity_id: event.front_door_doorbell
        not_to: [unavailable, unknown]
    actions:
      - action: switch.turn_on
        target: {entity_id: switch.kestrel_guests}
  - alias: Somebody has come in
    triggers:
      - trigger: state
        entity_id: event.street_door_access
        not_to: [unavailable, unknown]
    actions:
      - action: switch.turn_off
        target: {entity_id: switch.kestrel_guests}
";

/// The settings of a home with this console.
fn settings(console: &Console) -> String {
    let address = console.address;
    let text = SETTINGS.replace("ADDRESS", &address.to_string());
    text.replace("PORT", &address.port().to_string())
}

/// Write `text` into the file `name` of the home, for its owner only.
fn write(folder: &Path, name: &str, text: &str) -> TestResult {
    let path = folder.join(name);
    fs::write(&path, text)?;
    fs::set_permissions(&path, fs::Permissions::from_mode(0o600))?;
    Ok(())
}

/// The folder of a home with these settings, and the secrets for the console.
fn home_with(settings: &str) -> Result<Scratch, TestError> {
    let folder = Scratch::new()?;
    fs::set_permissions(folder.path(), fs::Permissions::from_mode(0o700))?;
    write(folder.path(), "configuration.yaml", settings)?;
    let secrets = format!("console: {PASSWORD}\ndoors: {TOKEN}\n");
    write(folder.path(), "secrets.yaml", &secrets)?;
    Ok(folder)
}

/// What `cave-home check-config` says about the home in `folder`, on either way.
fn check(folder: &Path) -> Result<String, TestError> {
    let output = Command::new(env!("CARGO_BIN_EXE_cave-home"))
        .args(["check-config", "--data-dir"])
        .arg(folder)
        .output()?;
    Ok(String::from_utf8([output.stdout, output.stderr].concat())?)
}

/// Wait until the switch for the guests has been asked for the time `times`, and
/// see what it was to be.
async fn guests_are(mind: &Mind, times: usize, is_on: bool) -> TestResult {
    let asked = mind.is_asked(GUESTS, times).await?;
    assert_eq!(asked.body, json!({ "enabled": is_on }), "{times}");
    Ok(())
}

/// The names of all files in `folder` that have one of `words` in them.
fn with_one_of(words: &[&str], folder: &Path) -> Result<Vec<String>, TestError> {
    let mut found = Vec::new();
    for entry in fs::read_dir(folder)? {
        let path = entry?.path();
        if path.is_dir() {
            found.append(&mut with_one_of(words, &path)?);
            continue;
        }
        let bytes = fs::read(&path)?;
        let is_there = |word: &&str| {
            let mut parts = bytes.windows(word.len());
            parts.any(|part| part.eq_ignore_ascii_case(word.as_bytes()))
        };
        if words.iter().any(is_there) {
            found.push(path.display().to_string());
        }
    }
    Ok(found)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_house_with_a_unifi_console_is_on_the_page_and_in_the_rules() -> TestResult {
    let mut things = things();
    if let Some(guests) = things.wifi.last_mut() {
        guests["enabled"] = json!(false);
    }
    // Mira has been away since the morning.
    things.active.retain(|phone| phone["mac"] != MIRA);
    for phone in things.known.iter_mut().filter(|phone| phone["mac"] == MIRA) {
        phone["last_seen"] = json!(seconds_ago(20_000));
    }
    let console = Console::start(things).await?;
    let mind = console.mind.clone();
    let folder = home_with(&settings(&console))?;
    let folder = folder.path();
    let checked = check(folder)?;
    assert!(checked.contains("is all right"), "{checked}");

    let home = Program::run(folder, &[]).await?;
    let connects = format!(
        "your home connects to your UniFi console at {}",
        console.address
    );
    home.said(&connects)?;
    for path in [NETWORK, PROTECT, ACCESS] {
        mind.is_heard(path).await?;
    }
    let mut browser = Phone::new(home.page()?);
    browser.sign_in(&home.for_people()?).await?;
    let mut page = browser.leave_open().await?;
    browser.sees(&mut page, "Street door", "Locked").await?;
    browser.sees(&mut page, "Kestrel guests", "Off").await?;
    let shown = browser.home().await?;
    for name in ["Jonas", "Edda", "Television", "Somebody's phone"] {
        assert!(!shown.contains(name), "{name}: {shown}");
    }

    mind.network("sta:sync", &phone(MIRA, "Mira's phone"));
    guests_are(&mind, 1, true).await?;
    browser.sees(&mut page, "Kestrel guests", "On").await?;
    let passage = json!({"result": "ACCESS", "published": 1_701_087_091_000_u64, "metadata": {
        "actor": {"display_name": "Jonas"}, "authentication": {"display_name": "NFC"},
        "door": {"id": "door-1", "type": "door"},
    }});
    mind.access("access.logs.insights.add", &passage);
    guests_are(&mind, 2, false).await?;
    browser.sees(&mut page, "Kestrel guests", "Off").await?;
    let ring = json!({"type": "ring", "camera": "cam-door", "start": 1, "end": null});
    mind.protect("add", "event", "ring-1", &ring);
    guests_are(&mind, 3, true).await?;

    let printed = home.stop().await?.join("\n");
    for word in [PASSWORD, TOKEN, MIRA, "Jonas", "error"] {
        assert!(!printed.contains(word), "{word}: {printed}");
    }
    let names = says(&["devices", "--data-dir", &folder.to_string_lossy()])?;
    for id in [
        "camera.front_door",
        "device_tracker.mira_phone",
        "lock.street_door",
    ] {
        assert!(names.contains(id), "{id}: {names}");
    }
    nobody_else_is_known(folder)?;
    console.stop().await?;
    Ok(())
}

/// The answer of the messages at `address` to `GET <path>`.
fn answer(address: SocketAddr, path: &str, token: &str) -> Result<Vec<u8>, TestError> {
    let mut app = TcpStream::connect(address)?;
    let head = format!(
        "GET {path} HTTP/1.1\r\nHost: hub\r\nAuthorization: Bearer {token}\r\nConnection: \
         close\r\n\r\n"
    );
    app.write_all(head.as_bytes())?;
    let mut answer = Vec::new();
    app.read_to_end(&mut answer)?;
    Ok(answer)
}

/// Somebody rings, and the phone shows who it is.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_ring_is_on_the_phone_with_a_picture() -> TestResult {
    const RINGS: &str = "\
automation:
  - alias: Somebody rings
    triggers:
      - trigger: state
        entity_id: event.front_door_doorbell
        not_to: [unavailable, unknown]
    actions:
      - action: notify.mira
        data:
          message: Somebody is at the door
          data: {image: /api/camera_proxy/camera.front_door}
";
    let picture = [&[0xff, 0xd8, 0xff, 0xe0][..], b"who rings"].concat();
    let console = Console::start(Things {
        picture: picture.clone(),
        ..things()
    })
    .await?;
    let mind = console.mind.clone();
    let address = console.address;
    let own = own_address();
    let phones = SocketAddr::from((own, free_port(own.into())?));
    let folder = home_with(&format!(
        "unifi: {{host: {address}, username: hub, password: !secret console, cameras: true}}\n\
         {RINGS}"
    ))?;
    let messages = format!("address: http://{phones}\npeople: [{{name: Mira}}]\n");
    write(folder.path(), "notifications.yaml", &messages)?;
    let own = own.to_string();
    let home = Program::run(folder.path(), &["--portal-bind", &own]).await?;
    mind.is_heard(PROTECT).await?;
    let ring = json!({"type": "ring", "camera": "cam-door", "start": 1, "end": null});
    mind.protect("add", "event", "ring-1", &ring);

    let note = fs::read_to_string(folder.path().join("notifications-sign-in.txt"))?;
    let token = note.lines().find_map(|line| line.strip_prefix("token: "));
    let token = token.ok_or("no token")?;
    let message = within("the message", async {
        loop {
            let said = answer(phones, "/mira/json?poll=1", token)?;
            let said = String::from_utf8(said)?;
            if let Some(line) = said.lines().find(|line| line.contains("at the door")) {
                return Ok::<Value, TestError>(serde_json::from_str(line)?);
            }
            sleep(Duration::from_millis(20)).await;
        }
    })
    .await??;
    let url = message["attachment"]["url"].as_str().ok_or("no picture")?;
    let path = url.strip_prefix(&format!("http://{phones}"));
    let shown = answer(phones, path.ok_or("somewhere else")?, "")?;
    assert!(shown.starts_with(b"HTTP/1.1 200 OK\r\n"));
    assert!(shown.ends_with(&picture));
    home.stop().await?;
    console.stop().await?;
    Ok(())
}

/// Of everybody but Mira there is nothing in the files of the home, and of her
/// nobody finds out later when she was there, nor when somebody came in.
fn nobody_else_is_known(folder: &Path) -> TestResult {
    let secrets = with_one_of(&[PASSWORD, TOKEN], folder)?;
    let expected = folder.join("secrets.yaml").display().to_string();
    assert_eq!(secrets, [expected]);
    let others = [JONAS, EDDA, TELEVISION, VISITOR, "Jonas", "Somebody's"];
    assert_eq!(with_one_of(&others, folder)?, [""; 0]);

    let history = History::open(folder, &store::Settings::default())?;
    let known = history.entities();
    let known: Vec<&str> = known.iter().map(|entity| &*entity.entity_id).collect();
    for id in ["event.front_door_doorbell", "lock.street_door"] {
        assert!(known.contains(&id), "{id}: {known:?}");
    }
    for id in ["device_tracker.mira_phone", "person.mira", "zone.home"] {
        assert!(!known.contains(&id), "{id}: {known:?}");
    }
    let passages = history.states(&["event.street_door_access"], 0, i64::MAX);
    let times = passages.iter().flat_map(|passages| &passages.changes);
    let times: Vec<String> = times.map(|change| change.value.to_string()).collect();
    assert!(times.iter().all(|time| !time.contains("20")), "{times:?}");
    Ok(())
}

/// The home hears of the family one after the other. Mira is out and Jonas is in
/// bed: the house is not empty in between. And nobody finds out later when it was.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_family_has_not_left_before_everybody_was_looked_for() -> TestResult {
    let mut things = things();
    things.active.retain(|phone| phone["mac"] != MIRA);
    for phone in things.known.iter_mut().filter(|phone| phone["mac"] == MIRA) {
        phone["last_seen"] = json!(seconds_ago(20_000));
    }
    let console = Console::start(things).await?;
    let settings = format!(
        "\
recorder:
unifi:
  host: {}
  username: hub
  password: !secret console
  phones:
    - {{name: Mira phone, mac: {MIRA}}}
    - {{name: Jonas phone, mac: {JONAS}}}
person:
  - {{name: Mira, followed: true, device_trackers: device_tracker.mira_phone}}
  - {{name: Jonas, followed: true, device_trackers: device_tracker.jonas_phone}}
group:
  family: {{entities: [person.mira, person.jonas]}}
input_boolean:
  was_empty:
  was_lived_in:
automation:
  - alias: Everybody has left
    triggers: [{{trigger: state, entity_id: group.family, to: not_home}}]
    actions: [{{action: input_boolean.turn_on, target: {{entity_id: input_boolean.was_empty}}}}]
  - alias: Somebody is there
    triggers: [{{trigger: state, entity_id: group.family, to: home}}]
    actions: [{{action: input_boolean.turn_on, target: {{entity_id: input_boolean.was_lived_in}}}}]
",
        console.address
    );
    let folder = home_with(&settings)?;
    let folder = folder.path();
    // It says who is there when the home follows its rules already.
    let list = "/proxy/network/api/s/default/stat/sta";
    console.mind.fails(list, Some(Fault::Late));
    let home = Program::run(folder, &[]).await?;
    console.mind.is_asked(list, 1).await?;
    console.mind.fails(list, None);
    helpers::becomes(folder, "input_boolean.was_lived_in", "on").await?;
    home.stop().await?;
    let was_empty = helpers::kept(folder, "input_boolean.was_empty");
    assert_ne!(was_empty.as_deref(), Some("on"));
    let history = History::open(folder, &store::Settings::default())?;
    let family = history.states(&["group.family"], 0, i64::MAX);
    let family = family.iter().flat_map(|family| &family.changes);
    let family: Vec<String> = family.map(|change| change.value.to_string()).collect();
    let is_told = family.iter().any(|state| state.contains("home"));
    assert!(!is_told, "{family:?}");
    console.stop().await?;
    Ok(())
}

/// One mistake costs what comes from the console and nothing else, and neither it
/// nor a console that does not take the password has it told.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_password_is_in_no_line_whatever_is_wrong() -> TestResult {
    let console = Console::start(things()).await?;
    let right = settings(&console);
    for (from, to, line) in [
        (
            "password: !secret console",
            "password: !secret doors",
            "does not accept the name and the password",
        ),
        (
            "host: ",
            "host: hub:a-password-for-the-tests@",
            "line 3: `host` is the address alone",
        ),
        (
            "password: !secret console",
            "password:a-password-for-the-tests",
            "configuration.yaml, line",
        ),
        (
            "mac: 00:00:5E:00:53:01",
            "mac: 00-00-5E-00-53-7",
            "line 8: `mac` needs the hardware address of the device",
        ),
        ("phones", "phone", "did you mean `phones`?"),
    ] {
        let text = right.replacen(from, to, 1);
        assert_ne!(text, right, "{from}");
        let folder = home_with(&text)?;
        let checked = check(folder.path())?;
        let mut home = Program::run(folder.path(), &[]).await?;
        if home.said(line).is_err() {
            home.wait_for(line).await?;
        }
        let printed = home.stop().await?.join("\n");
        for said in [checked, printed] {
            for word in [PASSWORD, TOKEN, MIRA, "00-00-5E"] {
                assert!(!said.contains(word), "{to}: {said}");
            }
        }
    }
    console.stop().await?;
    Ok(())
}

/// What `cave-home unifi phones` says about the home in `folder`, and whether that
/// was a list.
fn phones(folder: &Path) -> Result<(String, bool), TestError> {
    let output = Command::new(env!("CARGO_BIN_EXE_cave-home"))
        .args(["unifi", "phones", "--data-dir"])
        .arg(folder)
        .output()?;
    let said = String::from_utf8([output.stdout, output.stderr].concat())?;
    Ok((said, output.status.success()))
}

/// Somebody has written down the console and nobody yet. What the command shows can
/// stand in the settings as it is.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_family_chooses_whom_its_home_follows() -> TestResult {
    let console = Console::start(things()).await?;
    let address = console.address;
    let account = format!("unifi:\n  host: {address}\n  username: hub\n");
    let text = format!("{account}  password: !secret console\n");
    let folder = home_with(&text)?;
    let (said, is_list) = phones(folder.path())?;
    assert!(is_list, "{said}");
    for (name, address) in [("Mira's phone", MIRA), ("Edda's tablet", EDDA)] {
        let lines = format!("    - name: \"{name}\"\n      mac: {address}");
        assert!(said.contains(&lines), "{said}");
    }
    for address in [VISITOR, TELEVISION] {
        assert!(!said.contains(address), "{said}");
    }
    assert_eq!(with_one_of(&[MIRA, "Mira"], folder.path())?, [""; 0]);

    // Mira has said yes.
    let (_, lines) = said.split_once("\n\n").ok_or("no lines")?;
    let lines: Vec<&str> = lines.lines().collect();
    let hers = lines.iter().position(|line| line.contains("Mira"));
    let hers = hers.ok_or("no line")?;
    let chosen = [lines[0], lines[hers], lines[hers + 1]].join("\n");
    write(
        folder.path(),
        "configuration.yaml",
        &format!("{text}{chosen}\n"),
    )?;
    let checked = check(folder.path())?;
    assert!(checked.contains("is all right"), "{checked}");
    let home = Program::run(folder.path(), &[]).await?;
    let place = folder.path().to_string_lossy();
    let names = || says(&["devices", "--data-dir", &place]);
    within("Mira's phone in the home", async {
        while !names()?.contains("device_tracker.mira_s_phone") {
            sleep(Duration::from_millis(50)).await;
        }
        Ok::<_, TestError>(())
    })
    .await??;
    home.stop().await?;
    let names = names()?;
    assert!(!names.contains("Edda"), "{names}");

    // Whatever is wrong, there is a sentence for whoever has asked.
    for (text, expected) in [
        ("sun:\n", "there is no `unifi:` in configuration.yaml yet"),
        (&*account, "line 2: your UniFi console needs `password`"),
        (
            &*format!("{account}  password: another\n"),
            "does not accept the name and the password",
        ),
    ] {
        write(folder.path(), "configuration.yaml", text)?;
        let (said, is_list) = phones(folder.path())?;
        assert!(!is_list && said.contains(expected), "{said}");
        assert!(!said.contains("another"), "{said}");
    }
    console.stop().await?;
    Ok(())
}

/// The console stands in the settings no more. Whom the home has followed because of
/// it is in no file then.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn without_a_console_nobody_is_left_whom_the_home_has_followed() -> TestResult {
    let console = Console::start(things()).await?;
    let folder = home_with(&settings(&console))?;
    let home = Program::run(folder.path(), &[]).await?;
    let place = folder.path().to_string_lossy();
    within("Mira's phone in the home", async {
        while !says(&["devices", "--data-dir", &place])?.contains("device_tracker.mira_phone") {
            sleep(Duration::from_millis(50)).await;
        }
        Ok::<_, TestError>(())
    })
    .await??;
    home.stop().await?;
    console.stop().await?;
    let hers = [MIRA, "mira_phone", "Mira phone"];
    let is_known = || -> Result<bool, TestError> {
        let files = with_one_of(&hers, folder.path())?;
        let has = |name: &str| files.iter().any(|file| file.ends_with(name));
        Ok(has("names-and-rooms.json") && has(FILE_NAME))
    };
    assert!(is_known()?);
    // With a mistake somewhere nobody knows whether it is meant.
    write(folder.path(), "configuration.yaml", "sun:\n  - {\n")?;
    Program::run(folder.path(), &[]).await?.stop().await?;
    assert!(is_known()?);
    write(folder.path(), "configuration.yaml", "sun:\n")?;
    let home = Program::run(folder.path(), &[]).await?;
    assert!(home.said("UniFi").is_err(), "{:?}", home.printed);
    home.stop().await?;
    assert_eq!(with_one_of(&hers, folder.path())?, [""; 0]);
    Ok(())
}

/// Whoever takes the place of the console gets nothing, also after the home has
/// been started again.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn only_the_console_of_the_home_is_told_the_password() -> TestResult {
    let console = Console::start(things()).await?;
    let folder = home_with(&settings(&console))?;
    let home = Program::run(folder.path(), &[]).await?;
    // It is the console of this home when it has told how everything is.
    let remembered = folder.path().join(FILE_NAME);
    within("the file about the console", async {
        while !remembered.exists() {
            sleep(Duration::from_millis(5)).await;
        }
    })
    .await?;
    home.stop().await?;
    let (mind, _, address) = console.stop().await?;
    let signed_in = mind.asked(SIGN_IN).len();
    assert_eq!(signed_in, 1);
    assert_eq!(mind.asked(SIGN_IN)[0].body["username"], Value::from(NAME));

    let other = Console::again(mind.clone(), Identity::new()?, address).await?;
    let mut home = Program::run(folder.path(), &[]).await?;
    let line = "cannot show that it is your UniFi console";
    if home.said(line).is_err() {
        home.wait_for(line).await?;
    }
    home.stop().await?;
    assert_eq!(mind.asked(SIGN_IN).len(), signed_in);
    other.stop().await?;
    Ok(())
}
