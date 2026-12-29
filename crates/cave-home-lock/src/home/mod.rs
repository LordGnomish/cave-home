// SPDX-License-Identifier: Apache-2.0
//! The front door in the running home: locks and Openers of Nuki (ADR-016,
//! ADR-035).
//!
//! ```no_run
//! use cave_home_hub::{Home, HomeConfig};
//! use cave_home_lock::home::{BRIDGE_PORT, BridgeConfig, Nuki, NukiConfig, Token};
//! use cave_home_mqtt::runtime::Server;
//!
//! # async fn run(server: Server, code: String) -> Result<(), Box<dyn std::error::Error>> {
//! let home = Home::start(HomeConfig { data_dir: "/var/lib/cave-home".into() })?;
//! let config = NukiConfig {
//!     // For locks that are connected to the home themselves:
//!     broker: Some(server.local_client("nuki").await?),
//!     // For locks behind a bridge, with the access code from the Nuki app:
//!     bridges: vec![BridgeConfig {
//!         host: "nuki-bridge.home.arpa".to_owned(),
//!         port: BRIDGE_PORT,
//!         token: Token::new(code),
//!     }],
//!     listen: Some("0.0.0.0:8124".parse()?),
//!     ..NukiConfig::default()
//! };
//! let locks = Nuki::start(config, &home).await?;
//! // … the locks are in `home.states()` a moment later. From then on:
//! let data = serde_json::json!({ "entity_id": "lock.front_door" });
//! home.services().call("lock", "lock", Some(data), None, false).await?;
//! // Who relies on something stops before it.
//! locks.stop().await;
//! home.stop().await?;
//! # Ok(())
//! # }
//! ```
//!
//! # What a person does at the lock
//!
//! **A lock with Wi-Fi or Thread** (Smart Lock 3.0 Pro, all of the 4th
//! generation, Ultra, Pro and Go of the 5th) connects to the home itself. In the
//! Nuki app, in the settings of the lock under *Features & Configuration*,
//! *MQTT*:
//!
//! 1. Switch it on, and enter the address of the hub, and the name and the
//!    password of the devices of the home. They are in `device-sign-in.txt` in
//!    the data folder.
//! 2. Leave *Allow locking* on. Without it the lock only says how it is.
//! 3. Switch *Home Assistant discovery* off. This adapter does not need it, and
//!    a home that has an adapter for that as well would show the lock twice.
//!
//! The lock looks for the home at port 1883, and only in the network of the home.
//! What it says is not encrypted; Nuki has no way to change that.
//!
//! **A lock with a bridge**: in the Nuki app, in the settings of the bridge,
//! switch on that other programs may use it (*HTTP API*), and copy its address and
//! its access code (*token*). The home does not look for bridges: the only way
//! that Nuki describes for that asks a server on the internet.
//!
//! # What the home gets
//!
//! | entity | unique id | when |
//! |---|---|---|
//! | `lock` | the number of the lock, in hexadecimal: `2B00F1C4` | always |
//! | `binary_sensor`, `door` | `…_doorsensor` | there is a sensor at the door |
//! | `sensor`, `battery`, in percent | `…_battery_level` | the lock says so |
//! | `binary_sensor`, `battery`: change it | `…_battery_critical` | the lock says so |
//! | `binary_sensor`, `battery_charging` | `…_battery_charging` | the lock says so |
//! | `binary_sensor`, `battery` of the door sensor | `…_doorsensor_battery_critical` | the lock is connected itself, and has a sensor |
//! | `binary_sensor`, `battery` of the keypad | `…_keypad_battery_critical` | from the first time on that it is low: a lock without a keypad says that it is fine |
//! | `event`, `doorbell` | `…_ring` | it is an Opener |
//!
//! They are those of Home Assistant (`components/nuki`), and the lock
//! and the door are called like the lock. What differs: a lock that is stuck is
//! `jammed` and not unavailable; one that does not know itself how it is, because
//! it is not calibrated say, is `unknown`; the bell is an `event`, and the event
//! `nuki_event` comes with it as there.
//!
//! The lock has the attributes `supported_features`, and `code_format` if the
//! household has chosen a code. While it is known who has moved the bolt last,
//! there are also:
//!
//! | attribute | |
//! |---|---|
//! | `changed_by` | the name of the person, if [`NukiConfig::people`] has it, or how it was done: "Code at the keypad" |
//! | `last_action` | `lock`, `unlock`, `unlatch`, `lock_n_go`, … |
//! | `last_action_by` | `app`, `auto_unlock`, `keypad`, `fingerprint`, `keypad_button`, `fob`, `button`, `auto_lock`, `schedule`, `matter`, `home`, `program` |
//! | `last_action_user`, `last_action_code` | the numbers that the lock has for the person and for the code |
//!
//! A key, or a hand at the knob, moves the bolt without a word about who it was.
//! These attributes are gone then: whoever is named has done what the state
//! shows. A bridge does not say who it was either, so behind one only this home
//! itself is named.
//!
//! An Opener is `unlocked` while a ring opens the door, for the next one or for
//! everybody (`continuous_mode`).
//! A ring that is over when the home hears of it is no event: the bridge says
//! whether somebody rings just now, and where nobody says so a ring counts for a
//! minute.
//!
//! # What is not known is not said
//!
//! - Only the lock says how it is. A command changes nothing in the home until the
//!   lock has said what it has done.
//! - A lock that is gone is `unavailable`, never `locked`. One that has come back
//!   is `unknown` until it has said how it is: what the broker has kept from
//!   before does not count. When it connects again it often says no more than
//!   that it is there. What it is, the home knows from before.
//! - A lock that is `unknown` and answers that it has locked, or unlocked, is
//!   that. It tells of no state when nothing had to move.
//! - A bridge remembers the last state of a lock for ever. So a lock behind one
//!   counts as there only while there are signs of it. When there has been none
//!   for [`Pace::silence`], the lock itself is asked, and one that does not answer
//!   is `unavailable`. So are all of them when the bridge has not answered for
//!   [`Pace::trust`].
//! - When a bridge calls, what it says is not read: the call is the reason to ask
//!   it. So it does not matter who calls, nor in which order.
//!
//! # Commands
//!
//! `lock.lock`, `lock.unlock` and `lock.open` of the home, and for as long as the
//! adapter runs, as in Home Assistant:
//!
//! | service | takes, next to `entity_id` |
//! |---|---|
//! | `nuki.lock_n_go`: unlock, wait and lock | `unlatch`: pull the latch as well |
//! | `nuki.set_continuous_mode`, for an Opener | `enable` |
//!
//! - A call returns when the lock has said what has become of the command. If it
//!   was not done, or if nobody knows, the call is an error that says so.
//! - A command goes before everything that a bridge is only asked by the way.
//! - A lock does one thing at a time, so the next command waits. One that could
//!   not go out within [`Pace::fresh`] is not carried out any more.
//! - To a lock with a connection of its own a command goes at `QoS` 0, and says how
//!   much is left of [`Pace::fresh`]. Nuki recommends the same ten seconds, and `QoS`
//!   2 for them. There a command that the lock has not acknowledged comes again on
//!   its next connection, however late (MQTT 3.1.1 §4.4). At 0 it arrives once or not
//!   at all, and the broker keeps none for a lock that is not connected. One that is
//!   on its way when the connection stalls is given up after about twenty seconds,
//!   together with the connection. That is before whoever has asked is told that
//!   nobody knows whether it was done ([`Pace::action`]).
//! - A lock does not say which command it answers. If one comes after
//!   [`Pace::action`] is over, it is taken for that of the next command, if there
//!   is one. It says nothing about the state then.
//!
//! # A code of the household
//!
//! With [`Unlocking::WithCode`] everything that lets somebody in needs that code:
//! unlocking, opening, lock 'n' go, and an Opener that is to open. Rules give it
//! in the field `code`. Locking needs none. After five wrong ones in a row no
//! code is taken for [`Pace::wrong_codes`]. With [`Unlocking::Never`] a door can
//! be locked from the home, and not unlocked.
//!
//! # A lock that is reached in two ways
//!
//! It is in the home once. Its own connection goes first, and while it has none, a
//! bridge that reaches it speaks for it.
//!
//! # What is not here
//!
//! The access code for a bridge is copied by hand (`/auth` is not used). The
//! button of a lock and a fob that are set to do nothing are not events. The rest
//! is in `parity.manifest.toml`, and `SOURCES.md` lists what this was made from.

