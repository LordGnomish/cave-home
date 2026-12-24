// SPDX-License-Identifier: Apache-2.0
//! Zigbee devices in the home of a family: somebody puts a stick in, writes down
//! where it is, and lets a lamp join. Everything is done with the commands of
//! `cave-home`. Simulated are the stick, on a socket of this computer, and the
//! devices behind it. No real stick has been connected yet.

use crate::program::{Program, says};
use crate::scratch::Scratch;
use crate::support::{TestError, TestResult, within};
use cave_home_zigbee_stick::captured;
use cave_home_zigbee_stick::devices::Device;
use cave_home_zigbee_stick::stick::Stick;
use std::fs;
use std::io::{BufRead, BufReader, Lines, Read, Write};
use std::path::Path;
use std::process::{Child, ChildStdout, Command, Stdio};
use std::time::{Duration, Instant};
use tokio::time::sleep;

const LAMP: u64 = 0x0200_0000_0000_00a1;
const PLUG: u64 = 0x0200_0000_0000_00a2;

/// The cluster On/Off (ZCL revision 8, 3.8).
const ON_OFF: u16 = 0x0006;

/// `cave-home <arguments>` for the home in `folder`, while it runs.
struct Asked {
    process: Child,
    lines: Lines<BufReader<ChildStdout>>,
}

impl Drop for Asked {
    fn drop(&mut self) {
        let _ = self.process.kill();
        let _ = self.process.wait();
    }
}

impl Asked {
    fn new(folder: &Path, arguments: &[&str]) -> Result<Self, TestError> {
        let mut process = Command::new(env!("CARGO_BIN_EXE_cave-home"))
            .args(arguments)
            .arg("--data-dir")
            .arg(folder)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()?;
        let output = process.stdout.take().ok_or("no output")?;
        let lines = BufReader::new(output).lines();
        Ok(Self { process, lines })
    }

    /// Answer what it asks.
    fn answer(&mut self, lines: &[&str]) -> TestResult {
        let input = self.process.stdin.as_mut().ok_or("no input")?;
        for line in lines {
            writeln!(input, "{line}")?;
        }
        Ok(())
    }

    /// The next line with `text` in it.
    fn wait_for(&mut self, text: &str) -> Result<String, TestError> {
        for line in &mut self.lines {
            let line = line?;
            if line.contains(text) {
                return Ok(line);
            }
        }
        Err(format!("it ended without `{text}`").into())
    }

    /// What it says when it ends because something cannot be done.
    fn fails(&mut self) -> Result<String, TestError> {
        for line in &mut self.lines {
            line?;
        }
        assert!(!self.process.wait()?.success());
        let mut why = String::new();
        let errors = self.process.stderr.as_mut().ok_or("no errors")?;
        errors.read_to_string(&mut why)?;
        Ok(why)
    }
}

/// Wait until the home has said `text`. It can have done so before it has said
/// where its page is.
async fn tells(home: &mut Program, text: &str) -> TestResult {
    if home.said(text).is_err() {
        home.wait_for(text).await?;
    }
    Ok(())
}

/// What `cave-home <arguments>` says that cannot be done.
fn refuses(folder: &Path, arguments: &[&str]) -> Result<String, TestError> {
    let output = Command::new(env!("CARGO_BIN_EXE_cave-home"))
        .args(arguments)
        .arg("--data-dir")
        .arg(folder)
        .output()?;
    assert!(!output.status.success(), "{arguments:?}");
    assert_eq!(String::from_utf8(output.stdout)?, "", "{arguments:?}");
    Ok(String::from_utf8(output.stderr)?)
}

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

fn plug_is_on(stick: &Stick) -> bool {
    stick.with(|world| world.device(PLUG).value(1, ON_OFF, 0) == Some(&[1]))
}

/// A data folder with these settings.
fn home_with(settings: &str) -> Result<Scratch, TestError> {
    let folder = Scratch::new()?;
    fs::write(folder.path().join("configuration.yaml"), settings)?;
    Ok(folder)
}

