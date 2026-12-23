// SPDX-License-Identifier: Apache-2.0
//! Matter devices in the home of a family: somebody types the code of a lamp, a
//! rule switches it, and one day it goes. Everything is done with the commands
//! of `cave-home`.
//!
//! The lamp is simulated. It speaks the protocol over sockets of this computer,
//! and the home finds it as it finds every device: the lamp announces itself. No
//! real one has been connected yet.

use crate::program::{Program, says};
use crate::scratch::Scratch;
use crate::support::{TestError, TestResult, within};
use cave_home_matter::discovery::Network;
use cave_home_matter::store::FILE_NAME;
use cave_home_matter::testing::air::OnAir;
use cave_home_matter::testing::device::{DIGITS, Device, Memory, at};
use cave_home_matter::tlv::Value;
use std::fs;
use std::io::Write;
use std::path::Path;
use std::process::{Command, Output, Stdio};
use std::thread;
use std::time::Duration;
use tokio::time::sleep;

const LAMP: &str = "light.example_lamp";
const DOOR: &str = "binary_sensor.example_lamp";

/// The code of a device that is not in this network.
const ELSEWHERE: &str = "02491107530";

/// The code of the lock, whose number is another one than that of the lamp: the
/// homes of all tests hear every device.
const OF_THE_LOCK: &str = "03331712331";
const NUMBER_OF_THE_LOCK: u16 = 0x200;

/// The same for one that the home can show nothing of.
const OF_THE_ODD_ONE: &str = "04970112335";
const NUMBER_OF_THE_ODD_ONE: u16 = 0x300;

/// The same for the one whose home loses its key.
const OF_THE_FORGOTTEN: &str = "10054912339";
const NUMBER_OF_THE_FORGOTTEN: u16 = 0x400;

const SETTINGS: &str = "\
automation:
  - alias: Light when somebody comes
    triggers:
      - trigger: state
        entity_id: binary_sensor.example_lamp
        to: \"on\"
    actions:
      - action: light.turn_on
        target:
          entity_id: light.example_lamp
";

/// `cave-home <arguments>` for the home in `folder`, and somebody who types
/// `answer`.
fn asked(folder: &Path, arguments: &[&str], answer: &str) -> Result<Output, TestError> {
    let mut process = Command::new(env!("CARGO_BIN_EXE_cave-home"))
        .args(arguments)
        .arg("--data-dir")
        .arg(folder)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()?;
    let mut keyboard = process.stdin.take().ok_or("no keyboard")?;
    // Whoever asks nothing does not read it.
    let _ = keyboard.write_all(answer.as_bytes());
    drop(keyboard);
    Ok(process.wait_with_output()?)
}

/// What it says that cannot be done.
fn refuses(folder: &Path, arguments: &[&str], answer: &str) -> Result<String, TestError> {
    let output = asked(folder, arguments, answer)?;
    assert!(!output.status.success(), "{arguments:?}");
    Ok(String::from_utf8(output.stderr)?)
}

/// What it says when it has done something.
fn does(folder: &Path, arguments: &[&str]) -> Result<String, TestError> {
    let folder = folder.to_str().ok_or("no text")?;
    says(&[arguments, &["--data-dir", folder]].concat())
}

/// Wait until `what` is true.
async fn is_so(name: &str, mut what: impl FnMut() -> Result<bool, TestError>) -> TestResult {
    let waiting = async {
        while !what()? {
            sleep(Duration::from_millis(20)).await;
        }
        Ok(())
    };
    within(name, waiting).await?
}

fn is_on(lamp: &Device) -> bool {
    lamp.get(at(1, 6, 0)) == Some(Value::Bool(true))
}

/// The lamp has a contact for a door, which is closed.
fn lamp_with_a_door() -> Result<Memory, TestError> {
    Ok(Memory::lamp()?
        .talkative()
        .with(2, &[0x0015], [(0x45, 0, Value::Bool(true))]))
}

async fn door_is_open(lamp: &Device, is_open: bool) {
    lamp.set(at(2, 0x45, 0), Value::Bool(!is_open)).await;
}