mod bell;
mod board;
mod bridge;
mod broker;
mod codes;
mod orders;
mod services;
mod story;
mod things;
mod words;

pub use bridge::Token;
pub use orders::Unlocking;

use crate::Lang;
use board::Board;
use bridge::{Bridge, Calls, listener};
use cave_home_hub::service::ServiceHandle;
use cave_home_hub::{Home, Refused};
use cave_home_mqtt::runtime::LocalClient;
use orders::Guard;
use parking_lot::Mutex;
use std::collections::BTreeMap;
use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;
use things::Looks;
use tokio::net::TcpListener;
use tokio::sync::{Notify, watch};
use tokio::task::JoinHandle;

/// Where the log lines of the adapter come from.
const LOG: &str = "cave_home_lock";

/// How many locks and Openers a home can have. There is a limit because nothing
/// else sets one: whatever is connected to the home can say that it is a lock.
pub const MAX_DEVICES: usize = 32;

/// The port of a bridge, unless somebody has changed it in the Nuki app.
pub const BRIDGE_PORT: u16 = 8080;

/// The settings of the adapter. Without any it does nothing.
#[derive(Default)]
pub struct NukiConfig {
    /// A client of the broker of the home, for the locks that are connected to it
    /// themselves.
    pub broker: Option<LocalClient>,
    /// The bridges in the network of the home.
    pub bridges: Vec<BridgeConfig>,
    /// Where this computer listens to the calls of the bridges. The bridges call
    /// the address at which they see this computer. Without it, a change is seen
    /// when the bridge is asked the next time ([`Pace::poll`]).
    pub listen: Option<SocketAddr>,
    /// Who may unlock a door from the home. Everybody may lock it.
    pub unlocking: Unlocking,
    /// The names of people, by the number a lock has for each of them. The number
    /// is in the attribute `last_action_user`.
    pub people: BTreeMap<u32, String>,
    /// The language of the names an entity gets behind that of its lock.
    pub language: Lang,
    pub pace: Pace,
}

