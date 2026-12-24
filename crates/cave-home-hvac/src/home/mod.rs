// SPDX-License-Identifier: Apache-2.0
//! The heat pump of the house in the home.
//!
//! It shows what the heat pump does and what it needs, sets how warm the rooms
//! and the hot water are to be, and gives an automation a way to put more heat
//! into the house while the sun shines. There are two ways to it:
//!
//! - **Without the maker**: a box at the heat pump reads it and says what it
//!   finds to the broker inside the hub. [`Open3e`] is the ready table for a
//!   Vitocal of Viessmann's E3 generation behind `Open3E`; any other box is
//!   described by a [`Table`] in the settings.
//! - **By way of the maker**: the API of Viessmann Climate Solutions
//!   ([`MakerSettings`]). With that, data of the heat pump goes to the maker
//!   over the internet: what it does, what somebody sets, and when the home
//!   asks. So it does nothing until somebody has agreed.
//!
//! ```no_run
//! use cave_home_hub::{Home, HomeConfig};
//! use cave_home_hvac::home::{BridgeConfig, HeatPumpConfig, HeatPumps, Open3e};
//! use cave_home_mqtt::broker::auth::Authenticator;
//! use cave_home_mqtt::broker::{Broker, BrokerConfig};
//! use cave_home_mqtt::runtime::Server;
//!
//! # async fn run() -> Result<(), Box<dyn std::error::Error>> {
//! let server = Server::new(Broker::new(BrokerConfig::default(), Authenticator::default()));
//! let home = Home::start(HomeConfig { data_dir: "/var/lib/cave-home".into() })?;
//! let config = HeatPumpConfig {
//!     bridge: Some(BridgeConfig {
//!         client: server.local_client("heat-pumps").await?,
//!         heat_pumps: vec![Open3e::default().table()],
//!     }),
//!     ..HeatPumpConfig::new("/var/lib/cave-home")
//! };
//! let heat_pumps = HeatPumps::start(config, &home).await?;
//! // … `climate.heat_pump_heating` is in `home.states()` when it has said
//! // something.
//! heat_pumps.stop().await;
//! home.stop().await?;
//! # Ok(())
//! # }
//! ```
//!
//! # What a person does, without the maker
//!
//! 1. Connect a small computer with a CAN adapter to the external CAN bus of the
//!    heat pump, and install `Open3E` there, as its own instructions say
//!    (<https://github.com/open3e/open3e>).
//! 2. Give it a sign-in at the broker of the hub, and start it with a name and a
//!    topic for commands:
//!    `open3e -c can0 -m <hub>:1883:open3e -muser <name>:<password> -l open3e/cmnd`.
//!    The home asks for each value by itself, so `-r` and `-t` are not needed.
//! 3. If it was started with other names (`-m`, `-l`, `-mfstr`), or the heat pump
//!    has another address on the bus, say so in [`Open3e`].
//!
//! # What a person does, with the maker
//!
//! 1. Make a client on the maker's page for developers, with the address for the
//!    way back that is in [`MakerSettings::redirect`], and put its id into the
//!    settings. A new client may take up to an hour until it works.
//! 2. Agree: `data_goes_to_the_maker`.
//! 3. Sign in once. [`SignIn::begin`] gives the address of a page to open in any
//!    browser. After that the browser goes to the address for the way back:
//!    [`SignIn::listen`] takes it there if that is an address of the hub, or the
//!    person copies it for [`SignIn::finish`], also if no page is shown.
//!
//! ```no_run
//! use cave_home_hvac::home::{MakerSettings, SignIn};
//!
//! # async fn run(copied: &str) -> Result<(), Box<dyn std::error::Error>> {
//! let mut maker = MakerSettings::new("the id of the client");
//! maker.data_goes_to_the_maker = true;
//! let sign_in = SignIn::begin(&maker, "/var/lib/cave-home".as_ref())?;
//! println!("open {}", sign_in.address());
//! sign_in.finish(copied).await?;
//! # Ok(())
//! # }
//! ```
//!
//! The sign-in is kept in a file for the owner only and renewed by itself. The
//! home never sees the password. When the maker ends it, the log says so, the
//! heat pump is `unavailable`, and somebody signs in again; the adapter need not
//! be started again for that.
//!
//! Who does not agree any more signs out with [`MakerSettings::sign_out`], and switches
//! `data_goes_to_the_maker` off. From then on nothing is asked. The client on the
//! maker's page is removed there.
//!
//! # What the home gets
//!
//! As in Home Assistant (`components/vicare`, in the release that
//! `parity.manifest.toml` names), with names in
//! the words of a household. The platform is `heat_pump`.
//!
//! | | |
//! |---|---|
//! | `climate` for each heating circuit | current and wanted temperature, `off`, `auto`, `heat`, `cool` as the device has them, the presets `comfort`, `eco`, `home`, `sleep` where they can be chosen, `hvac_action` with `defrosting`, and the heating curve |
//! | hot water | its temperature, a `number` for the target, buttons for "now" and its end, whether it is being heated |
//! | `sensor` | outside, supply and return temperature, electricity and heat now, today and this year, heat from each unit of electricity, starts, hours and speed of the compressor, how much quieter it is |
//! | `binary_sensor` | compressor, defrosting, and faults with the class `problem` and their codes in `errors` |
//! | `switch` | quiet times where they can be set, and extra heat |
//!
//! A thing that the device does not have is not in the home. One that it says
//! nothing about any more is `unavailable` until it does. Without a thermometer
//! in the rooms a circuit shows the temperature of its water, as Home Assistant
//! does. A circuit that the heat pump could have and the house does not is not in
//! the home.
//!
//! A circuit that is switched on again goes on as it was before, with cooling or
//! without. If the hub has not seen it on since its start, it heats. One that
//! only cooled goes on with that for a week, and heats after that. Otherwise it
//! cools only if somebody says so.
//!
//! # Extra heat
//!
//! `switch.<name>_extra_heat` raises the hot water, and the rooms if the
//! settings say so ([`ExtraHeat`]), for two hours, a day at most, and then goes back to what
//! was set before. The service says how much and how long:
//!
//! ```yaml
//! - action: heat_pump.extra_heat
//!   target:
//!     entity_id: switch.heat_pump_extra_heat
//!   data:
//!     duration: "01:30"
//!     hot_water: 55
//!     rooms_by: 1
//! ```
//!
//! - What was set before is in a file before anything is raised. After a restart
//!   or a power cut it goes on, or goes back at once if the time is over.
//! - What somebody has changed meanwhile stays as they have set it, also while
//!   the hub was off: nothing is set back before the heat pump has said how it is
//!   set, or has said nothing about it for five minutes.
//! - The way back is tried until the heat pump has taken it.
//! - A device that takes the wish of the electricity supply (`smart_grid` in a
//!   table: SG Ready) gets that instead, unless a call names degrees. The heat
//!   pump itself takes that wish by its two contacts and, as far as `Open3E`
//!   knows, not over the bus.
//!
//! # Commands
//!
//! The state changes when the device says so, and not before. A call is done
//! when the device has taken the command: a bridge is asked for the value until
//! it is the new one, and the maker says whether it has worked. If not, the call
//! is an error with a sentence that says why. A number is sent when it has
//! rested for two seconds, and nothing that is so already is sent at all. There
//! are five seconds from one command to the next, because the heat pump keeps
//! what it is told in a memory that wears out. For the same reason people and
//! rules together set it 27 times in an hour at most, and 90 times in a day
//! ([`MostWrites`]); after that a call is an error that says until when. Extra heat
//! and its way back have at most half of the whole, so that a day with many clouds
//! leaves room for people. The last tenth is for a circuit that is switched on
//! again or made warmer, and for water that was too cold for a shower. The way back from extra heat is always written.
//!
//! # The calls of the API
//!
//! The maker answers 1450 calls a day, and as users report 120 in ten minutes.
//! The home asks every 90 seconds, or less often with several heat pumps, and
//! never with the last tenth of the calls: they are for what people want. When
//! the maker says that there were too many, it is not asked again before the time
//! it names. When the home has used its share, what was said last goes on
//! counting, so that people can still set something; before something is set by an
//! answer that is older than a quarter of an hour, it looks once more. When it does not answer, the pauses grow from half a minute to half
//! an hour. What was said last counts for a quarter of an hour, or for three
//! looks if those are further apart.
//!
//! # When it ends
//!
//! When the broker or the home stops, or something goes wrong in the adapter, its
//! heat pumps are `unavailable`. The program hears of it with
//! [`HeatPumps::ended`] and can start it again.
//!
//! # What is not here
//!
//! `parity.manifest.toml` has the whole list. No real heat pump and no real
//! account has been connected yet.

