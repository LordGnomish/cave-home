// SPDX-License-Identifier: Apache-2.0
//! A network with devices that join, played by `cave-home-zwave-stick`: which
//! keys they get, what is kept of it, and what happens if something is not as
//! it should be.

use std::os::unix::fs::PermissionsExt as _;
use std::path::PathBuf;
use std::time::Duration;

use cave_home_zwave::network::{
    DEVICES_FILE, Device, Event, Events, NETWORK_FILE, Network, NetworkError, Step, Trouble, Waits,
};
use cave_home_zwave::security::Class;
use cave_home_zwave::serial::{Patience, Port, Stick};
use cave_home_zwave_stick::{
    ACCESS_CONTROL, AUTHENTICATED, Air, Device as Imitated, Fault, LEGACY, Manner, Oddity, Said,
    Stick as ImitatedStick, UNAUTHENTICATED, World,
};
use tokio::sync::mpsc;
use tokio::time::timeout;

type TestError = Box<dyn std::error::Error + Send + Sync>;
type TestResult = Result<(), TestError>;

const WAIT: Duration = Duration::from_secs(20);
const LOCK: [u8; 3] = [0x04, 0x40, 0x03];
const LAMP: [u8; 3] = [0x04, 0x10, 0x01];
/// Everything that a device can ask for.
const ALL: u8 = ACCESS_CONTROL | AUTHENTICATED | UNAUTHENTICATED | LEGACY;
/// Z-Wave Plus, both kinds of security, and that it is passed on.
const NEW: [u8; 4] = [0x5E, 0x98, 0x9F, 0x6C];
/// Z-Wave Plus and the older kind.
const OLD: [u8; 2] = [0x5E, 0x98];
/// The first devices get this number.
const FIRST: u8 = 2;

const PATIENCE: Patience = Patience {
    answer: Duration::from_secs(5),
    abort: Duration::from_secs(5),
    report: Duration::from_secs(8),
    restart: Duration::from_secs(5),
    started: Duration::from_secs(5),
    again: Duration::from_millis(5),
};

const WAITS: Waits = Waits {
    button: Duration::from_secs(10),
    found: Duration::from_secs(5),
    step: Duration::from_secs(5),
    number: Duration::from_secs(5),
    nonce: Duration::from_secs(5),
    doubt: Duration::from_millis(40),
    answer: Duration::from_secs(5),
};

/// Where something that does not come is waited for.
const SHORT: Waits = Waits {
    step: Duration::from_millis(200),
    number: Duration::from_millis(200),
    nonce: Duration::from_millis(200),
    answer: Duration::from_millis(300),
    ..WAITS
};

struct Home {
    stick: ImitatedStick,
    network: Network,
    events: Events,
    folder: tempfile::TempDir,
}

async fn start(
    stick: &ImitatedStick,
    folder: PathBuf,
    waits: Waits,
) -> Result<(Network, Events), NetworkError> {
    let port = Port::from_text(&format!("tcp://{}", stick.address));
    let (started, news) = Stick::start(&port, PATIENCE).await?;
    Network::start(started, news, &folder, waits).await
}