/// A bridge in the network of the home.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BridgeConfig {
    /// Its address, or its name in the network.
    pub host: String,
    pub port: u16,
    pub token: Token,
}

/// How long the adapter waits for what.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Pace {
    /// How long after somebody has asked for it a command counts: it may still go
    /// out, and still be handed to the lock. Nuki recommends these ten seconds for
    /// its locks.
    pub fresh: Duration,
    /// For a lock to say that it has done something.
    pub action: Duration,
    /// For a bridge to answer another question.
    pub answer: Duration,
    /// From one question to the next for a bridge that says nothing by itself.
    pub poll: Duration,
    /// How long the last answer of a bridge counts if no other one comes.
    pub trust: Duration,
    /// How long a lock behind a bridge counts as there without a sign of it. Then
    /// it is asked itself.
    pub silence: Duration,
    /// Before the second try with a bridge that does not answer. Each pause is
    /// twice as long as the one before.
    pub first_pause: Duration,
    /// No pause is longer.
    pub longest_pause: Duration,
    /// Before the next try with a bridge that does not accept this home.
    pub refused: Duration,
    /// How often the adapter looks whether a bridge still calls this home.
    pub calls: Duration,
    /// How long no code is taken after five wrong ones in a row.
    pub wrong_codes: Duration,
}

impl Default for Pace {
    fn default() -> Self {
        Self {
            fresh: Duration::from_secs(10),
            action: Duration::from_secs(30),
            answer: Duration::from_secs(5),
            poll: Duration::from_secs(30),
            trust: Duration::from_secs(90),
            silence: Duration::from_secs(5 * 60),
            first_pause: Duration::from_secs(5),
            longest_pause: Duration::from_secs(60),
            refused: Duration::from_secs(5 * 60),
            calls: Duration::from_secs(60 * 60),
            wrong_codes: Duration::from_secs(5 * 60),
        }
    }
}