mod bridge;
mod entities;
mod extra;
mod files;
mod looks;
mod maker;
mod open3e;
mod orders;
mod point;
mod pump;
mod services;
mod table;

pub use extra::{ExtraHeat, is_left_warmer};
pub use maker::{MakerPace, MakerSettings, NoMaker, Servers, SignIn, SignInError, SignedIn};
pub use open3e::Open3e;
pub use point::What;
pub use table::{Ask, CommandTo, Entry, Healthy, Online, Table, TableError};

use crate::Lang;
use bridge::Bridge;
use cave_home_hub::{Home, Refused};
use cave_home_mqtt::runtime::{LocalClient, LocalClientError};
use extra::Records;
use maker::Account;
use pump::Place;
use services::Services;
use std::collections::BTreeSet;
use std::io;
use std::path::PathBuf;
use std::time::Duration;
use thiserror::Error;
use tokio::sync::{mpsc, watch};
use tokio::task::JoinHandle;
use tokio::time::{Instant, sleep_until};

/// The target of the lines in the log.
const LOG: &str = "cave_home_hvac";

/// How many orders of the home wait while the adapter is busy. Whoever has
/// another one waits until there is room.
const WAITING_ORDERS: usize = 16;

/// The heat pumps of a home.
pub struct HeatPumpConfig {
    /// The data folder of the home, for the way back from extra heat and for
    /// the sign-in with the maker.
    pub data_dir: PathBuf,
    /// The language of the names an entity gets behind that of its device.
    pub language: Lang,
    /// Those that a bridge brings to the broker of the home.
    pub bridge: Option<BridgeConfig>,
    /// Those that their maker is asked about.
    pub maker: Option<MakerSettings>,
    pub extra_heat: ExtraHeat,
    pub most_writes: MostWrites,
    pub pace: Pace,
}

