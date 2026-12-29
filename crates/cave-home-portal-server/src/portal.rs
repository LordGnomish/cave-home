// SPDX-License-Identifier: Apache-2.0
//! The Portal from its start to its stop.

use crate::accept::Arrivals;
use crate::changes::Changes;
use crate::codes::Codes;
use crate::connection;
use crate::door::{Door, Peer};
use crate::energy::EnergySource;
use crate::entrance::Entrance;
use crate::error::PortalError;
use crate::greeting::{self, Greeted};
use crate::guests::{Guests, Room};
use crate::kept::{Kept, KeptFile};
use crate::limits::{LONGEST_ABSENCE, TIME_TO_FINISH};
use crate::origin::Origins;
use crate::refusal::Refusals;
use crate::register::Register;
use crate::sessions::Sessions;
use crate::settings::{DeviceAccess, HubAddress, Log, NewDevices, PortalConfig};
use crate::sign_in::SignIn;
use crate::site::Site;
use crate::socket;
use crate::streams::Streams;
use crate::words;
use cave_home_hub::{Event, Home, ListenerHandle};
use cave_home_sign_in::tries::{Rule, Tries};
use std::fmt;
use std::future::{Future, ready};
use std::io;
use std::sync::Arc;
use std::time::{Duration, SystemTime};
use tokio::net::TcpListener;
use tokio::sync::watch;
use tokio::task::{JoinHandle, JoinSet};
use tokio::time::{Instant, interval_at, timeout};

/// How often the Portal looks whether a session has come to its end, and
/// whether its file is still near what is true.
const EVERY_NOW_AND_THEN: Duration = Duration::from_secs(60 * 60);

/// What the home calls the event that a state is another one.
const STATE_CHANGED: &str = "state_changed";

/// A Portal that can start: its files are there, and nothing of it runs yet.
#[must_use = "the Portal has not been started"]
pub struct PreparedPortal {
    name: Option<String>,
    sign_in: SignIn,
    device_sign_in: DeviceAccess,
    log: Log,
    file: KeptFile,
    kept: Kept,
    entrance: Entrance,
    energy: Option<Arc<dyn EnergySource>>,
    new_devices: NewDevices,
}

/// The running Portal.
///
/// It is to be stopped, by [`run_until`](Self::run_until) or
/// [`stop`](Self::stop). One that is only dropped ends as well, a moment
/// later.
pub struct Portal {
    hub_address: HubAddress,
    stop: watch::Sender<bool>,
    serving: JoinHandle<io::Result<()>>,
}

impl PreparedPortal {
    /// See to the files of the Portal in the data folder. The first start
    /// makes up the sign-in for the people of the home. With a new one nobody
    /// is signed in.
    ///
    /// # Errors
    /// The Portal cannot start, for a reason that is a sentence for the person
    /// at the hub. A file that is there has not been changed.
    pub fn prepare(config: PortalConfig) -> Result<Self, PortalError> {
        let PortalConfig {
            data_dir,
            name,
            device_sign_in,
            log,
        } = config;
        let name = name.map(|name| name.trim().to_owned());
        let sign_in = SignIn::load_or_create(&data_dir)?;
        let (file, mut kept) = KeptFile::open(data_dir, log.clone())?;
        if sign_in.is_new() {
            kept.clear();
        }
        Ok(Self {
            name: name.filter(|name| !name.is_empty()),
            sign_in,
            device_sign_in,
            log,
            file,
            kept,
            entrance: Entrance::default(),
            energy: None,
            new_devices: NewDevices::default(),
        })
    }

    /// Have it be reached in this way. Without this it answers plain requests, under
    /// any name.
    pub fn with_entrance(self, entrance: Entrance) -> Self {
        Self { entrance, ..self }
    }

    /// Have its page about new devices show what this says. Without it the page says
    /// that nobody looks for any.
    pub fn with_new_devices(self, new_devices: NewDevices) -> Self {
        Self {
            new_devices,
            ..self
        }
    }

    /// Have a page about the energy of the home, as `energy` knows it.
    pub fn with_energy(self, energy: Arc<dyn EnergySource>) -> Self {
        let energy = Some(energy);
        Self { energy, ..self }
    }