/// What the person at the device does.
#[derive(Clone, Copy)]
enum Person<'a> {
    /// They type the first five digits.
    Types(&'a str),
    /// They have scanned the label.
    Scans(&'a str),
    /// They do not know a number.
    Shrugs,
}

impl Home {
    async fn new(waits: Waits) -> Result<Self, TestError> {
        Self::with(World::default(), waits).await
    }

    async fn with(world: World, waits: Waits) -> Result<Self, TestError> {
        let stick = ImitatedStick::new(world).await?;
        let folder = tempfile::tempdir()?;
        let (network, events) = start(&stick, folder.path().to_owned(), waits).await?;
        Ok(Self {
            stick,
            network,
            events,
            folder,
        })
    }

    /// The hub is started once more, with the same stick and the same files.
    async fn restart(self) -> Result<Self, TestError> {
        let Self {
            stick,
            network,
            events,
            folder,
        } = self;
        drop((network, events));
        let (network, events) = start(&stick, folder.path().to_owned(), WAITS).await?;
        Ok(Self {
            stick,
            network,
            events,
            folder,
        })
    }

    async fn join(
        &self,
        device: Imitated,
        person: Person<'_>,
    ) -> Result<Result<Device, NetworkError>, TestError> {
        let label = match person {
            Person::Scans(label) => Some(label.parse()?),
            _ => None,
        };
        let (tell, mut steps) = mpsc::unbounded_channel();
        let joined = self.network.join(label, tell);
        let mut device = Some(device);
        let watch = async {
            while let Some(step) = steps.recv().await {
                match (step, person) {
                    (Step::Open, _) => {
                        if let Some(device) = device.take() {
                            // Something about an order of before.
                            self.stick.with(|world| world.news(0x4A, &[0xFE, 7, 0, 0]));
                            tokio::time::sleep(Duration::from_millis(20)).await;
                            self.stick.with(|world| world.press(device));
                        }
                    }
                    (Step::Number(answer), Person::Types(digits)) => {
                        answer.send(digits.parse()?).map_err(|_| "nobody listens")?;
                    }
                    _ => {}
                }
            }
            Ok::<_, TestError>(())
        };
        let (joined, watched) = timeout(WAIT, async { tokio::join!(joined, watch) }).await?;
        watched?;
        Ok(joined)
    }

    /// The same for one that is used in the end.
    async fn add(&self, device: Imitated) -> Result<Device, TestError> {
        let label = device.label();
        let added = self.join(device, Person::Types(&label[..5])).await??;
        assert_eq!(added.trouble, None);
        Ok(added)
    }

    /// What a device has got, by the bits of the keys.
    fn keys(&self, node: u8) -> Vec<u8> {
        let keys = |world: &mut World| {
            let device = world.devices.get(&node);
            device.map(|device| device.keys.keys().copied().collect())
        };
        self.stick.with(keys).unwrap_or_default()
    }

    /// The commands that a device has understood.
    fn understood(&self, node: u8) -> Vec<(Said, Vec<u8>)> {
        let understood = |world: &mut World| {
            let device = world.devices.get(&node);
            device.map(|device| device.understood.clone())
        };
        self.stick.with(understood).unwrap_or_default()
    }

    async fn event(&mut self) -> Result<Option<Event>, TestError> {
        Ok(timeout(WAIT, self.events.next()).await?)
    }

    async fn command(&mut self) -> Result<(u8, Option<Class>, Vec<u8>), TestError> {
        match self.event().await? {
            Some(Event::Command { node, key, command }) => Ok((node, key, command)),
            other => Err(format!("no command: {other:?}").into()),
        }
    }

    fn file(&self, name: &str) -> Result<String, TestError> {
        Ok(std::fs::read_to_string(self.folder.path().join(name))?)
    }
}

fn world(change: impl FnOnce(&mut World)) -> World {
    let mut world = World::default();
    change(&mut world);
    world
}

fn lock() -> Imitated {
    let mut lock = Imitated::new(LOCK, &NEW, ALL);
    lock.sealed = vec![0x62, 0x80, 0xEF, 0x25];
    lock
}

fn old_lock() -> Imitated {
    let mut lock = Imitated::new(LOCK, &OLD, 0);
    lock.sealed = vec![0x62, 0x80, 0xEF, 0x25];
    lock
}

#[tokio::test]
async fn a_lock_joins_with_the_number_on_its_label() -> TestResult {
    let mut home = Home::new(WAITS).await?;
    let lock = home.add(lock()).await?;
    assert_eq!((lock.node, lock.key), (FIRST, Some(Class::AccessControl)));
    // What it controls is not what it is.
    assert_eq!(lock.sealed, Some(vec![0x62, 0x80]));
    assert!(lock.opens_a_house());
    // All it asked for, but the one that is for older devices.
    assert_eq!(home.keys(FIRST), [1, 2, 4]);
    assert_eq!(home.network.device(FIRST).as_ref(), Some(&lock));

    home.network.tell(FIRST, &[0x62, 0x01, 0xFF]).await?;
    let with = Said::With(ACCESS_CONTROL);
    assert_eq!(home.understood(FIRST), [(with, vec![0x62, 0x01, 0xFF])]);
    let answer = home.network.ask(FIRST, &[0x25, 0x02], 0x03).await?;
    assert_eq!(answer, [0x25, 0x03, 0xFF]);
    let says = [0x62, 0x03, 0xFF];
    home.stick.with(|world| world.whisper(FIRST, &says));
    let heard = home.command().await?;
    assert_eq!(heard, (FIRST, Some(Class::AccessControl), says.to_vec()));
    Ok(())
}

/// node-zwave-js 15.34.1 has given the same stick the same orders for the same
/// device, but for the key of Security 0, which it hands over as well.
#[tokio::test]
async fn it_joins_with_the_same_steps_as_with_the_original() -> TestResult {
    let home = Home::new(WAITS).await?;
    let before = home.stick.with(|world| world.orders.len());
    home.add(lock()).await?;
    let orders = home.stick.with(|world| world.orders.split_off(before));
    let mut orders = orders.iter().map(|(function, payload)| match *function {
        // To the device: class and command, without what only the two can read.
        0x13 => (0x13, payload[2..4].to_vec()),
        0x4A => (0x4A, vec![payload[0]]),
        function => (function, vec![payload[0]]),
    });
    let first: Vec<_> = orders.by_ref().take(8).collect();
    let expected: [(u8, &[u8]); 8] = [
        // Not in the original, if it does not wait for a device.
        (0x4A, &[0xC5]),
        (0x4A, &[0xC1]),
        (0x4A, &[0xC5]),
        (0x4A, &[0xC5]),
        (0x51, &[FIRST]),
        (0x13, &[0x9F, 0x04]),
        (0x13, &[0x9F, 0x06]),
        (0x13, &[0x9F, 0x08]),
    ];
    let expected = expected.map(|(function, start)| (function, start.to_vec()));
    assert_eq!(first, expected);
    let rest: Vec<u8> = orders.map(|(_, start)| start[1]).collect();
    // A beginning for the device, "as you wished", then three times: a key, a
    // beginning for its answer, the wish for one, and "it works".
    let mut expected = vec![0x02, 0x03];
    for _ in 0..3 {
        expected.extend([0x03, 0x02, 0x01, 0x03]);
    }
    assert_eq!(rest[..expected.len()], expected);
    Ok(())
}

/// A device that answers faster than the stick reports is as good.
#[tokio::test]
async fn a_hasty_device_joins_as_well() -> TestResult {
    let world = world(|world| world.manner = Some(Manner::AnswersFirst));
    let home = Home::with(world, WAITS).await?;
    let lock = home.add(lock()).await?;
    assert_eq!(lock.key, Some(Class::AccessControl));
    let old = home.join(old_lock(), Person::Shrugs).await??;
    assert_eq!((old.key, old.trouble), (Some(Class::Legacy), None));
    assert_eq!(
        home.network.ask(old.node, &[0x25, 0x02], 0x03).await?,
        [0x25, 0x03, 0xFF]
    );
    Ok(())
}

#[tokio::test]
async fn a_scanned_label_is_enough() -> TestResult {
    let home = Home::new(WAITS).await?;
    let lock = lock();
    let label = lock.label();
    let added = home.join(lock, Person::Scans(&label)).await??;
    assert_eq!(
        (added.key, added.trouble),
        (Some(Class::AccessControl), None)
    );

    // A device with such a label knows how to use it, also if it says nothing.
    let mut lock = Imitated::new(LOCK, &OLD, ALL);
    lock.sealed = vec![0x62];
    let label = lock.label();
    let added = home.join(lock, Person::Scans(&label)).await??;
    assert_eq!(
        (added.key, added.trouble),
        (Some(Class::AccessControl), None)
    );

    // Also for one that asks for nothing that needs it.
    let lamp = Imitated::new(LAMP, &NEW, UNAUTHENTICATED);
    let label = lamp.label();
    let added = home.join(lamp, Person::Scans(&label)).await??;
    assert_eq!(
        (added.key, added.trouble),
        (Some(Class::Unauthenticated), None)
    );
    let lamp = Imitated::new(LAMP, &NEW, UNAUTHENTICATED);
    let other = Imitated::new(LAMP, &NEW, UNAUTHENTICATED).label();
    let added = home.join(lamp, Person::Scans(&other)).await??;
    assert_eq!(added.trouble, Some(Trouble::WrongNumber));
    assert_eq!(home.keys(added.node), [0; 0]);
    Ok(())
}

#[tokio::test]
async fn with_a_wrong_number_a_device_gets_no_key() -> TestResult {
    let mut home = Home::new(WAITS).await?;
    let first = lock();
    let right: u32 = first.label()[..5].parse()?;
    let wrong = format!("{:05}", (right + 1) % 65536);
    let lock = home.join(first, Person::Types(&wrong)).await??;
    assert_eq!((lock.key, lock.trouble), (None, Some(Trouble::WrongNumber)));
    assert_eq!(home.keys(FIRST), [0; 0]);

    // It is not used: neither heard nor spoken to.
    let refused = home.network.tell(FIRST, &[0x62, 0x01, 0xFF]).await;
    assert!(
        matches!(refused, Err(NetworkError::NotUsed(Trouble::WrongNumber))),
        "{refused:?}"
    );
    assert_eq!(home.understood(FIRST), []);
    home.stick
        .with(|world| world.say(FIRST, &[0x62, 0x03, 0xFF]));
    // The next one that is heard is another.
    let lamp = Imitated::new(LAMP, &[0x25], 0);
    let lamp = home.join(lamp, Person::Shrugs).await??;
    home.stick
        .with(|world| world.say(lamp.node, &[0x25, 0x03, 0]));
    assert_eq!(
        home.command().await?,
        (lamp.node, None, vec![0x25, 0x03, 0])
    );

    // And that is kept.
    let home = home.restart().await?;
    let lock = home.network.device(FIRST).ok_or("no lock")?;
    assert_eq!(lock.trouble, Some(Trouble::WrongNumber));
    Ok(())
}

#[tokio::test]
async fn without_a_number_a_lock_is_not_used_and_a_lamp_is() -> TestResult {
    let home = Home::new(SHORT).await?;
    let lock = home.join(lock(), Person::Shrugs).await??;
    assert_eq!((lock.key, lock.trouble), (None, Some(Trouble::NoNumber)));
    let lamp = Imitated::new(LAMP, &NEW, ALL);
    let lamp = home.join(lamp, Person::Shrugs).await??;
    assert_eq!(
        (lamp.key, lamp.trouble),
        (Some(Class::Unauthenticated), None)
    );
    assert_eq!(home.keys(lamp.node), [UNAUTHENTICATED]);
    Ok(())
}

/// A lock that says only with its key that it is one.
#[tokio::test]
async fn a_lock_that_hides_what_it_is_is_found_out() -> TestResult {
    let home = Home::new(WAITS).await?;
    let mut lock = Imitated::new(LAMP, &NEW, AUTHENTICATED | UNAUTHENTICATED);
    lock.sealed = vec![0x62];
    let label = lock.label();
    let lock = home.join(lock, Person::Types(&label[..5])).await??;
    assert_eq!(
        (lock.key, lock.trouble),
        (Some(Class::Authenticated), Some(Trouble::Weak))
    );
    Ok(())
}

#[tokio::test]
async fn an_old_lock_speaks_as_well_as_it_can() -> TestResult {
    let mut home = Home::new(WAITS).await?;
    let lock = home.join(old_lock(), Person::Shrugs).await??;
    assert_eq!((lock.key, lock.trouble), (Some(Class::Legacy), None));
    assert_eq!(lock.sealed, Some(vec![0x62, 0x80]));
    assert_eq!(home.keys(FIRST), [LEGACY]);
    home.network.tell(FIRST, &[0x62, 0x01, 0xFF]).await?;
    let with = Said::With(LEGACY);
    assert_eq!(home.understood(FIRST), [(with, vec![0x62, 0x01, 0xFF])]);
    let answer = home.network.ask(FIRST, &[0x25, 0x02], 0x03).await?;
    assert_eq!(answer, [0x25, 0x03, 0xFF]);

    // Anybody can have said the first. The second it says openly, and the third
    // is from the lock.
    home.stick.with(|world| {
        world.say(FIRST, &[0x62, 0x03, 0x00]);
        world.say(FIRST, &[0x72, 0x05]);
        world.whisper(FIRST, &[0x62, 0x03, 0xFF]);
    });
    assert_eq!(home.command().await?, (FIRST, None, vec![0x72, 0x05]));
    let expected = (FIRST, Some(Class::Legacy), vec![0x62, 0x03, 0xFF]);
    assert_eq!(home.command().await?, expected);

    // A lamp that knows no more is as good without.
    let lamp = Imitated::new(LAMP, &OLD, 0);
    let lamp = home.join(lamp, Person::Shrugs).await??;
    assert_eq!((lamp.key, lamp.trouble), (None, None));
    assert_eq!(home.keys(lamp.node), [0; 0]);
    // And a lock that knows nothing is not used.
    let bare = Imitated::new(LOCK, &[0x62], 0);
    let bare = home.join(bare, Person::Shrugs).await??;
    assert_eq!((bare.key, bare.trouble), (None, Some(Trouble::Weak)));
    Ok(())
}

/// What is not said with its key is not from a device that has one.
#[tokio::test]
async fn a_device_with_a_key_is_heard_only_with_it() -> TestResult {
    let mut home = Home::new(WAITS).await?;
    home.add(lock()).await?;
    home.stick.with(|world| {
        world.say(FIRST, &[0x62, 0x03, 0x00]);
        world.say(9, &[0x25, 0x03, 0x00]);
        world.whisper(FIRST, &[0x62, 0x03, 0xFF]);
    });
    let expected = (FIRST, Some(Class::AccessControl), vec![0x62, 0x03, 0xFF]);
    assert_eq!(home.command().await?, expected);
    Ok(())
}

/// What the device does, why the home does not use it, what the home tells the
/// device ("KEX Fail Type"), and how many keys it has got before.
const ODDITIES: [(Oddity, Trouble, Option<u8>, usize); 20] = [
    // Another way to agree, another curve, no label wanted, an answer before a
    // question, nothing wished for.
    (Oddity::Wishes([0, 4, 1, 7]), Trouble::NoKey, Some(2), 0),
    (Oddity::Wishes([0, 2, 2, 7]), Trouble::NoKey, Some(3), 0),
    (Oddity::Wishes([2, 2, 1, ALL]), Trouble::NoKey, Some(6), 0),
    (Oddity::Wishes([1, 2, 1, ALL]), Trouble::NoKey, Some(6), 0),
    (Oddity::Wishes([0, 2, 1, 0]), Trouble::Weak, Some(1), 0),
    // Less than a lock needs, and only the older key.
    (Oddity::Wishes([0, 2, 1, 3]), Trouble::Weak, Some(1), 0),
    (Oddity::Wishes([0, 2, 1, LEGACY]), Trouble::Weak, Some(1), 0),
    (Oddity::Repeats(0x0F), Trouble::NoKey, Some(7), 0),
    (Oddity::Opens(0x06), Trouble::NoKey, Some(7), 0),
    (Oddity::Opens(0x09), Trouble::NoKey, Some(7), 0),
    (Oddity::AsksFor(LEGACY), Trouble::NoKey, Some(8), 0),
    (Oddity::AsksFor(0x03), Trouble::NoKey, Some(8), 0),
    // The second time it asks for the same.
    (Oddity::AsksFor(ACCESS_CONTROL), Trouble::NoKey, Some(8), 1),
    (Oddity::Opens(0x0B), Trouble::NoKey, Some(9), 1),
    (Oddity::ProvesNothing, Trouble::NoKey, Some(9), 1),
    (Oddity::Opens(0x0C), Trouble::NoKey, Some(9), 3),
    (Oddity::EndsOtherwise, Trouble::NoKey, Some(9), 3),
    (Oddity::GivesUpAt(0x04), Trouble::NoKey, None, 0),
    (Oddity::GivesUpAt(0x06), Trouble::NoKey, None, 0),
    (Oddity::GivesUpAt(0x08), Trouble::NoKey, None, 0),
];

#[tokio::test]
async fn whoever_does_something_else_than_agreed_gets_no_key() -> TestResult {
    let home = Home::new(WAITS).await?;
    for (oddity, trouble, reason, keys) in ODDITIES {
        let mut lock = lock();
        lock.oddity = Some(oddity);
        let label = lock.label();
        let lock = home.join(lock, Person::Types(&label[..5])).await??;
        assert_eq!(
            (lock.key, lock.trouble),
            (None, Some(trouble)),
            "{oddity:?}"
        );
        assert_eq!(home.keys(lock.node).len(), keys, "{oddity:?}");
        let told = |world: &mut World| world.devices[&lock.node].told;
        assert_eq!(home.stick.with(told), reason, "{oddity:?}");
    }
    // It has to say with the older key as well that this one works.
    let mut lock = old_lock();
    lock.oddity = Some(Oddity::Opens(0x07));
    let lock = home.join(lock, Person::Shrugs).await??;
    assert_eq!((lock.key, lock.trouble), (None, Some(Trouble::NoKey)));
    Ok(())
}

/// What somebody else can have said is no answer, and what comes before the home
/// knows what a device is does not count yet.
#[tokio::test]
async fn an_answer_counts_only_with_the_key() -> TestResult {
    let mut home = Home::new(WAITS).await?;
    let mut lock = lock();
    lock.oddity = Some(Oddity::Chats);
    let node = home.add(lock).await?.node;
    let answer = home.network.ask(node, &[0x25, 0x02], 0x03).await?;
    assert_eq!(answer, [0x25, 0x03, 0xFF]);
    home.stick
        .with(|world| world.whisper(node, &[0x20, 0x03, 0x07]));
    assert_eq!(home.command().await?.2, [0x20, 0x03, 0x07]);
    Ok(())
}

/// Nobody gets an answer who has no key, and what is said to all is not taken
/// for something that was said to the home.
#[tokio::test]
async fn whoever_has_no_key_gets_no_number() -> TestResult {
    let mut home = Home::new(WAITS).await?;
    let lock = home.add(lock()).await?.node;
    let lamp = Imitated::new(LAMP, &[0x25], 0);
    let lamp = home.join(lamp, Person::Shrugs).await??.node;
    let before = home.stick.with(|world| {
        world.arrived.clear();
        world.say(lamp, &[0x98, 0x40]);
        world.say(lamp, &[0x9F, 0x01, 0x55]);
        world.say(lock, &[0x98, 0x40]);
        world.say_with(
            0x04,
            lock,
            &[&[0x9F, 0x03, 0x77, 0x00][..], &[0; 12]].concat(),
        );
        world.say(lamp, &[0x25, 0x03, 0xFF]);
        world.devices[&lock].beginnings
    });
    assert_eq!(home.command().await?.0, lamp);
    home.network.tell(lamp, &[0x25, 0x01, 0xFF]).await?;
    tokio::time::sleep(Duration::from_millis(50)).await;
    home.stick.with(|world| {
        assert_eq!(world.arrived, [(lamp, vec![0x25, 0x01, 0xFF])]);
        assert_eq!(world.devices[&lock].beginnings, before);
    });
    Ok(())
}

#[tokio::test]
async fn whoever_goes_silent_gets_no_key() -> TestResult {
    let home = Home::new(SHORT).await?;
    for at in [0x04, 0x06, 0x08, 0x05, 0x0A, 0x0C] {
        let mut lock = lock();
        lock.oddity = Some(Oddity::SilentAt(at));
        let label = lock.label();
        let lock = home.join(lock, Person::Types(&label[..5])).await??;
        let had = (lock.key, lock.trouble);
        assert_eq!(had, (None, Some(Trouble::NoKey)), "{at}");
    }
    for at in [0x04, 0x06] {
        let mut lock = old_lock();
        lock.oddity = Some(Oddity::SilentAt(at));
        let lock = home.join(lock, Person::Shrugs).await??;
        let had = (lock.key, lock.trouble);
        assert_eq!(had, (None, Some(Trouble::NoKey)), "{at}");
    }
    // One that has its keys and does not say what it knows is used.
    let mut lock = lock();
    lock.oddity = Some(Oddity::SilentAt(0x0D));
    let lock = home.add(lock).await?;
    assert_eq!((lock.key, lock.sealed), (Some(Class::AccessControl), None));
    Ok(())
}

#[tokio::test]
async fn two_that_have_lost_count_find_each_other_again() -> TestResult {
    let home = Home::new(WAITS).await?;
    home.add(lock()).await?;
    let on = [0x62, 0x01, 0xFF];
    let with = Said::With(ACCESS_CONTROL);
    home.network.tell(FIRST, &on).await?;
    let lose = |world: &mut World| {
        if let Some(device) = world.devices.get_mut(&FIRST) {
            device.loses_count();
        }
    };
    home.stick.with(lose);
    home.network.tell(FIRST, &on).await?;
    assert_eq!(
        home.understood(FIRST),
        [(with, on.to_vec()), (with, on.to_vec())]
    );
    home.stick.with(lose);
    let answer = home.network.ask(FIRST, &[0x25, 0x02], 0x03).await?;
    assert_eq!(answer, [0x25, 0x03, 0xFF]);

    // And after the hub was started anew, whoever speaks first.
    let mut home = home.restart().await?;
    let says = [0x62, 0x03, 0xFF];
    let beginnings = |world: &mut World| world.devices[&FIRST].beginnings;
    let before = home.stick.with(beginnings);
    home.stick.with(|world| world.whisper(FIRST, &says));
    // It is told that it was not understood, and says the next one so that it is.
    timeout(WAIT, async {
        while home.stick.with(beginnings) == before {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await?;
    home.stick.with(|world| world.whisper(FIRST, &says));
    assert_eq!(home.command().await?.2, says);
    let home = home.restart().await?;
    home.network.tell(FIRST, &on).await?;
    assert_eq!(home.understood(FIRST).last(), Some(&(with, on.to_vec())));
    Ok(())
}

/// Several at once to the same device do not get in each other's way.
#[tokio::test]
async fn many_can_speak_to_a_device_at_once() -> TestResult {
    let home = Home::new(WAITS).await?;
    home.add(lock()).await?;
    home.join(old_lock(), Person::Shrugs).await??;
    let network = &home.network;
    let node = |number: u8| FIRST + number % 2;
    let tasks: Vec<_> = (0..10)
        .map(|number| {
            let network = network.clone();
            tokio::spawn(async move { network.tell(node(number), &[0x20, 0x01, number]).await })
        })
        .collect();
    for task in tasks {
        timeout(WAIT, task).await???;
    }
    for place in 0..2 {
        let mut heard: Vec<u8> = home
            .understood(FIRST + place)
            .iter()
            .map(|(_, command)| command[2])
            .collect();
        heard.sort_unstable();
        assert_eq!(heard, [place, place + 2, place + 4, place + 6, place + 8]);
    }
    Ok(())
}

#[tokio::test]
async fn the_keys_are_in_one_file_and_nowhere_else() -> TestResult {
    let home = Home::new(WAITS).await?;
    let before = home.file(NETWORK_FILE)?;
    let lock = home.add(lock()).await?;
    let network = home.file(NETWORK_FILE)?;
    assert_eq!(network, before, "they are saved before a device gets one");
    let devices = home.file(DEVICES_FILE)?;
    let shown = format!("{:?} {lock:?} {devices}", home.network);
    let keys = home.stick.with(|world| world.devices[&FIRST].keys.clone());
    assert_eq!(keys.len(), 3);
    for key in keys.values() {
        let text = format!("{:032x}", u128::from_be_bytes(*key));
        assert!(network.contains(&text));
        assert!(!shown.contains(&text));
    }
    for name in [NETWORK_FILE, DEVICES_FILE] {
        let mode = std::fs::metadata(home.folder.path().join(name))?;
        assert_eq!(mode.permissions().mode() & 0o777, 0o600, "{name}");
        assert!(home.file(name)?.contains("\"version\": 1"));
    }

    // No key gets into an error either.
    let path = home.folder.path().join(NETWORK_FILE);
    for (text, expected) in [
        (
            network.replace("\"version\": 1", "\"version\": 2"),
            "newer version",
        ),
        (network[..network.len() / 2].to_owned(), "damaged"),
        (
            network.replacen("\"legacy\": \"", "\"legacy\": \"x", 1),
            "damaged",
        ),
        (
            network.replace("\"version\": 1", "\"version\": 0"),
            "damaged",
        ),
    ] {
        std::fs::write(&path, &text)?;
        let folder = home.folder.path().to_owned();
        home.stick.with(|world| world.plugged = true);
        let stick = ImitatedStick::new(World::default()).await?;
        let error = start(&stick, folder, WAITS)
            .await
            .err()
            .ok_or("it starts")?;
        let error = format!("{error} {error:?}");
        assert!(error.contains(expected), "{error}");
        for key in keys.values() {
            let text = format!("{:032x}", u128::from_be_bytes(*key));
            assert!(!error.contains(&text[1..]));
        }
        assert_eq!(std::fs::read_to_string(&path)?, text, "it stays as it is");
    }
    Ok(())
}

#[tokio::test]
async fn keys_belong_to_one_stick() -> TestResult {
    let home = Home::new(WAITS).await?;
    home.add(lock()).await?;
    let folder = home.folder.path().to_owned();
    let other = world(|world| world.home_id = 0xD000_0001);
    let other = ImitatedStick::new(other).await?;
    let error = start(&other, folder.clone(), WAITS).await.err();
    assert!(
        matches!(error, Some(NetworkError::OtherStick { .. })),
        "{error:?}"
    );
    std::fs::remove_file(folder.join(NETWORK_FILE))?;
    let same = ImitatedStick::new(World::default()).await?;
    let error = start(&same, folder.clone(), WAITS).await.err();
    assert!(
        matches!(error, Some(NetworkError::NetworkFileMissing { .. })),
        "{error:?}"
    );
    assert!(!folder.join(NETWORK_FILE).exists());
    Ok(())
}

/// The stick knows who is in the network, also if that has changed elsewhere.
#[tokio::test]
async fn who_has_left_is_not_there_any_more() -> TestResult {
    let mut home = Home::new(WAITS).await?;
    home.add(lock()).await?;
    let lamp = Imitated::new(LAMP, &[0x25], 0);
    let lamp = home.join(lamp, Person::Shrugs).await??.node;

    let (tell, mut steps) = mpsc::unbounded_channel();
    let left = home.network.leave(tell);
    let press = async {
        while let Some(step) = steps.recv().await {
            if matches!(step, Step::Open) {
                home.stick.with(|world| world.press_to_leave(FIRST));
            }
        }
    };
    let (left, ()) = timeout(WAIT, async { tokio::join!(left, press) }).await?;
    assert_eq!(left?, Some(FIRST));
    assert_eq!(home.network.device(FIRST), None);
    assert!(!home.file(DEVICES_FILE)?.contains("\"node\": 2"));

    // One of another network leaves that one.
    let (tell, mut steps) = mpsc::unbounded_channel();
    let left = home.network.leave(tell);
    let press = async {
        while let Some(step) = steps.recv().await {
            if matches!(step, Step::Open) {
                home.stick.with(|world| world.press_to_leave(0));
            }
        }
    };
    let (left, ()) = timeout(WAIT, async { tokio::join!(left, press) }).await?;
    assert_eq!(left?, None);
    assert_eq!(home.network.devices().len(), 1);

    home.stick.with(|world| world.nodes.remove(&lamp));
    home = home.restart().await?;
    assert_eq!(home.network.devices(), []);
    Ok(())
}

#[tokio::test]
async fn a_device_that_is_gone_for_good_is_removed() -> TestResult {
    let home = Home::new(WAITS).await?;
    home.add(lock()).await?;
    let forget = |air: Option<Air>| {
        if let Some(air) = air {
            home.stick.with(|world| world.nodes.insert(FIRST, air));
        }
        home.network.forget(FIRST)
    };
    let error = forget(None).await.err();
    assert!(matches!(error, Some(NetworkError::Answers)), "{error:?}");
    // It does not answer three times, and is there after all.
    let error = forget(Some(Air::Lost(3))).await.err();
    assert!(matches!(error, Some(NetworkError::Answers)), "{error:?}");
    let error = forget(Some(Air::Noisy(1000))).await.err();
    assert!(matches!(error, Some(NetworkError::NotRemoved)), "{error:?}");
    assert_eq!(home.network.devices().len(), 1);
    forget(Some(Air::Lost(1000))).await?;
    assert_eq!(home.network.devices(), []);
    assert!(!home.stick.with(|world| world.nodes.contains_key(&FIRST)));
    let error = home.network.forget(FIRST).await.err();
    assert!(matches!(error, Some(NetworkError::NoDevice)), "{error:?}");
    let home = home.restart().await?;
    assert_eq!(home.network.devices(), []);
    Ok(())
}

#[tokio::test]
async fn nobody_comes_and_the_door_is_closed() -> TestResult {
    let waits = Waits {
        button: Duration::from_millis(100),
        ..WAITS
    };
    let home = Home::new(waits).await?;
    let closed = |world: &mut World| {
        let last = world.orders.last().cloned();
        last.is_some_and(|(function, payload)| {
            matches!(function, 0x4A | 0x4B) && payload == [0xC5, 0]
        })
    };
    let (tell, _steps) = mpsc::unbounded_channel();
    let error = home.network.join(None, tell).await.err();
    assert!(matches!(error, Some(NetworkError::Nobody)), "{error:?}");
    assert!(home.stick.with(closed));
    let (tell, _steps) = mpsc::unbounded_channel();
    let error = home.network.leave(tell).await.err();
    assert!(matches!(error, Some(NetworkError::Nobody)), "{error:?}");
    assert!(home.stick.with(closed));

    // Somebody stops it, or closes the page.
    let home = Home::new(WAITS).await?;
    let (tell, mut steps) = mpsc::unbounded_channel();
    let joined = home.network.join(None, tell);
    let stop = async {
        let step = steps.recv().await;
        assert!(matches!(step, Some(Step::Open)), "{step:?}");
        let (tell, _other) = mpsc::unbounded_channel();
        let error = home.network.join(None, tell).await.err();
        assert!(matches!(error, Some(NetworkError::Busy)), "{error:?}");
        drop(steps);
    };
    let (joined, ()) = timeout(WAIT, async { tokio::join!(joined, stop) }).await?;
    let error = joined.err();
    assert!(matches!(error, Some(NetworkError::Stopped)), "{error:?}");
    assert!(home.stick.with(closed));
    Ok(())
}

/// The stick has let it in, so the home has to know it.
#[tokio::test]
async fn whoever_slips_in_while_the_door_closes_is_in() -> TestResult {
    let waits = Waits {
        button: Duration::from_millis(100),
        ..WAITS
    };
    let world = world(|world| world.manner = Some(Manner::SlipIn));
    let home = Home::with(world, waits).await?;
    let lamp = Imitated::new(LAMP, &NEW, UNAUTHENTICATED);
    let lamp = home.join(lamp, Person::Shrugs).await??;
    assert_eq!(
        (lamp.key, lamp.trouble),
        (Some(Class::Unauthenticated), None)
    );
    assert_eq!(home.network.devices().len(), 1);
    Ok(())
}

#[tokio::test]
async fn who_is_lost_at_the_door_is_not_in() -> TestResult {
    let world = world(|world| world.fault = Some(Fault::LosesAtTheDoor));
    let home = Home::with(world, WAITS).await?;
    let error = home.join(lock(), Person::Shrugs).await?.err();
    assert!(matches!(error, Some(NetworkError::Lost)), "{error:?}");
    assert_eq!(home.network.devices(), []);
    home.stick.with(|world| world.fault = None);
    home.add(lock()).await?;
    Ok(())
}

#[tokio::test]
async fn a_stick_that_is_pulled_out_ends_everything() -> TestResult {
    let mut home = Home::new(WAITS).await?;
    let (tell, mut steps) = mpsc::unbounded_channel();
    let joined = home.network.join(None, tell);
    let pull = async {
        steps.recv().await;
        home.stick.with(|world| world.plugged = false);
        while steps.recv().await.is_some() {}
    };
    let (joined, ()) = timeout(WAITS.button / 2, async { tokio::join!(joined, pull) }).await?;
    let error = joined.err();
    assert!(matches!(error, Some(NetworkError::Stick(_))), "{error:?}");
    assert!(home.event().await?.is_none());
    Ok(())
}

#[tokio::test]
async fn an_expected_device_joins_by_itself() -> TestResult {
    let home = Home::new(WAITS).await?;
    // One that says nothing of Security 2, as some do.
    let mut lock = lock();
    lock.classes = vec![0x5E];
    let label = lock.label();
    let stranger = Imitated::new(LAMP, &NEW, ALL);
    home.stick.with(|world| world.asking = vec![stranger]);
    assert!(!home.stick.with(|world| world.listens()));
    home.network.expect(label.parse()?).await?;
    home.network.expect(label.parse()?).await?;
    assert_eq!(home.network.expected().len(), 1);
    let mut home = home.restart().await?;
    assert_eq!(home.network.expected(), [label.parse()?]);
    home.stick.with(|world| {
        assert!(world.listens());
        world.asking.push(lock);
        world.ask_to_join();
    });
    let Some(Event::Joined(device)) = home.event().await? else {
        return Err("nobody has joined".into());
    };
    assert_eq!(
        (device.key, device.trouble),
        (Some(Class::AccessControl), None)
    );
    assert_eq!(home.network.expected(), []);
    assert_eq!(home.stick.with(|world| world.asking.len()), 1);
    // Nobody is expected any more.
    timeout(WAIT, async {
        while home.stick.with(|world| world.listens()) {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await?;

    home.network.expect(label.parse()?).await?;
    assert!(home.stick.with(|world| world.listens()));
    home.network.expect_no_more(label.parse()?).await?;
    assert!(!home.stick.with(|world| world.listens()));
    assert_eq!(home.network.expected(), []);
    let home = home.restart().await?;
    assert!(!home.stick.with(|world| world.listens()));
    Ok(())
}

/// Somebody could not wait and has pressed its button.
#[tokio::test]
async fn an_expected_device_can_be_added_by_hand() -> TestResult {
    let home = Home::new(WAITS).await?;
    let (lock, other) = (lock(), lock());
    let label = lock.label();
    home.network.expect(label.parse()?).await?;
    home.network.expect(other.label().parse()?).await?;
    home.join(lock, Person::Scans(&label)).await??;
    assert_eq!(home.network.expected(), [other.label().parse()?]);
    assert!(home.stick.with(|world| world.listens()));
    Ok(())
}

/// While others join, the stick does not listen, and does so again after it.
#[tokio::test]
async fn whoever_is_expected_waits_for_the_door() -> TestResult {
    let mut home = Home::new(WAITS).await?;
    let lock = lock();
    home.network.expect(lock.label().parse()?).await?;
    home.stick.with(|world| world.asking.push(lock));
    let lamp = Imitated::new(LAMP, &[0x25], 0);
    home.join(lamp, Person::Shrugs).await??;
    // The stick listens again, and the lock asks.
    let event = home.event().await?;
    let is_lock = matches!(&event, Some(Event::Joined(device)) if device.opens_a_house());
    assert!(is_lock, "{event:?}");
    Ok(())
}

#[tokio::test]
async fn an_expected_device_that_fails_may_try_five_times() -> TestResult {
    let mut home = Home::new(WAITS).await?;
    let mut lock = lock();
    lock.oddity = Some(Oddity::GivesUpAt(0x06));
    let label = lock.label().parse()?;
    home.network.expect(label).await?;
    for attempt in 1..=6 {
        let lock = lock.clone();
        home.stick.with(|world| {
            // It leaves the network by itself when nothing has come of it.
            world.manner = Some(Manner::LeavesWithoutKeys);
            world.asking = vec![lock];
            world.ask_to_join();
        });
        if attempt == 6 {
            break;
        }
        let event = home.event().await?;
        let is_told = matches!(
            event,
            Some(Event::NotJoined(NetworkError::NotUsed(Trouble::NoKey)))
        );
        assert!(is_told, "{attempt}: {event:?}");
        assert_eq!(home.network.devices(), []);
        assert_eq!(home.network.expected(), [label]);
    }
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert_eq!(home.stick.with(|world| world.asking.len()), 1);
    // Whoever says once more that it is expected gives it five more.
    home.network.expect(label).await?;
    assert!(matches!(home.event().await?, Some(Event::NotJoined(_))));
    Ok(())
}

#[tokio::test]
async fn only_the_keeper_of_a_network_lets_somebody_in() -> TestResult {
    let world = world(|world| world.role = 0x01);
    let home = Home::with(world, WAITS).await?;
    let error = home.join(lock(), Person::Shrugs).await?.err();
    assert!(
        matches!(error, Some(NetworkError::NotTheKeeper)),
        "{error:?}"
    );
    let error = home.network.expect(lock().label().parse()?).await.err();
    assert!(
        matches!(error, Some(NetworkError::NotTheKeeper)),
        "{error:?}"
    );
    Ok(())
}

/// What waits is kept, and the end says that there was more.
#[tokio::test]
async fn events_nobody_reads_end() -> TestResult {
    const KEPT: usize = 1024;
    let mut home = Home::new(WAITS).await?;
    let lamp = Imitated::new(LAMP, &[0x25], 0);
    let lamp = home.join(lamp, Person::Shrugs).await??.node;
    // In parts, so that the line does not end before.
    for _ in 0..=KEPT / 64 {
        home.stick.with(|world| {
            for _ in 0..64 {
                world.say(lamp, &[0x25, 0x03, 0xFF]);
            }
        });
        home.network.ask(lamp, &[0x25, 0x02], 0x03).await?;
    }
    for _ in 0..KEPT {
        assert_eq!(home.command().await?.0, lamp);
    }
    assert!(home.event().await?.is_none());
    Ok(())
}

#[tokio::test]
async fn a_restart_of_the_stick_is_told() -> TestResult {
    let mut home = Home::new(WAITS).await?;
    home.stick.with(World::restart_by_itself);
    assert!(matches!(home.event().await?, Some(Event::Restarted)));
    Ok(())
}