impl HeatPumpConfig {
    /// No heat pump yet, with files in `data_dir`.
    #[must_use]
    pub fn new(data_dir: impl Into<PathBuf>) -> Self {
        Self {
            data_dir: data_dir.into(),
            language: Lang::En,
            bridge: None,
            maker: None,
            extra_heat: ExtraHeat::default(),
            most_writes: MostWrites::default(),
            pace: Pace::default(),
        }
    }
}

/// How often a heat pump is set at most, by people and rules together.
///
/// It keeps what it is told in a memory that wears out, and a rule that goes back
/// and forth would do that in a short time. A tenth of it is kept for a circuit
/// that is switched on again or made warmer, and for hot water; extra heat has half
/// of it at most. The way back from extra heat is always written, and counts.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MostWrites {
    pub in_an_hour: u32,
    pub in_a_day: u32,
}

/// More than a household needs on a day on which it tries everything. The
/// makers do not say how much the memory bears.
impl Default for MostWrites {
    fn default() -> Self {
        Self {
            in_an_hour: 30,
            in_a_day: 100,
        }
    }
}

/// Heat pumps at the broker inside the hub.
pub struct BridgeConfig {
    /// A client of the broker, for the adapter alone.
    pub client: LocalClient,
    pub heat_pumps: Vec<Table>,
}

/// How long the adapter waits for what.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Pace {
    /// How long a number rests before it is sent: a finger may still be on the
    /// slider.
    pub rest: Duration,
    /// It is sent after this in any case.
    pub longest_rest: Duration,
    /// From one command to the next. The heat pump keeps what it is told in a
    /// memory that wears out.
    pub between_writes: Duration,
    /// How long a bridge may take to say that a command is done.
    pub answer: Duration,
    /// How often it is asked meanwhile.
    pub ask_again: Duration,
    /// Before the second try of something that has failed. Each pause is twice
    /// as long as the one before.
    pub first_pause: Duration,
    /// No pause is longer.
    pub longest_pause: Duration,
    /// How long a heat pump that is back may take to say how it is set. Until then
    /// nothing is set back, because somebody may have changed it.
    pub first_words: Duration,
    /// How often the clock is looked at while there is extra heat. Somebody may
    /// set it.
    pub look_at_clock: Duration,
    pub maker: MakerPace,
}

impl Default for Pace {
    fn default() -> Self {
        Self {
            rest: Duration::from_secs(2),
            longest_rest: Duration::from_secs(30),
            between_writes: Duration::from_secs(5),
            answer: Duration::from_secs(15),
            ask_again: Duration::from_secs(3),
            first_pause: Duration::from_secs(30),
            longest_pause: Duration::from_secs(30 * 60),
            first_words: Duration::from_secs(5 * 60),
            look_at_clock: Duration::from_secs(30),
            maker: MakerPace::default(),
        }
    }
}

impl Pace {
    fn next_pause(&self, pause: Duration) -> Duration {
        (pause * 2).min(self.longest_pause)
    }
}