    /// The sign-in for the people of the home: where its file is, and whether
    /// this start has made it.
    #[must_use]
    pub const fn sign_in(&self) -> &SignIn {
        &self.sign_in
    }

    /// Show `home` to everybody who connects to `listener` and signs in.
    ///
    /// # Panics
    /// Outside a runtime of tokio.
    #[must_use = "a Portal that nobody holds ends"]
    pub fn start(self, listener: TcpListener, home: Home) -> Portal {
        let (stop, stopping) = Ending::new();
        let show = self.show(home);
        let hub_address = show.site.hub_address.clone();
        let serving = tokio::spawn(show.serve(listener, stopping));
        Portal {
            hub_address,
            stop,
            serving,
        }
    }

    /// [`start`](Self::start) without the socket.
    pub(crate) fn show(self, home: Home) -> Show {
        let Self {
            name,
            sign_in,
            device_sign_in,
            log,
            file,
            kept,
            entrance,
            energy,
            new_devices,
        } = self;
        let streams = Arc::new(Streams::default());
        let changes = Arc::new(Changes::default());
        let told = (changes.clone(), streams.clone());
        let hear = Arc::new(move |event: &Event| {
            // In this order: a page that is told looks up since when it is so.
            told.0.hear(event);
            told.1.hear(event);
        });
        let listening = home.bus().async_listen_dyn(STATE_CHANGED, hear);
        changes.begin(&home.states().all(None));
        let sessions = Arc::new(Sessions::new(sign_in.password(), &kept));
        let register = Register::new(sessions.clone(), streams.clone(), file);
        Show {
            _listening: listening,
            site: Arc::new(Site {
                name,
                sessions,
                tries: tries_of_people(log.clone()),
                origins: Origins::new(log.clone()),
                refusals: Refusals::new(log.clone()),
                codes: Codes::default(),
                lists: tokio::sync::Mutex::default(),
                sign_in,
                hub_address: HubAddress::new(device_sign_in.address),
                device_name: device_sign_in.name,
                password_file: device_sign_in.password_file,
                new_devices,
                home,
                changes,
                streams,
                register: Arc::new(register),
                energy,
            }),
            entrance,
            log,
            today: Box::new(SystemTime::now),
        }
    }
}

impl Portal {
    /// What its page says about where the hub is. At first that is
    /// [`DeviceAccess::address`].
    #[must_use]
    pub fn hub_address(&self) -> HubAddress {
        self.hub_address.clone()
    }

    /// Run until `end` resolves or the listening socket cannot be used any
    /// more, and stop: no browser gets in, open pages lose their stream,
    /// requests that are being answered have a few seconds, and then every
    /// connection is closed. When this returns the port is free and nothing of
    /// the Portal runs any more.
    ///
    /// # Errors
    /// The listening socket could not be used, as a sentence for the person at
    /// the hub.
    pub async fn run_until<E>(self, end: E) -> io::Result<()>
    where
        E: Future<Output = ()>,
    {
        let Self {
            stop, mut serving, ..
        } = self;
        let ended_early = tokio::select! {
            () = end => None,
            ended = &mut serving => Some(ended),
        };
        let ended = if let Some(ended) = ended_early {
            ended
        } else {
            let _ = stop.send(true);
            serving.await
        };
        // A panic, or an error of the listening socket.
        ended
            .map_err(io::Error::other)
            .and_then(std::convert::identity)
            .map_err(|error| io::Error::new(error.kind(), words::page_is_gone(&error)))
    }

    /// Stop now, as [`run_until`](Self::run_until) does at its end.
    ///
    /// # Errors
    /// The listening socket could not be used some time before.
    pub async fn stop(self) -> io::Result<()> {
        self.run_until(ready(())).await
    }
}

impl fmt::Debug for PreparedPortal {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mut prepared = f.debug_struct("PreparedPortal");
        prepared.field("name", &self.name);
        prepared.field("sign_in", &self.sign_in);
        prepared.finish_non_exhaustive()
    }
}