/// Somebody puts the stick in, lets a lamp and a plug join, and has the plug do
/// what the lamp does. It is all there again after a restart.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_lamp_joins_and_is_there_again() -> TestResult {
    let stick = Stick::new(14).await?;
    let settings = format!(
        "\
zigbee:
  port: tcp://{}
automation:
  - alias: The plug follows the lamp
    triggers:
      - trigger: state
        entity_id: light.colour_lamp
        to: \"on\"
    actions:
      - action: switch.turn_on
        target:
          entity_id: switch.plug
",
        stick.port
    );
    let folder = home_with(&settings)?;
    let folder = folder.path();
    let mut home = Program::run(folder, &[]).await?;
    tells(&mut home, "your Zigbee network runs").await?;
    let nobody = does(folder, &["zigbee", "devices"])?;
    assert!(
        nobody.contains("No Zigbee device has joined yet"),
        "{nobody}"
    );
    assert!(!stick.with(|world| world.is_open()));

    let mut joining = Asked::new(folder, &["zigbee", "join"])?;
    joining.wait_for("New devices can join for 4 minutes")?;
    assert!(stick.with(|world| world.is_open()));
    assert!(stick.with(|world| world.join(Device::lamp(LAMP))));
    joining.wait_for("has joined. In your home it is:")?;
    let line = joining.wait_for("light.")?;
    assert_eq!(line.split_whitespace().next(), Some("light.colour_lamp"));
    assert!(stick.with(|world| world.join(Device::plug(PLUG))));
    joining.wait_for("switch.plug")?;
    // One at a time.
    let why = refuses(folder, &["zigbee", "join"])?;
    assert!(why.contains("Somebody is letting devices join"), "{why}");
    // Ctrl-C: nobody else can join, unless somebody asks for that again.
    drop(joining);
    let mut joining = Asked::new(folder, &["zigbee", "join"])?;
    joining.wait_for("New devices can join for 4 minutes")?;
    sleep(Duration::from_millis(200)).await;
    assert!(stick.with(|world| world.is_open()));
    drop(joining);
    is_so("the network is closed", || {
        Ok(!stick.with(|world| world.is_open()))
    })
    .await?;

    is_so("they are known", || {
        let known = does(folder, &["devices"])?;
        Ok(known.contains("light.colour_lamp") && known.contains("switch.plug"))
    })
    .await?;
    let known = does(folder, &["zigbee", "devices"])?;
    assert!(known.contains("light.colour_lamp"), "{known}");
    assert!(!known.contains("cannot be reached"), "{known}");
    home.stop().await?;

    // The rule finds them only now: it was read before they came.
    let mut home = Program::run(folder, &[]).await?;
    tells(&mut home, "your Zigbee network runs").await?;
    is_so("they are there", || {
        let known = does(folder, &["zigbee", "devices"])?;
        Ok(known.contains("switch.plug") && !known.contains("cannot be reached"))
    })
    .await?;
    // Somebody switches the lamp on at its own button.
    assert!(!plug_is_on(&stick));
    let said = stick.with(|world| world.act(LAMP, |lamp| lamp.set(11, ON_OFF, 0, &[1])));
    assert_eq!(said, 1);
    is_so("the plug follows the lamp", || Ok(plug_is_on(&stick))).await?;

    let gone = does(folder, &["zigbee", "remove", "switch.plug"])?;
    assert!(gone.contains("switch.plug"), "{gone}");
    let known = does(folder, &["zigbee", "devices"])?;
    assert!(!known.contains("switch.plug"), "{known}");
    let why = refuses(folder, &["zigbee", "remove", "switch.plug"])?;
    assert!(why.contains("is no Zigbee device of your home"), "{why}");
    // The home stops while somebody lets devices join.
    let mut joining = Asked::new(folder, &["zigbee", "join"])?;
    joining.wait_for("New devices can join for 4 minutes")?;
    let printed = home.stop().await?;
    assert!(!stick.with(|world| world.is_open()));
    for line in &printed {
        assert!(!line.contains("Zigbee stick did not end"), "{line}");
    }
    assert!(!folder.join("orders.sock").exists());
    let why = refuses(folder, &["zigbee", "devices"])?;
    assert!(why.contains("does not run at the moment"), "{why}");
    Ok(())
}