/// Why the adapter has not started. The sentences are for the person at the
/// hub.
#[derive(Debug, Error)]
pub enum NotStarted {
    #[error("the table of a heat pump cannot be used: {0}")]
    Table(#[from] TableError),
    #[error("a topic in the table of a heat pump cannot be used ({0})")]
    Topic(LocalClientError),
    #[error(
        "the file `{}` cannot be read ({reason}) — it says how warm it was before the extra heat; \
         check your heat pump and delete the file",
        path.display()
    )]
    WayBack { path: PathBuf, reason: io::Error },
    #[error(
        "the extra heat in the settings is for a day at most, for rooms that are 5 degrees warmer \
         at most, and not for colder ones"
    )]
    ExtraHeat,
    #[error(transparent)]
    Maker(#[from] NoMaker),
    #[error("your home is not running: {0}")]
    Home(#[from] Refused),
}

/// The heat pumps of a home, from the start to the stop.
///
/// It is to be [stopped](Self::stop). One that is only dropped ends as well,
/// some time later.
pub struct HeatPumps {
    stop: watch::Sender<()>,
    running: Vec<JoinHandle<()>>,
    ended: watch::Receiver<bool>,
    services: Services,
}

/// Says that something has ended, however it did.
struct Ending(watch::Sender<bool>);

impl Drop for Ending {
    fn drop(&mut self) {
        self.0.send_replace(true);
        if std::thread::panicking() {
            tracing::error!(
                target: LOG,
                "your home does not look after the heat pump any more, by a mistake of its own — \
                 start your home again, and tell us"
            );
        }
    }
}

impl HeatPumps {
    /// Look after the heat pumps in `config` and keep `home` up to date until
    /// it is stopped. It does not wait for them: they are in the home when they
    /// have said something.
    ///
    /// It runs on the tokio runtime this is called on.
    ///
    /// # Errors
    /// Something in `config` cannot be used, or the home or the broker has been
    /// stopped already.
    pub async fn start(config: HeatPumpConfig, home: &Home) -> Result<Self, NotStarted> {
        if !config.extra_heat.is_sensible() {
            return Err(NotStarted::ExtraHeat);
        }
        let path = config.data_dir.join(extra::FILE_NAME);
        let records =
            Records::open(path.clone()).map_err(|reason| NotStarted::WayBack { path, reason })?;
        let place = |orders| Place {
            home: home.clone(),
            language: config.language,
            pace: config.pace,
            usual: config.extra_heat,
            most_writes: config.most_writes,
            records: records.clone(),
            orders,
        };
        let (stop, stopped) = watch::channel(());
        let (ending, ended) = watch::channel(false);
        let mut running = Vec::new();
        let mut ways = Vec::new();
        if let Some(BridgeConfig { client, heat_pumps }) = config.bridge {
            let mut ids = BTreeSet::new();
            for table in &heat_pumps {
                table.check()?;
                if !ids.insert(table.id.clone()) {
                    return Err(TableError::TwoWithOneId(table.id.clone()).into());
                }
            }
            let (orders, waiting) = mpsc::channel(WAITING_ORDERS);
            let bridge = Bridge::listen(client, heat_pumps, &place(orders.clone()))
                .await
                .map_err(NotStarted::Topic)?;
            let (stopped, ending) = (stopped.clone(), Ending(ending.clone()));
            running.push(tokio::spawn(async move {
                let _ending = ending;
                bridge.run(waiting, stopped).await;
            }));
            ways.push((Some(ids), orders));
        }
        if let Some(maker) = &config.maker {
            let (orders, waiting) = mpsc::channel(WAITING_ORDERS);
            let others = ways.iter().flat_map(|(ids, _)| ids.iter().flatten());
            let others = others.cloned().collect();
            let place = place(orders.clone());
            let account = Account::new(maker, &config.data_dir, place, others)?;
            let ending = Ending(ending);
            running.push(tokio::spawn(async move {
                let _ending = ending;
                account.run(waiting, stopped).await;
            }));
            ways.push((None, orders));
        }
        let services = Services::offer(home, ways)?;
        Ok(Self {
            stop,
            running,
            ended,
            services,
        })
    }

    /// Wait until a part of it has ended by itself: the broker or the home has
    /// been stopped, or something has gone wrong in it. The heat pumps of that
    /// part are not available from then on. It is to be [stopped](Self::stop)
    /// then, and can be started again. For ever, if there is nothing to look
    /// after.
    pub async fn ended(&self) {
        let mut ended = self.ended.clone();
        if ended.wait_for(|ended| *ended).await.is_err() {
            std::future::pending::<()>().await;
        }
    }

    /// Stop looking after the heat pumps, and wait until nothing of it runs any
    /// more. They stay in the home and are not available. Extra heat that is
    /// not over goes on, and ends when the adapter runs again.
    pub async fn stop(self) {
        let Self {
            stop,
            running,
            services,
            ended: _,
        } = self;
        drop(services);
        // Nobody hears it if all have ended already.
        let _ = stop.send(());
        for task in running {
            // If something went wrong in it, the log says so already.
            let _ = task.await;
        }
    }
}

/// Wait until `moment`, for ever if there is none.
async fn until(moment: Option<Instant>) {
    match moment {
        Some(moment) => sleep_until(moment).await,
        None => std::future::pending().await,
    }
}