impl fmt::Debug for Portal {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Portal").finish_non_exhaustive()
    }
}

/// Tells everybody who has one when something ends.
#[derive(Clone)]
pub struct Ending(watch::Receiver<bool>);

impl Ending {
    /// Send `true` to begin the end. To drop the sender has the same effect.
    pub fn new() -> (watch::Sender<bool>, Self) {
        let (sender, receiver) = watch::channel(false);
        (sender, Self(receiver))
    }

    pub fn has_begun(&self) -> bool {
        *self.0.borrow() || self.0.has_changed().is_err()
    }

    /// Wait until it begins.
    pub async fn begins(&mut self) {
        let _ = self.0.wait_for(|ends| *ends).await;
    }
}

/// Everything of a running Portal but its port.
pub struct Show {
    pub site: Arc<Site>,
    /// Tells the open pages what happens in the home, until this is dropped.
    _listening: ListenerHandle,
    entrance: Entrance,
    log: Log,
    today: Calendar,
}

/// What date it is. The tests have one of their own.
type Calendar = Box<dyn Fn() -> SystemTime + Send + Sync>;

impl Show {
    /// Whoever comes, comes through this.
    pub fn door(&self) -> Arc<Door> {
        let (site, entrance) = (self.site.clone(), self.entrance.clone());
        Arc::new(Door::new(site, entrance, self.log.clone()))
    }

    /// Take what arrives at `listener` until the Portal is `stopping` or the
    /// socket cannot be used, and then end everything that has come from it.
    async fn serve(self, listener: TcpListener, mut stopping: Ending) -> io::Result<()> {
        let door = self.door();
        let (finish, finishing) = Ending::new();
        let keeper = Keeper {
            site: self.site.clone(),
            log: self.log.clone(),
            today: self.today,
        };
        let keeper = tokio::spawn(keeper.keep(finishing));
        let (close, closing) = Ending::new();
        let room = Arc::new(Room::new());
        let guests = Guests::default();
        let mut arrivals = Arrivals::new(self.log);
        let mut connections = JoinSet::new();
        let ended = loop {
            while connections.try_join_next().is_some() {}
            // Whoever comes while there is no room waits at the system, in the
            // queue of the listening socket.
            let arrival = async {
                let place = room.place(|| arrivals.there_is_no_room()).await;
                let (stream, address) = arrivals.next(|| listener.accept()).await?;
                Ok((stream, address.ip(), place))
            };
            let (stream, address, place) = tokio::select! {
                biased;
                () = stopping.begins() => break Ok(()),
                arrival = arrival => match arrival {
                    Ok(arrival) => arrival,
                    Err(error) => break Err(error),
                },
            };
            let Some(guest) = guests.welcome(address) else {
                continue;
            };
            socket::set_up(&stream);
            let (door, mut closing) = (door.clone(), closing.clone());
            let room = room.clone();
            connections.spawn(async move {
                if !connection::is_given_up(&stream).await {
                    let greeted = greeting::greet(stream, door.acceptor(), &mut closing).await;
                    let peer = |is_encrypted| Peer {
                        address,
                        is_encrypted,
                    };
                    match greeted {
                        Some(Greeted::Plain(stream)) => {
                            connection::serve(stream, peer(false), door, room, closing).await;
                        }
                        Some(Greeted::Encrypted(stream)) => {
                            connection::serve(stream, peer(true), door, room, closing).await;
                        }
                        None => {}
                    }
                }
                drop((guest, place));
            });
        };
        drop(listener);
        let _ = close.send(true);
        self.site.streams.end();
        let finished = async { while connections.join_next().await.is_some() {} };
        if timeout(TIME_TO_FINISH, finished).await.is_err() {
            connections.shutdown().await;
        }
        // Now nobody signs in any more.
        let _ = finish.send(true);
        let _ = keeper.await;
        ended
    }
}

/// Keeps the file with who is signed in.
struct Keeper {
    site: Arc<Site>,
    log: Log,
    today: Calendar,
}

