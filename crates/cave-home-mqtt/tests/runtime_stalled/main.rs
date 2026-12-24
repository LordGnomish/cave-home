// SPDX-License-Identifier: Apache-2.0
//! Connections that stall: a device is out of reach for a while, or reads
//! nothing, and says nothing about it. Compiled only with `--features runtime`.
//!
//! What a broker has written is the system's, which tries again until the device
//! has acknowledged it (tcp(7)). So "unlock" could arrive long after somebody
//! has wanted it, and the door would open when nobody stands in front of it any
//! more.
//!
//! How long a server goes on trying is up to it. 3.1.1 §3.1.2.10 lets it
//! disconnect a client that does not respond at any time, whatever its Keep
//! Alive, and 5.0 §3.1.2.10 leaves it reasons of its own as well.
//!
//! The devices here stall for real, on the loopback interface and without any
//! rights ([`Stall`]). "5.0" is the OASIS Standard "MQTT Version 5.0" (7 March
//! 2019), "3.1.1" the OASIS Standard "MQTT Version 3.1.1" (29 October 2014); the
//! packets are written out in bytes from their packet layouts.
#![cfg(all(feature = "runtime", target_os = "linux"))]

mod device;

use cave_home_mqtt::broker::auth::Authenticator;
use cave_home_mqtt::broker::{Broker, BrokerConfig};
use cave_home_mqtt::packet::QoS;
use cave_home_mqtt::runtime::{DEFAULT_DELIVERY_TIMEOUT, LocalClient, Server};
use device::{Device, KINDS, Kind, Listener, Listeners, STALLS, Stall, Version};
use futures_util::future::try_join_all;
use std::collections::BTreeSet;
use std::future::Future;
use std::time::Duration;
use tokio::time::{sleep, timeout};

type TestError = Box<dyn std::error::Error + Send + Sync>;
type TestResult = Result<(), TestError>;

/// Upper bound for any single step: a broker that does not answer fails the
/// test instead of hanging it.
const WAIT: Duration = Duration::from_secs(60);

/// Take `step`, or fail the test when it is not done within [`WAIT`].
async fn within<F: Future>(what: &str, step: F) -> Result<F::Output, TestError> {
    timeout(WAIT, step)
        .await
        .map_err(|_| format!("{what}: not within {} seconds", WAIT.as_secs()).into())
}

/// A server that anyone may use.
fn open() -> Server {
    let mut auth = Authenticator::default();
    auth.set_anonymous(true);
    auth.set_default_allow(true);
    Server::new(Broker::new(BrokerConfig::default(), auth))
}

/// What a device that does not read has before the order, in bytes: far more
/// than its socket takes, and far less than waits for a connection.
const PICTURE: usize = 256 * 1024;

/// The hub, and every kind of device in each way of stalling. Each has the
/// topics below its own name for itself.
struct Home {
    listeners: Listeners,
    hub: LocalClient,
    devices: Vec<Device>,
}

impl Home {
    async fn of(server: Server) -> Result<Self, TestError> {
        let hub = server.local_client("hub").await?;
        hub.subscribe("gone/+").await?;
        let listeners = Listeners::of(server).await?;
        let kinds = KINDS.into_iter();
        let kinds = kinds.flat_map(|kind| STALLS.map(|stall| (kind, stall)));
        let devices = kinds.map(|(kind, stall)| listeners.device(kind, stall));
        Ok(Self {
            devices: try_join_all(devices).await?,
            hub,
            listeners,
        })
    }

    /// Tell every device to open, those behind a picture that do not read.
    async fn unlock(&self) -> TestResult {
        for device in &self.devices {
            if device.stall == Stall::ReadsNothing {
                self.say(&device.name, "picture", "x".repeat(PICTURE))
                    .await?;
            }
            self.say(&device.name, "door", "unlock".to_owned()).await?;
        }
        Ok(())
    }

    async fn say(&self, name: &str, topic: &str, payload: String) -> TestResult {
        let publisher = self.hub.publisher();
        let topic = format!("{name}/{topic}");
        publisher.publish(&topic, payload, QoS::AtMostOnce).await?;
        Ok(())
    }

    /// Every device stalls, is told to open, and goes on after `stalled`. What
    /// each has heard by then or hears after that, without the pictures.
    async fn stalls_for(&mut self, stalled: Duration) -> Result<Vec<(String, String)>, TestError> {
        for device in &self.devices {
            device.stalls()?;
        }
        self.unlock().await?;
        sleep(stalled).await;
        for device in &self.devices {
            device.goes_on()?;
        }
        let heard = self.devices.iter_mut().map(Device::hears_to_the_end);
        let heard = try_join_all(heard).await?;
        let all = self.devices.iter().zip(heard);
        Ok(all
            .flat_map(|(device, heard)| heard.into_iter().map(|what| (device.name.clone(), what)))
            .collect())
    }
}

