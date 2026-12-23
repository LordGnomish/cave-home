// SPDX-License-Identifier: Apache-2.0
//! The program is killed while forty devices publish.
//!
//! The program is this one, started again with a folder in its environment
//! ([`the_program_that_is_killed`]).

use super::device::{Device, QOS_1, Version};
use super::{Home, QUICK, Scratch, TestError, TestResult, within};
use cave_home_mqtt::storage::{Folder, Storage, StorageError};
use std::fs;
use std::io::{BufRead, BufReader};
use std::net::SocketAddr;
use std::process::{Child, Command, Stdio};
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::{Duration, Instant};
use tokio::task::JoinSet;

const FOLDER: &str = "CAVE_HOME_TEST_FOLDER";
const DEVICES: usize = 40;

/// What the server says before its address.
const HERE: &str = "listening on ";

/// The first header byte of a PUBLISH at `QoS` 1 with RETAIN 1.
const RETAINED: u8 = QOS_1 | 1;

/// Without the folder this is no test. With it, it is a server until it is
/// killed.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_program_that_is_killed() -> TestResult {
    let Some(folder) = std::env::var_os(FOLDER) else {
        return Ok(());
    };
    let home = Home::on(Folder::at(folder), QUICK).await?;
    println!("{HERE}{}", home.address);
    home.serving.await??;
    Ok(())
}

/// The server as a program of its own. It does not outlive the test.
struct Program(Child);

impl Program {
    fn start(scratch: &Scratch) -> TestResult<(Self, SocketAddr)> {
        let mut command = Command::new(std::env::current_exe()?);
        command
            .args([
                "--exact",
                "killed::the_program_that_is_killed",
                "--nocapture",
            ])
            .env(FOLDER, &scratch.0)
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        let mut program = Self(command.spawn()?);
        let out = program.0.stdout.take().ok_or("no output")?;
        for line in BufReader::new(out).lines() {
            let line = line?;
            if let Some((_, address)) = line.split_once(HERE) {
                return Ok((program, address.trim().parse()?));
            }
        }
        Err("the program has ended".into())
    }
}

impl Drop for Program {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// One device publishes numbers, one after the other as they are acknowledged,
/// until the program is gone. The last one that was is in `acknowledged`.
async fn publish(
    address: SocketAddr,
    number: usize,
    first: u32,
    acknowledged: Arc<Vec<AtomicU32>>,
) -> TestResult {
    let version = [Version::V5, Version::V311][number % 2];
    let client_id = format!("device-{number}");
    let mut device = Device::connect(address, version, &client_id, first > 0).await?;
    for value in first + 1.. {
        let topic = format!("state/{number}");
        let message = version.publish(RETAINED, &topic, Some(1), value.to_string().as_bytes());
        if device.send(&message).await.is_err() {
            break;
        }
        // Whatever comes instead of an acknowledgement is the end.
        let Ok(Some(_)) = device.next().await else {
            break;
        };
        acknowledged[number].store(value, Ordering::SeqCst);
    }
    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_program_that_is_killed_has_what_it_saved() -> TestResult {
    let scratch = Scratch::new();
    let acknowledged: Arc<Vec<_>> = Arc::new((0..DEVICES).map(|_| AtomicU32::new(0)).collect());
    let values = || -> Vec<u32> {
        let values = acknowledged.iter();
        values.map(|value| value.load(Ordering::SeqCst)).collect()
    };
    // Five times in a row, at different moments.
    for round in 0..5_u64 {
        let (program, address) = Program::start(&scratch)?;
        let mut devices = JoinSet::new();
        for (number, first) in values().into_iter().enumerate() {
            devices.spawn(publish(address, number, first, acknowledged.clone()));
        }
        // Everybody has been there for a while: what has been acknowledged now
        // is to be on disk a moment later.
        let start = Instant::now();
        let before = values();
        while values()
            .iter()
            .zip(&before)
            .any(|(now, before)| now <= before)
        {
            if start.elapsed() > super::WAIT {
                return Err("the devices are not served".into());
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        let long_ago = values();
        // It has the folder for itself, and nobody has it when it is gone.
        let second = super::open_server().with_storage(Folder::at(&scratch.0));
        let Err(StorageError::InUse { by, .. }) = second else {
            return Err("two programs have one folder".into());
        };
        assert_eq!(by, Some(program.0.id()));
        // It is on disk before long, and nobody has told it to stop.
        while on_disk(&scratch)?
            .iter()
            .zip(&long_ago)
            .any(|(on_disk, long_ago)| on_disk < long_ago)
        {
            if start.elapsed() > super::WAIT {
                return Err("it is not saved".into());
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        tokio::time::sleep(Duration::from_millis(7 * round)).await;
        drop(program);
        while let Some(device) = within("the end of a device", devices.join_next()).await? {
            device??;
        }

        let last = values();
        let kept = kept(&scratch).await?;
        for (number, value) in kept.into_iter().enumerate() {
            // One more may have come that nobody was told of any more.
            let expected = long_ago[number]..=last[number] + 1;
            assert!(expected.contains(&value), "{number}: {value} {expected:?}");
        }
    }
    Ok(())
}

/// What the file has of each device while the server writes to it.
fn on_disk(scratch: &Scratch) -> TestResult<Vec<u32>> {
    let copy = Scratch::new();
    fs::create_dir_all(&copy.0)?;
    fs::copy(scratch.0.join("messages"), copy.0.join("messages"))?;
    let (_, kept, _) = Storage::open(Folder::at(&copy.0))?;
    let mut values = vec![0; DEVICES];
    for (topic, message) in kept.retained {
        let number: usize = topic.trim_start_matches("state/").parse()?;
        values[number] = std::str::from_utf8(&message.message.payload)?.parse()?;
    }
    Ok(values)
}

/// What the devices have said last, as a server says that is started on the same
/// folder. All of their sessions are there as well.
async fn kept(scratch: &Scratch) -> Result<Vec<u32>, TestError> {
    let home = Home::on(Folder::at(&scratch.0), QUICK).await?;
    let mut client = home.server.local_client("panel").await?;
    client.subscribe("state/+").await?;
    let mut kept = vec![0; DEVICES];
    for _ in 0..DEVICES {
        let message = within("a retained message", client.next()).await?;
        let message = message.ok_or("no message")?;
        let number: usize = message.topic.trim_start_matches("state/").parse()?;
        kept[number] = std::str::from_utf8(&message.payload)?.parse()?;
    }
    for number in 0..DEVICES {
        let client_id = format!("device-{number}");
        home.device(Version::V311, &client_id, true)
            .await?
            .lost()
            .await?;
    }
    home.stop().await?;
    Ok(kept)
}