/// No section and no file is needed: the code of the first device is enough.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_lamp_comes_with_its_code_and_goes_when_somebody_says_so() -> TestResult {
    let folder = Scratch::new()?;
    let folder = folder.path();
    fs::write(folder.join("configuration.yaml"), SETTINGS)?;
    let network = Network::by_hand();
    let _air = OnAir::new(&network)?;
    let lamp = Device::start(lamp_with_a_door()?, &network).await?;

    let home = Program::run(folder, &[]).await?;
    let nobody = does(folder, &["matter", "devices"])?;
    assert!(nobody.contains("cave-home matter add"), "{nobody}");
    // One digit is another one. Nothing is made for that.
    let why = refuses(folder, &["matter", "add", "34970112333"], "")?;
    assert!(why.contains("code"), "{why}");
    assert!(!folder.join(FILE_NAME).exists());

    // The code is typed, so it is in no list of programs.
    let output = asked(folder, &["matter", "add"], &format!("{DIGITS}\n"))?;
    let added = String::from_utf8(output.stdout)?;
    assert!(
        added.starts_with("Type the code of the device: "),
        "{added}"
    );
    assert!(added.contains(LAMP) && added.contains(DOOR), "{added}");
    assert!(lamp.is_member());
    let known = does(folder, &["matter", "devices"])?;
    assert!(
        known.contains("Example Lamp") && known.contains(LAMP),
        "{known}"
    );
    assert!(!known.contains("cannot be reached"), "{known}");
    is_so("it is among the devices of the home", || {
        Ok(does(folder, &["devices"])?.contains(LAMP))
    })
    .await?;

    assert!(!is_on(&lamp));
    door_is_open(&lamp, true).await;
    is_so("the rule switches it on", || Ok(is_on(&lamp))).await?;
    let printed = home.stop().await?.join("\n");
    assert!(!printed.contains("did not end in time"), "{printed}");
    assert!(!printed.contains(DIGITS), "{printed}");

    // The file with the key is lost, and somebody has a copy.
    let key = folder.join(FILE_NAME);
    let copy = fs::read(&key)?;
    fs::remove_file(&key)?;
    let mut home = Program::run(folder, &[]).await?;
    let line = "your home has a new key for its Matter devices";
    if home.said(line).is_err() {
        home.wait_for(line).await?;
    }
    home.stop().await?;
    fs::write(&key, copy)?;

    lamp.set(at(1, 6, 0), Value::Bool(false)).await;
    door_is_open(&lamp, false).await;
    let without_power = lamp.stop().await?;
    let home = Program::run(folder, &[]).await?;
    let known = does(folder, &["matter", "devices"])?;
    assert!(
        known.contains("Example Lamp — cannot be reached"),
        "{known}"
    );
    assert!(known.contains(LAMP), "{known}");
    let lamp = Device::start(without_power, &network).await?;
    is_so("it is there again", || {
        let known = does(folder, &["matter", "devices"])?;
        Ok(known.contains(LAMP) && !known.contains("cannot be reached"))
    })
    .await?;
    door_is_open(&lamp, true).await;
    is_so("the rule switches it on again", || Ok(is_on(&lamp))).await?;

    // One that the home can show nothing of has a number and no name.
    let odd = Device::start(Memory::new(0xFFF1, 0x8000)?, &network).await?;
    let added = does(folder, &["matter", "add", DIGITS])?;
    assert!(added.contains("belongs to your home now"), "{added}");
    let known = does(folder, &["matter", "devices"])?;
    let line = known.lines().find(|line| line.contains("nothing to show"));
    let number = line.and_then(|line| line.split_whitespace().next());
    let number = number.ok_or("no number")?;
    does(folder, &["matter", "remove", number, "--yes"])?;
    assert!(!odd.is_member());

    // Somebody is asked first, and thinks again.
    let remove = ["matter", "remove", LAMP];
    for answer in ["n\n", "", "what?\n"] {
        let output = asked(folder, &remove, answer)?;
        let said = String::from_utf8(output.stdout)?;
        assert!(said.contains(LAMP) && said.contains(DOOR), "{said}");
        assert!(!output.status.success());
    }
    assert!(lamp.is_member());
    let output = asked(folder, &remove, "y\n")?;
    let said = String::from_utf8(output.stdout)?;
    assert!(output.status.success(), "{said}");
    assert!(!lamp.is_member());
    let known = does(folder, &["matter", "devices"])?;
    assert!(!known.contains(LAMP), "{known}");
    let why = refuses(folder, &remove, "y\n")?;
    assert!(why.contains("no Matter device"), "{why}");
    is_so("it is no device of the home any more", || {
        let known = does(folder, &["devices"])?;
        Ok(!known.contains(LAMP) && !known.contains(DOOR))
    })
    .await?;
    home.stop().await?;
    let why = refuses(folder, &["matter", "devices"], "")?;
    assert!(why.contains("does not run at the moment"), "{why}");
    // Nobody is asked for a code that nobody can use.
    let output = asked(folder, &["matter", "add"], &format!("{DIGITS}\n"))?;
    assert!(!output.status.success());
    let (said, why) = (
        String::from_utf8(output.stdout)?,
        String::from_utf8(output.stderr)?,
    );
    assert_eq!(said, "");
    assert!(why.contains("does not run at the moment"), "{why}");
    Ok(())
}