/// The home has gone on without them: nobody who was told in vain is taken for
/// present, and they can come back.
async fn the_home_knows_that_they_are_gone(home: &mut Home) -> TestResult {
    let mut gone = BTreeSet::new();
    while gone.len() < home.devices.len() {
        let will = within("the last will of a device", home.hub.next()).await?;
        gone.insert(will.ok_or("the hub has ended")?.topic);
    }
    for device in &home.devices {
        assert!(gone.contains(&format!("gone/{}", device.name)), "{gone:?}");
    }
    let Kind { listener, version } = KINDS[0];
    let mut back = home.listeners.connect(listener, version, "back").await?;
    back.is_served().await
}

/// With a server that nobody has told anything. The system tries for 20 seconds,
/// and needs a moment more to notice that they are over.
#[tokio::test]
async fn an_order_does_not_arrive_when_the_connection_goes_on_after_a_while() -> TestResult {
    let mut home = Home::of(open()).await?;
    let heard = home.stalls_for(Duration::from_secs(25)).await?;
    assert_eq!(heard, []);
    the_home_knows_that_they_are_gone(&mut home).await
}

/// Whoever is out of reach for a moment only has lost nothing.
#[tokio::test]
async fn an_order_arrives_when_the_connection_goes_on_soon() -> TestResult {
    let mut home = Home::of(open()).await?;
    let heard = home.stalls_for(Duration::from_secs(1)).await?;
    let devices = home.devices.iter();
    let all = devices.flat_map(|device| ["unlock", "served"].map(|what| (&*device.name, what)));
    let heard: Vec<(&str, &str)> = heard
        .iter()
        .map(|(name, what)| (&**name, &**what))
        .collect();
    assert_eq!(heard, all.collect::<Vec<_>>());
    Ok(())
}

#[test]
fn the_system_tries_for_20_seconds_unless_set() {
    assert_eq!(DEFAULT_DELIVERY_TIMEOUT, Duration::from_secs(20));
    let server = open();
    assert_eq!(server.delivery_timeout(), DEFAULT_DELIVERY_TIMEOUT);
    let server = server.with_delivery_timeout(Duration::from_secs(1));
    assert_eq!(server.delivery_timeout(), Duration::from_secs(1));
}

#[tokio::test]
async fn a_set_time_is_how_long_the_system_tries() -> TestResult {
    let server = open().with_delivery_timeout(Duration::from_secs(1));
    let mut home = Home::of(server).await?;
    let heard = home.stalls_for(Duration::from_secs(5)).await?;
    assert_eq!(heard, []);
    the_home_knows_that_they_are_gone(&mut home).await
}

/// The time counts only while something is on its way. How long a device may say
/// nothing is up to its Keep Alive, and these have named none.
#[tokio::test]
async fn a_connection_over_which_there_is_nothing_to_say_stays() -> TestResult {
    let server = open().with_delivery_timeout(Duration::from_millis(500));
    let mut home = Home::of(server).await?;
    sleep(Duration::from_secs(2)).await;
    for device in &mut home.devices {
        device.is_served().await?;
    }
    Ok(())
}

/// A message can say how long it is worth something (Message Expiry Interval, 5.0
/// §3.3.2.3.3). When that is over it is not sent any more (`[MQTT-3.3.2-5]`),
/// also to a device that is there and reads slowly: it stands behind a picture
/// here, for three seconds. One that is sent says how much is left
/// (`[MQTT-3.3.2-6]`), which a 3.1.1 device cannot be told.
#[tokio::test]
async fn an_order_that_waits_too_long_behind_something_else_is_left_out() -> TestResult {
    let mut home = Home::of(open()).await?;
    let remote = home.listeners.connect(Listener::Tcp, Version::V5, "remote");
    let mut remote = remote.await?;
    home.devices
        .retain(|device| device.stall == Stall::ReadsNothing);
    for device in &home.devices {
        home.say(&device.name, "picture", "x".repeat(PICTURE))
            .await?;
        for (lifetime, payload) in [(1, "unlock"), (3600, "warm")] {
            let topic = format!("{}/door", device.name);
            remote.says_for(lifetime, &topic, payload).await?;
        }
        remote.is_served().await?;
        home.say(&device.name, "door", "lock".to_owned()).await?;
    }
    sleep(Duration::from_secs(3)).await;
    for device in &mut home.devices {
        let heard = device.hears_to_the_end().await?;
        let warm = match device.version {
            Version::V5 => "warm for a while",
            Version::V311 => "warm",
        };
        assert_eq!(heard, [warm, "lock", "served"], "{}", device.name);
    }
    Ok(())
}