/// A device with a code on its label joins with that and with nothing else.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_device_joins_with_its_code() -> TestResult {
    let stick = Stick::new(14).await?;
    let folder = home_with(&format!("zigbee:\n  port: tcp://{}\n", stick.port))?;
    let folder = folder.path();
    let mut home = Program::run(folder, &[]).await?;
    tells(&mut home, "your Zigbee network runs").await?;
    let address = format!("{LAMP:016X}");
    // The example of the Base Device Behavior 3.0.1, 10.1, and one digit less right.
    let code = "83FE D340 7A93 9723 A5C6 39B2 6916 D505 C3B5";
    let wrong = "83FE D340 7A93 9723 A5C6 39B2 6916 D505 C3B6";
    let join = |code: &str| {
        let mut joining = Asked::new(folder, &["zigbee", "join", "--code"])?;
        joining.answer(&[code, &address])?;
        Ok::<_, TestError>(joining)
    };
    let why = join(wrong)?.fails()?;
    assert!(why.contains("compare it with the label"), "{why}");
    let begin = Instant::now();
    let mut joining = join(code)?;
    joining.wait_for("The device with this code can join")?;
    let key = stick.with(|world| world.keys.get(&LAMP).cloned());
    let key = key.ok_or("the stick has no key")?;
    let lamp = Device {
        code_key: Some(key.as_slice().try_into()?),
        ..Device::lamp(LAMP)
    };
    assert!(!stick.with(|world| world.join(Device::plug(PLUG))));
    assert!(stick.with(|world| world.join(lamp)));
    joining.wait_for("light.colour_lamp")?;
    // It was for this one, and is over long before the four minutes are.
    joining.wait_for("One device has joined")?;
    assert!(begin.elapsed() < Duration::from_secs(120));
    let printed = home.stop().await?;
    let is_told = |line: &String| line.replace(' ', "").contains("83FED340");
    assert!(!printed.iter().any(is_told), "{printed:#?}");
    Ok(())
}

/// The home goes on without Zigbee, and says what to do.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_damaged_file_is_one_sentence() -> TestResult {
    let stick = Stick::new(14).await?;
    let folder = home_with(&format!("zigbee:\n  port: tcp://{}\n", stick.port))?;
    let folder = folder.path();
    let file = folder.join("zigbee-devices.json");
    fs::write(&file, "{")?;
    let mut home = Program::run(folder, &[]).await?;
    let line = home.said("your home starts without your Zigbee stick")?;
    assert!(line.contains("is damaged"), "{line}");
    let why = refuses(folder, &["zigbee", "join"])?;
    assert!(why.contains("the log of your home"), "{why}");
    // Somebody puts a saved copy of it back.
    fs::remove_file(&file)?;
    tells(&mut home, "your Zigbee stick works now").await?;
    home.stop().await?;
    Ok(())
}

/// The stick has the network of another home. That one is lost only if somebody
/// says so, once.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_network_of_another_home_stays_until_somebody_agrees() -> TestResult {
    let stick = Stick::new(14).await?;
    let settings = format!("zigbee:\n  port: tcp://{}\n", stick.port);
    let theirs = home_with(&settings)?;
    let mut home = Program::run(theirs.path(), &[]).await?;
    tells(&mut home, "your Zigbee network runs").await?;
    let why = refuses(
        theirs.path(),
        &["zigbee", "new-network", "--forget-devices"],
    )?;
    assert!(why.contains("nothing has been changed"), "{why}");
    home.stop().await?;
    let before = stick.with(|world| world.network.clone());

    let ours = home_with(&settings)?;
    let mut home = Program::run(ours.path(), &[]).await?;
    tells(&mut home, "belongs to another Zigbee network").await?;
    let why = refuses(ours.path(), &["zigbee", "join"])?;
    assert!(why.contains("belongs to another Zigbee network"), "{why}");
    let why = refuses(ours.path(), &["zigbee", "new-network"])?;
    assert!(why.contains("--forget-devices"), "{why}");
    assert_eq!(stick.with(|world| world.network.clone()), before);
    let done = does(ours.path(), &["zigbee", "new-network", "--forget-devices"])?;
    assert!(done.contains("You have a new Zigbee network"), "{done}");
    assert_ne!(stick.with(|world| world.network.clone()), before);
    tells(&mut home, "your Zigbee network runs").await?;
    home.stop().await?;
    Ok(())
}