/// The file with the key is lost, and nobody has a copy. The home says what is
/// left, and lets it go.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn what_is_left_of_a_lost_key_can_go() -> TestResult {
    let folder = Scratch::new()?;
    let folder = folder.path();
    let network = Network::by_hand();
    let _air = OnAir::new(&network)?;
    let fresh = || -> Result<Memory, TestError> {
        let mut memory = lamp_with_a_door()?;
        memory.discriminator = NUMBER_OF_THE_FORGOTTEN;
        Ok(memory)
    };
    let lamp = Device::start(fresh()?, &network).await?;
    let home = Program::run(folder, &[]).await?;
    does(folder, &["matter", "add", OF_THE_FORGOTTEN])?;
    home.stop().await?;
    fs::remove_file(folder.join(FILE_NAME))?;
    let home = Program::run(folder, &[]).await?;
    let left = does(folder, &["matter", "devices"])?;
    assert!(left.contains(LAMP) && left.contains(DOOR), "{left}");
    assert!(left.contains("saved copy"), "{left}");
    let output = asked(folder, &["matter", "remove", LAMP], "yes\n")?;
    let said = String::from_utf8(output.stdout)?;
    assert!(output.status.success(), "{said}");
    assert!(said.contains("This removes"), "{said}");
    assert!(said.contains(DOOR), "{said}");
    let nothing = does(folder, &["matter", "devices"])?;
    assert!(nothing.contains("no Matter device"), "{nothing}");
    // The lamp is reset, and is called as before.
    drop(lamp.stop().await?);
    let _lamp = Device::start(fresh()?, &network).await?;
    let added = does(folder, &["matter", "add", OF_THE_FORGOTTEN])?;
    assert!(added.contains(&format!("{LAMP} ")), "{added}");
    home.stop().await?;
    Ok(())
}

/// The home has a key for its Matter devices and nothing about them in its
/// settings, and nobody gives it an order. It calls them all the same, also
/// when they have nothing to show.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_home_that_has_a_key_calls_its_devices() -> TestResult {
    let folder = Scratch::new()?;
    let folder = folder.path();
    let network = Network::by_hand();
    let _air = OnAir::new(&network)?;
    let mut memory = Memory::new(0xFFF1, 0x8000)?.talkative();
    memory.discriminator = NUMBER_OF_THE_ODD_ONE;
    let device = Device::start(memory, &network).await?;
    let home = Program::run(folder, &[]).await?;
    does(folder, &["matter", "add", OF_THE_ODD_ONE])?;
    home.stop().await?;
    is_so("nobody listens to it", || Ok(!device.is_watched())).await?;
    let home = Program::run(folder, &[]).await?;
    is_so("the home listens to it", || Ok(device.is_watched())).await?;
    home.stop().await?;
    Ok(())
}

/// The home has a key for its Matter devices and nothing about them in its
/// settings, and nobody gives it an order. It calls them all the same, also
/// when they have nothing to show.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_home_that_has_a_key_calls_its_devices() -> TestResult {
    let folder = Scratch::new()?;
    let folder = folder.path();
    let network = Network::by_hand();
    let _air = OnAir::new(&network)?;
    let mut memory = Memory::new(0xFFF1, 0x8000)?.talkative();
    memory.discriminator = NUMBER_OF_THE_ODD_ONE;
    let device = Device::start(memory, &network).await?;
    let home = Program::run(folder, &[]).await?;
    does(folder, &["matter", "add", OF_THE_ODD_ONE])?;
    home.stop().await?;
    is_so("nobody listens to it", || Ok(!device.is_watched())).await?;
    let home = Program::run(folder, &[]).await?;
    is_so("the home listens to it", || Ok(device.is_watched())).await?;
    home.stop().await?;
    Ok(())
}