impl Keeper {
    /// Keep the file up to date until the Portal is `finishing`, and see to it
    /// once more then.
    async fn keep(self, mut finishing: Ending) {
        let first = Instant::now() + EVERY_NOW_AND_THEN;
        let mut now_and_then = interval_at(first, EVERY_NOW_AND_THEN);
        loop {
            self.save().await;
            tokio::select! {
                biased;
                () = finishing.begins() => break,
                () = self.site.sessions.changed() => {}
                _ = now_and_then.tick() => self.end_unused(),
            }
        }
        self.save().await;
    }

    /// End the sessions that nobody has used for long. When that is everybody,
    /// it may be the date that is wrong, and somebody has to know.
    fn end_unused(&self) {
        let in_use = self.site.streams.sessions();
        if self.site.sessions.end_unused(&in_use, (self.today)()) {
            let days = LONGEST_ABSENCE.as_secs() / (24 * 60 * 60);
            self.log.line(&words::nobody_came_for(days));
        }
    }

    async fn save(&self) {
        self.site.register.save((self.today)()).await;
    }
}

/// The passwords that are tried on the page. The log hears of the wrong ones.
fn tries_of_people(log: Log) -> Tries {
    Tries::new(Rule::PEOPLE, move |address, times| {
        log.line(&words::could_not_sign_in(address, times));
    })
}

#[cfg(test)]
mod tests {
    use super::{EVERY_NOW_AND_THEN, Ending, Keeper, LONGEST_ABSENCE, Show};
    use crate::kept::FILE_NAME;
    use crate::sessions::{Cookie, Id};
    use crate::streams::Stream;
    use crate::testing::{Folder, Hub, TestError, TestResult};
    use serde_json::Value;
    use std::future::Future;
    use std::task::{Context, Waker};
    use std::time::{Duration, SystemTime, UNIX_EPOCH};
    use tokio::net::TcpListener;
    use tokio::time::{Instant, sleep};

    const HOUR: Duration = Duration::from_secs(60 * 60);
    const DAY: Duration = Duration::from_secs(24 * 60 * 60);

    /// The dates in the file, one for each session.
    fn dates_in(folder: &Folder) -> Result<Vec<u64>, TestError> {
        let list = std::fs::read_to_string(folder.path().join(FILE_NAME))?;
        let list: Value = serde_json::from_str(&list)?;
        let sessions = list["sessions"].as_object().ok_or("no list")?;
        Ok(sessions.values().filter_map(Value::as_u64).collect())
    }

    /// The session of a browser that has a page open and asks for nothing.
    fn open_page(hub: &Hub) -> Result<(Id, Stream), TestError> {
        let site = &hub.show.site;
        let signed_in = site
            .sessions
            .find(vec![hub.signed_in()?], SystemTime::now());
        let id = signed_in.ok_or("nobody is signed in")?.id;
        Ok((id, site.streams.open(id)))
    }

    /// A tablet on the wall, for example.
    #[tokio::test(start_paused = true)]
    async fn whoever_has_a_page_open_stays_signed_in() -> TestResult {
        let hub = Hub::new()?;
        let (id, _page) = open_page(&hub)?;
        let site = hub.show.site.clone();
        let listener = TcpListener::bind("127.0.0.1:0").await?;
        let (stop, stopping) = Ending::new();
        let serving = tokio::spawn(hub.show.serve(listener, stopping));
        sleep(2 * LONGEST_ABSENCE).await;
        assert!(site.sessions.touch(id, SystemTime::now()));
        assert_eq!(hub.lines.take(), [""; 0]);
        stop.send(true)?;
        serving.await??;
        Ok(())
    }

    /// So the date in the file is not much older than the last use, also when
    /// the power fails.
    #[tokio::test(start_paused = true)]
    async fn the_file_follows_an_open_page_once_a_day() -> TestResult {
        let mut hub = Hub::new()?;
        let _page = open_page(&hub)?;
        let begun = Instant::now();
        let first = UNIX_EPOCH + 20_000 * DAY;
        hub.show.today = Box::new(move || first + begun.elapsed());
        let listener = TcpListener::bind("127.0.0.1:0").await?;
        let (stop, stopping) = Ending::new();
        let serving = tokio::spawn(hub.show.serve(listener, stopping));
        for (waits, days) in [(23 * HOUR, 20_000), (2 * HOUR, 20_001), (DAY, 20_002)] {
            sleep(waits).await;
            let dates = dates_in(&hub.folder)?;
            assert_eq!(dates.len(), 1, "{dates:?}");
            assert_eq!(dates[0] / DAY.as_secs(), days);
        }
        stop.send(true)?;
        serving.await??;
        Ok(())
    }