/// The stick is broken, and there is a new one. What joins again has its name
/// back, and what does not can be removed.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_new_stick_takes_the_place_of_a_broken_one() -> TestResult {
    let settings = |stick: &Stick| format!("zigbee:\n  port: tcp://{}\n", stick.port);
    let broken = Stick::new(14).await?;
    let folder = home_with(&settings(&broken))?;
    let folder = folder.path();
    let mut home = Program::run(folder, &[]).await?;
    tells(&mut home, "your Zigbee network runs").await?;
    let mut joining = Asked::new(folder, &["zigbee", "join"])?;
    joining.wait_for("New devices can join")?;
    assert!(broken.with(|world| world.join(Device::lamp(LAMP))));
    joining.wait_for("light.colour_lamp")?;
    assert!(broken.with(|world| world.join(Device::plug(PLUG))));
    joining.wait_for("switch.plug")?;
    // It breaks while somebody waits for another device.
    broken.with(|world| world.plugged = false);
    let why = joining.fails()?;
    assert!(why.contains("Zigbee stick"), "{why}");
    home.stop().await?;

    let new = Stick::new(14).await?;
    new.with(|world| world.address = 0x0200_0000_0000_0002);
    fs::write(folder.join("configuration.yaml"), settings(&new))?;
    let mut home = Program::run(folder, &[]).await?;
    tells(&mut home, "this is not the Zigbee stick your devices know").await?;
    does(folder, &["zigbee", "new-network", "--forget-devices"])?;
    let known = does(folder, &["zigbee", "devices"])?;
    let (first, left) = known
        .split_once("Not in the network any more")
        .ok_or("none")?;
    assert_eq!(first, "");
    assert!(left.contains("light.colour_lamp") && left.contains("switch.plug"));

    let mut joining = Asked::new(folder, &["zigbee", "join"])?;
    joining.wait_for("New devices can join")?;
    assert!(new.with(|world| world.join(Device::lamp(LAMP))));
    joining.wait_for("light.colour_lamp")?;
    drop(joining);
    let known = does(folder, &["zigbee", "devices"])?;
    let (here, left) = known
        .split_once("Not in the network any more")
        .ok_or("none")?;
    assert!(here.contains("light.colour_lamp"), "{known}");
    assert!(
        left.contains("switch.plug") && !left.contains("light"),
        "{known}"
    );
    does(folder, &["zigbee", "remove", "switch.plug"])?;
    let known = does(folder, &["zigbee", "devices"])?;
    assert!(!known.contains("switch.plug"), "{known}");
    home.stop().await?;
    Ok(())
}