impl Pace {
    /// The pause that comes after `pause`.
    fn after(&self, pause: Duration) -> Duration {
        (pause * 2).min(self.longest_pause)
    }
}

/// The locks of a home, from the start to the stop.
///
/// It is to be [stopped](Self::stop). One that is only dropped ends as well,
/// some time later.
#[derive(Debug)]
pub struct Nuki {
    stop: watch::Sender<()>,
    /// One task for the locks on the broker, one for each bridge, and one for
    /// the calls of the bridges.
    running: Vec<JoinHandle<()>>,
    /// Not among what they share: the home has them for as long as these live.
    services: [ServiceHandle; 2],
}

impl Nuki {
    /// Look after the locks in `config` and keep `home` up to date until it is
    /// stopped. It does not wait for them: a lock that is away comes into the
    /// home when it is back.
    ///
    /// It runs on the tokio runtime this is called on.
    ///
    /// # Errors
    /// [`Refused::Stopped`]: the home has stopped already.
    pub async fn start(config: NukiConfig, home: &Home) -> Result<Self, Refused> {
        let NukiConfig {
            broker,
            bridges,
            listen,
            unlocking,
            people,
            language,
            pace,
        } = config;
        let guard = Arc::new(Guard::new(&unlocking, pace.wrong_codes));
        let looks = Looks {
            language,
            people,
            needs_code: guard.needs_code(),
        };
        let board = Arc::new(Mutex::new(Board::new(home.clone(), looks, guard)));
        let services = services::offer(home, &board)?;
        let (stop, stopped) = watch::channel(());
        let mut running = Vec::new();
        if let Some(client) = broker {
            // It fails if the broker has ended, and then the task ends as well.
            let _ = broker::subscribe(&client).await;
            let task = broker::run(client, board.clone(), pace, stopped.clone());
            running.push(tokio::spawn(task));
        }
        let listener = match listen.filter(|_| !bridges.is_empty()) {
            Some(address) => listen_at(address).await,
            None => None,
        };
        let calls = listener.as_ref().map(|(_, address)| Calls {
            port: address.port(),
        });
        let mut bells = listener::Bells::new();
        for (number, bridge) in bridges.into_iter().enumerate() {
            let (bridge, orders) = Bridge::new(number, bridge, pace, board.clone(), calls);
            let bell = Arc::<Notify>::default();
            bells.insert(bridge.key().to_owned(), bell.clone());
            running.push(tokio::spawn(bridge.run(orders, bell, stopped.clone())));
        }
        if let Some((listener, _)) = listener {
            let calls = listener::run(listener, Arc::new(bells), stopped);
            running.push(tokio::spawn(calls));
        }
        Ok(Self {
            stop,
            running,
            services,
        })
    }

    /// Stop looking after the locks, and wait until nothing of it runs any more.
    /// They stay in the home and are not available.
    ///
    /// If the home has been stopped before, it has ended by itself or ends now.
    pub async fn stop(self) {
        let Self {
            stop,
            running,
            services,
        } = self;
        drop(services);
        // Nobody hears it if all have ended already.
        let _ = stop.send(());
        for task in running {
            if let Err(error) = task.await {
                tracing::error!(
                    target: LOG,
                    "a part of the locks has ended: {error} — start your home again"
                );
            }
        }
    }
}

/// Listen at `address`. If that cannot be, the locks work without it.
async fn listen_at(address: SocketAddr) -> Option<(TcpListener, SocketAddr)> {
    match listener::open(address).await {
        Ok(listening) => Some(listening),
        Err(error) => {
            tracing::warn!(
                target: LOG,
                "the bridge of your locks cannot call your home, because `{address}` cannot be \
                 used ({error}) — changes show up a little later"
            );
            None
        }
    }
}

#[cfg(test)]
mod tests {
    use super::Pace;

    #[test]
    fn a_pause_is_twice_as_long_as_the_one_before_and_never_too_long() {
        let pace = Pace::default();
        let mut pause = pace.first_pause;
        let mut pauses = Vec::new();
        for _ in 0..6 {
            pauses.push(pause.as_secs());
            pause = pace.after(pause);
        }
        assert_eq!(pauses, [5, 10, 20, 40, 60, 60]);
    }
}