    /// Whatever is the reason for writing the file: somebody signs in or out, or
    /// the hub stops.
    #[tokio::test(start_paused = true)]
    async fn an_open_page_is_used_until_the_file_is_written() -> TestResult {
        let hub = Hub::new()?;
        let (_, _page) = open_page(&hub)?;
        let (other, closed) = open_page(&hub)?;
        drop(closed);
        let register = &hub.show.site.register;
        let day = |number: u32| UNIX_EPOCH + number * DAY;
        let days = || {
            let dates = dates_in(&hub.folder)?.into_iter();
            let mut days: Vec<u64> = dates.map(|date| date / DAY.as_secs()).collect();
            days.sort_unstable();
            Ok::<_, TestError>(days)
        };
        sleep(2 * DAY).await;
        register.save(day(20_002)).await;
        assert_eq!(days()?, [20_000, 20_002]);
        sleep(2 * DAY).await;
        assert!(register.sign_out(Some(other), day(20_004)).await);
        assert_eq!(days()?, [20_004]);
        Ok(())
    }

    /// The list is just being written then, and the disk is slow.
    #[tokio::test]
    async fn whoever_signs_in_at_the_last_moment_is_in_the_file() -> TestResult {
        let hub = Hub::new()?;
        hub.signed_in()?;
        let Show {
            site, log, today, ..
        } = hub.show;
        let (finish, finishing) = Ending::new();
        let keeper = Keeper {
            site: site.clone(),
            log,
            today,
        };
        let mut keeping = Box::pin(keeper.keep(finishing));
        let disk = site.register.hold();
        let mut context = Context::from_waker(Waker::noop());
        assert!(keeping.as_mut().poll(&mut context).is_pending());
        finish.send(true)?;
        site.sessions.begin(&Cookie::new()?, &[]);
        drop(disk);
        keeping.await;
        assert_eq!(dates_in(&hub.folder)?.len(), 2);
        Ok(())
    }

    /// Everybody finds the page for signing in then, also when it is the date
    /// of the hub that is wrong.
    #[tokio::test(start_paused = true)]
    async fn the_log_says_why_everybody_has_to_sign_in_once_more() -> TestResult {
        let hub = Hub::new()?;
        hub.signed_in()?;
        let listener = TcpListener::bind("127.0.0.1:0").await?;
        let (stop, stopping) = Ending::new();
        let serving = tokio::spawn(hub.show.serve(listener, stopping));
        sleep(LONGEST_ABSENCE).await;
        assert_eq!(hub.lines.take(), [""; 0]);
        sleep(2 * EVERY_NOW_AND_THEN).await;
        let lines = hub.lines.take();
        assert_eq!(lines.len(), 1, "{lines:?}");
        assert!(lines[0].contains("90 days"), "{lines:?}");
        // Nobody is left to whom it could happen again.
        sleep(2 * EVERY_NOW_AND_THEN).await;
        assert_eq!(hub.lines.take(), [""; 0]);
        stop.send(true)?;
        serving.await??;
        Ok(())
    }

    #[tokio::test]
    async fn it_begins_to_end_when_somebody_says_so_or_nobody_can_any_more() -> TestResult {
        let (says_so, mut ending) = Ending::new();
        assert!(!ending.has_begun());
        says_so.send(true)?;
        assert!(ending.has_begun());
        ending.begins().await;
        drop(says_so);
        assert!(ending.has_begun());

        let (is_gone, mut ending) = Ending::new();
        drop(is_gone);
        assert!(ending.has_begun());
        ending.begins().await;
        Ok(())
    }
}