/// A door sensor takes its time for each answer, and another device says nothing
/// at all. Both are told as they are.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn whoever_is_slow_or_silent_is_told() -> TestResult {
    const DOOR: u64 = 0x0200_0000_0000_00b2;
    let stick = Stick::new(14).await?;
    let folder = home_with(&format!("zigbee:\n  port: tcp://{}\n", stick.port))?;
    let folder = folder.path();
    let mut home = Program::run(folder, &[]).await?;
    tells(&mut home, "your Zigbee network runs").await?;
    let mut joining = Asked::new(folder, &["zigbee", "join"])?;
    joining.wait_for("New devices can join")?;
    let door = Device {
        delay: Duration::from_millis(1500),
        ..Device::zone(DOOR, 0x0015)
    };
    assert!(stick.with(|world| world.join(door)));
    let line = joining.wait_for("Sensor has joined")?;
    assert!(line.contains("still being set up"), "{line}");
    joining.wait_for("Sensor has joined. In your home it is:")?;
    joining.wait_for("binary_sensor.")?;
    // The home knows the door already. It is reset, and falls asleep too early.
    stick.with(|world| {
        let mut door = world.device(DOOR).clone();
        door.reset();
        world.device(DOOR).listens = false;
        assert!(world.join(door));
    });
    let line = joining.wait_for("Sensor has joined")?;
    assert!(line.contains("still being set up"), "{line}");
    // Somebody presses its button.
    stick.with(|world| world.rejoin(DOOR));
    joining.wait_for("Sensor has joined. In your home it is:")?;
    let silent = Device {
        listens: false,
        ..Device::plug(PLUG)
    };
    assert!(stick.with(|world| world.join(silent)));
    let line = joining.wait_for("has not said yet what it is")?;
    let address = format!("{PLUG:016x}");
    assert!(line.contains(&address), "{line}");
    drop(joining);
    let known = does(folder, &["zigbee", "devices"])?;
    assert!(known.contains(&address), "{known}");
    does(folder, &["zigbee", "remove", &address])?;
    let known = does(folder, &["zigbee", "devices"])?;
    assert!(!known.contains(&address), "{known}");
    home.stop().await?;
    Ok(())
}

/// The locks that people have, in the program: the plug goes on, and a rule locks
/// all doors. When the last one says that it is locked, the plug goes off again.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_rule_locks_the_doors() -> TestResult {
    const DOORS: u64 = 0x0200_0000_0000_00e1;
    let stick = Stick::new(14).await?;
    let locks: Vec<_> = captured::locks(DOORS);
    let ids = [
        "lock.keypad_lock",
        "lock.front_lock",
        "lock.handle_lock",
        "lock.hidden_lock",
        "lock.yard_lock",
    ];
    let conditions = ids.map(|id| {
        format!("      - condition: state\n        entity_id: {id}\n        state: locked\n")
    });
    let conditions = conditions.concat();
    let settings = format!(
        "\
zigbee:
  port: tcp://{}
automation:
  - alias: Lock everything
    triggers:
      - trigger: state
        entity_id: switch.plug
        to: \"on\"
    actions:
      - action: lock.lock
        target:
          entity_id: [{ids}]
  - alias: Everything is locked
    mode: queued
    triggers:
      - trigger: state
        entity_id: [{ids}]
        to: locked
    conditions:
{conditions}    actions:
      - action: switch.turn_off
        target:
          entity_id: switch.plug
",
        stick.port,
        ids = ids.join(", ")
    );
    let folder = home_with(&settings)?;
    let folder = folder.path();
    let mut home = Program::run(folder, &[]).await?;
    tells(&mut home, "your Zigbee network runs").await?;
    let mut joining = Asked::new(folder, &["zigbee", "join"])?;
    joining.wait_for("New devices can join")?;
    for lock in &locks {
        // The motor of each takes a while, and none tells when it is there.
        let mut device = Device {
            reports: false,
            ..lock.device.clone()
        };
        device.bolt.takes = Duration::from_millis(500);
        assert!(stick.with(|world| world.join(device)), "{}", lock.file);
        joining.wait_for("has joined")?;
    }
    assert!(stick.with(|world| world.join(Device::plug(PLUG))));
    joining.wait_for("switch.plug")?;
    drop(joining);
    let known = does(folder, &["zigbee", "devices"])?;
    for id in ids {
        assert!(known.contains(id), "{known}");
    }
    assert!(!known.contains("lock.shaker"), "{known}");
    // Two of them are open. Somebody presses the button of the plug.
    let state = |lock: &captured::Captured| {
        stick.with(|world| {
            let device = world.device(lock.device.address);
            device.value(lock.endpoint, 0x101, 0).map(<[u8]>::to_vec)
        })
    };
    stick.with(|world| world.act(PLUG, |plug| plug.set(1, ON_OFF, 0, &[1])));
    is_so("the plug is off again", || Ok(!plug_is_on(&stick))).await?;
    for lock in locks.iter().filter(|lock| lock.state.is_some()) {
        assert_eq!(state(lock), Some(vec![1]), "{}", lock.file);
    }
    home.stop().await?;
    Ok(())
}