/// The code for a door is in the rules of the family and at the lock, and
/// nowhere else, whatever the home writes down.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_code_is_in_no_line_and_in_no_file() -> TestResult {
    const CODE: &str = "73519482";
    let folder = Scratch::new()?;
    let folder = folder.path();
    let settings = format!(
        "\
recorder:
  commit_interval: 1
automation:
  - triggers:
      - trigger: state
        entity_id: binary_sensor.example_lamp
        to: \"on\"
    actions:
      - action: lock.unlock
        target:
          entity_id: lock.example_lamp
        data:
          code: \"{CODE}\"
"
    );
    fs::write(folder.join("configuration.yaml"), settings)?;
    let network = Network::by_hand();
    let _air = OnAir::new(&network)?;
    let mut lock = Memory::new(0xFFF1, 0x8000)?
        .with(
            1,
            &[0x000A],
            [
                (0x101, 0, Value::from(1_u8)),
                (0x101, 0x17, Value::from(8_u8)),
                (0x101, 0x18, Value::from(4_u8)),
                (0x101, 0x33, Value::Bool(true)),
                (0x101, 0xFFFC, Value::from(0x81_u32)),
            ],
        )
        .with(2, &[0x0015], [(0x45, 0, Value::Bool(true))]);
    lock.discriminator = NUMBER_OF_THE_LOCK;
    let lock = Device::start(lock, &network).await?;
    let home = Program::run(folder, &["--log-level", "trace"]).await?;
    asked(folder, &["matter", "add"], &format!("{OF_THE_LOCK}\n"))?;
    assert!(lock.is_member());
    // It refuses first, and that is told.
    lock.refuse(0x101, 1, 0x01);
    door_is_open(&lock, true).await;
    let is_heard = |lock: &Device, count| {
        let heard = lock.heard();
        let typed = heard
            .iter()
            .filter(|(_, fields)| fields.get(0).and_then(Value::bytes) == Some(CODE.as_bytes()));
        typed.count() == count
    };
    is_so("the lock has heard the code", || Ok(is_heard(&lock, 1))).await?;
    lock.refuse(0x101, 1, 0);
    door_is_open(&lock, false).await;
    sleep(Duration::from_millis(200)).await;
    door_is_open(&lock, true).await;
    is_so("the lock has heard it again", || Ok(is_heard(&lock, 2))).await?;
    sleep(Duration::from_millis(1500)).await;
    let printed = home.stop().await?.join("\n");
    for secret in [CODE, OF_THE_LOCK, "20202021"] {
        assert!(!printed.contains(secret), "{secret}: {printed}");
        let mut folders = vec![folder.to_owned()];
        while let Some(next) = folders.pop() {
            for file in fs::read_dir(next)? {
                let path = file?.path();
                let is_settings = path.extension().is_some_and(|end| end == "yaml");
                if path.is_dir() {
                    folders.push(path);
                } else if !is_settings {
                    let bytes = fs::read(&path)?;
                    let mut parts = bytes.windows(secret.len());
                    let has = parts.any(|part| part == secret.as_bytes());
                    assert!(!has, "{secret} is in {}", path.display());
                }
            }
        }
    }
    Ok(())
}

/// The home goes on without its Matter devices, and says what to do.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_damaged_key_is_one_sentence() -> TestResult {
    let folder = Scratch::new()?;
    let folder = folder.path();
    let file = folder.join(FILE_NAME);
    fs::write(&file, "{")?;
    let mut home = Program::run(folder, &[]).await?;
    let line = home.said("your home starts without Matter")?;
    assert!(line.contains("is damaged"), "{line}");
    assert_eq!(fs::read_to_string(&file)?, "{");
    let why = refuses(folder, &["matter", "add", DIGITS], "")?;
    assert!(why.contains("the log of your home"), "{why}");
    // Somebody puts it right.
    fs::remove_file(&file)?;
    home.wait_for("Matter works now").await?;
    home.stop().await?;
    Ok(())
}

/// Whoever wants to be ready for them writes `matter:`.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_section_starts_it_without_a_device() -> TestResult {
    let folder = Scratch::new()?;
    let folder = folder.path();
    fs::write(folder.join("configuration.yaml"), "matter:\n")?;
    let home = Program::run(folder, &[]).await?;
    assert!(folder.join(FILE_NAME).exists());
    // The home stops while somebody waits for a device that is not there.
    let place = folder.to_owned();
    let waiting = thread::spawn(move || refuses(&place, &["matter", "add", ELSEWHERE], ""));
    sleep(Duration::from_millis(500)).await;
    let printed = home.stop().await?.join("\n");
    assert!(!printed.contains("did not end in time"), "{printed}");
    let why = waiting.join().map_err(|_| "it has failed")??;
    assert!(why.contains("has stopped in the meantime"), "{why}");
    Ok(())
}
