// SPDX-License-Identifier: Apache-2.0
//! Somebody types the digits from the box, and the device is in the home.

use crate::TestResult;
use crate::device::{DIGITS, Device, Habit, Memory, NO_ANSWER, at};
use crate::relay::Relay;
use crate::support::{Folder, House, until};
use cave_home_matter::attestation::{Maker, NotGenuine, Trusted, WhoSigned};
use cave_home_matter::commissioner::{Added, Hub, JoinError};
use cave_home_matter::discovery::{Announcement, Kind, Network};
use cave_home_matter::home::{AddError, Removed};
use cave_home_matter::im::Attribute;
use cave_home_matter::link::Link;
use cave_home_matter::store::{FILE_NAME, Store};
use cave_home_matter::tlv::Value;
use cave_home_matter::x509::X509;
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::mpsc;

const ON_OFF: Attribute = at(1, 6, 0);

struct Home {
    hub: Hub,
    network: Network,
    _folder: Folder,
}

impl Home {
    async fn new(trusted: Trusted) -> TestResult<Self> {
        let folder = Folder::new()?;
        let store = Store::open(folder.path())?;
        let network = Network::by_hand();
        let (link, _calls) = Link::open("127.0.0.1:0".parse()?).await?;
        let hub = Hub {
            link,
            network: network.clone(),
            authority: Arc::new(store.authority().clone()),
            us: Arc::new(store.authority().hub()?),
            trusted: Arc::new(trusted),
            patience: Duration::from_secs(1),
        };
        Ok(Self {
            hub,
            network,
            _folder: folder,
        })
    }

    async fn add(&self, digits: &str) -> Result<Added, JoinError> {
        let code = digits.parse().map_err(|_| JoinError::NotFound)?;
        let (calls, _) = mpsc::channel(8);
        self.hub.add(&code, calls).await
    }
}

#[tokio::test]
async fn a_lamp_is_added_with_the_digits_from_its_box() -> TestResult {
    let home = Home::new(Trusted::default()).await?;
    let lamp = Device::start(Memory::lamp()?, &home.network).await?;
    let added = home.add(DIGITS).await?;
    assert_eq!((added.maker, added.product), (0xFFF1, 0x8000));
    assert_eq!(added.findings.maker, Maker::Test);
    assert!(lamp.is_member());
    // The session is one of the home, and the lamp answers in it.
    assert_eq!(added.session.read_one(ON_OFF).await?, Value::Bool(false));
    assert_eq!(lamp.sessions(), (1, 0));
    Ok(())
}

#[tokio::test]
async fn a_lamp_of_a_known_maker_is_known() -> TestResult {
    let memory = Memory::lamp()?;
    let authority = X509::from_der(&memory.product().authority)?;
    let signer = X509::from_der(&memory.product().signer)?;
    let home = Home::new(Trusted::new([authority, signer])).await?;
    let _lamp = Device::start(memory, &home.network).await?;
    let findings = home.add(DIGITS).await?.findings;
    assert_eq!(
        (findings.maker, findings.declaration),
        (Maker::Known, WhoSigned::Known)
    );
    Ok(())
}

#[tokio::test]
async fn a_lamp_that_is_switched_on_a_moment_later_is_found() -> TestResult {
    let home = Home::new(Trusted::default()).await?;
    let network = home.network.clone();
    let memory = Memory::lamp()?;
    let later = tokio::spawn(async move {
        tokio::time::sleep(Duration::from_millis(300)).await;
        Device::start(memory, &network).await
    });
    home.add(DIGITS).await?;
    later.await??;
    Ok(())
}

#[tokio::test]
async fn whoever_adds_nothing_is_told_why() -> TestResult {
    let home = Home::new(Trusted::default()).await?;
    let missing = home.add(DIGITS).await;
    assert!(matches!(missing, Err(JoinError::NotFound)), "{missing:?}");
    let lamp = Device::start(Memory::lamp()?, &home.network).await?;
    // The code of another device that calls itself by the same number.
    let other = home.add("MT:Y.K9042C00KA0648G00").await;
    assert!(other.is_ok(), "{other:?}");
    drop(lamp);
    Ok(())
}

#[tokio::test]
async fn the_code_of_another_device_does_not_open_this_one() -> TestResult {
    let home = Home::new(Trusted::default()).await?;
    let lamp = Device::start(Memory::lamp()?, &home.network).await?;
    let digits = "3497561233";
    let check = cave_home_matter::setup_payload::verhoeff_compute_check(digits);
    let added = home.add(&format!("{digits}{check}")).await;
    assert!(matches!(added, Err(JoinError::OtherCode)), "{added:?}");
    assert!(!lamp.is_member());
    // It is told, and does not wait for an answer that never comes.
    until(|| lamp.was_told() == Some(vec![1, 0, 0, 0, 0, 0, 2, 0])).await?;
    // It still waits for the right one.
    home.add(DIGITS).await?;
    Ok(())
}

/// Whatever goes wrong on the way, the device waits again as if nothing had
/// been: it is told so, and does not have to wait for the end of its patience.
#[tokio::test]
async fn a_device_that_is_not_added_can_be_added_again() -> TestResult {
    let home = Home::new(Trusted::default()).await?;
    let lamp = Device::start(Memory::lamp()?, &home.network).await?;
    let mut count = 0;
    for (cluster, command) in [
        (0x30, 0),
        (0x3E, 0),
        (0x3E, 4),
        (0x3E, 0x0B),
        (0x3E, 6),
        (0x30, 4),
    ] {
        lamp.refuse(cluster, command, 1);
        let added = home.add(DIGITS).await;
        assert!(added.is_err(), "{cluster:#x} {command}");
        assert!(!lamp.is_member(), "{cluster:#x} {command}");
        lamp.refuse(cluster, command, 0);
        count += 1;
        // The first one is the command that would tell it.
        assert_eq!(lamp.tries(), (count, count - 1));
    }
    Ok(())
}

/// A device says in its certificate that it is another product.
#[tokio::test]
async fn a_device_that_contradicts_itself_is_not_added() -> TestResult {
    let home = Home::new(Trusted::default()).await?;
    let mut memory = Memory::lamp()?;
    memory
        .attributes
        .insert(at(0, 0x28, 4), Value::from(0x8001_u16));
    let lamp = Device::start(memory, &home.network).await?;
    let added = home.add(DIGITS).await;
    assert!(matches!(added, Err(JoinError::NotGenuine(_))), "{added:?}");
    assert!(!lamp.is_member());
    Ok(())
}

/// What a household reads has no word of the protocol in it (ADR-007).
#[test]
fn the_sentences_are_for_a_household() {
    for error in [
        JoinError::NotFound,
        JoinError::OtherCode,
        JoinError::NotGenuine(NotGenuine::Signature),
        JoinError::Refused("anything".into()),
        JoinError::Lost,
    ] {
        let text = error.to_string();
        for word in [
            "PASE",
            "CASE",
            "fabric",
            "node",
            "session",
            "certificate",
            "commission",
        ] {
            assert!(
                !text.to_lowercase().contains(&word.to_lowercase()),
                "{text}"
            );
        }
        assert!(text.contains(" — "), "it says what to do: {text}");
    }
}

/// A device that hears too many wrong codes stops listening.
#[tokio::test]
async fn a_wrong_code_is_tried_once() -> TestResult {
    let home = Home::new(Trusted::default()).await?;
    let lamp = Device::start(Memory::lamp()?, &home.network).await?;
    let network = home.network.clone();
    // Something else goes on in the network meanwhile.
    let others = tokio::spawn(async move {
        for number in 0..9 {
            network.announce(
                Kind::Member,
                Announcement {
                    instance: number.to_string(),
                    addresses: vec!["192.0.2.1:5540".parse()?],
                    text: [].into(),
                },
            );
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        Ok::<_, std::net::AddrParseError>(())
    });
    let check = cave_home_matter::setup_payload::verhoeff_compute_check("3497561233");
    let added = home.add(&format!("3497561233{check}")).await;
    assert!(matches!(added, Err(JoinError::OtherCode)), "{added:?}");
    assert_eq!(lamp.tries().0, 1);
    others.await??;
    Ok(())
}

/// What a device has once signed for somebody else could be played back.
#[tokio::test]
async fn a_request_from_before_is_not_taken() -> TestResult {
    let home = Home::new(Trusted::default()).await?;
    let mut memory = Memory::lamp()?;
    memory.habits.insert(Habit::OldRequest);
    let lamp = Device::start(memory, &home.network).await?;
    let added = home.add(DIGITS).await;
    assert!(
        matches!(added, Err(JoinError::NotGenuine(NotGenuine::OldAnswer))),
        "{added:?}"
    );
    assert!(!lamp.is_member());

    let mut memory = lamp.stop().await?;
    memory.habits = [Habit::SignsForOthers].into();
    let lamp = Device::start(memory, &home.network).await?;
    let added = home.add(DIGITS).await;
    assert!(
        matches!(added, Err(JoinError::NotGenuine(NotGenuine::Signature))),
        "{added:?}"
    );
    assert!(!lamp.is_member());
    Ok(())
}

/// Somebody closes the page while the device is being added.
#[tokio::test]
async fn a_lamp_is_in_the_home_even_if_nobody_waits_for_it() -> TestResult {
    let house = House::new().await?;
    let mut memory = Memory::lamp()?;
    memory.habits.insert(Habit::Slow);
    let lamp = Device::start(memory, &house.network).await?;
    // What comes last, and only looks nicer.
    lamp.refuse(0x3E, 9, NO_ANSWER);
    let adding = house.matter.add(DIGITS);
    let joined = until(|| lamp.sessions().0 + lamp.tries().0 > 0);
    tokio::select! {
        added = adding => return Err(format!("too soon: {added:?}").into()),
        joined = joined => joined?,
    }
    house
        .until(|house| house.entities() == ["light.example_lamp"])
        .await?;
    let house = house.restart().await?;
    house.is("light.example_lamp", "off").await
}

/// The disk is full. The device is not left as the member of a home that knows
/// nothing of it.
#[tokio::test]
async fn a_device_the_home_cannot_remember_is_let_go() -> TestResult {
    let house = House::new().await?;
    let lamp = Device::start(Memory::lamp()?, &house.network).await?;
    let folder = house.home.file_path().parent().ok_or("no folder")?;
    // Nobody can write to a file that is a folder.
    let in_the_way = folder.join(format!(".{FILE_NAME}.unfinished"));
    std::fs::create_dir(&in_the_way)?;
    let added = house.matter.add(DIGITS).await;
    assert!(
        matches!(added, Err(AddError::Join(JoinError::NotSaved(_)))),
        "{added:?}"
    );
    assert!(!lamp.is_member() && lamp.has_other_home());
    assert_eq!(house.matter.devices().await, []);
    std::fs::remove_dir(&in_the_way)?;
    // It is as the sentence says.
    house.matter.add(DIGITS).await?;
    assert!(lamp.is_member());
    Ok(())
}

/// A fan is nothing the home knows from Matter yet. Somebody is told so, and
/// can remove it again.
#[tokio::test]
async fn a_device_with_nothing_to_show_can_be_removed() -> TestResult {
    let fan = Memory::new(0xFFF1, 0x8000)?.with(1, &[0x002B], [(0x202, 0, Value::from(0_u8))]);
    let house = House::new().await?;
    let device = Device::start(fan, &house.network).await?;
    let added = house.matter.add(DIGITS).await?;
    assert_eq!(added.entities, Vec::<String>::new());
    let warning = added.warning.unwrap_or_default();
    assert!(warning.contains("nothing of it"), "{warning}");
    assert_eq!(added.name, "Example Lamp");
    let all = house.matter.devices().await;
    let ids: Vec<_> = all.iter().map(|one| one.id.clone()).collect();
    assert_eq!(ids, std::slice::from_ref(&added.id));
    let removed = house.matter.remove_device(&added.id).await?;
    assert_eq!(removed, Removed::Everywhere);
    assert!(!device.is_member());
    assert!(house.matter.remove_device(&added.id).await.is_err());
    assert!(house.matter.remove_device("lamp").await.is_err());
    Ok(())
}

/// The device belongs to the home, and its last word about that gets lost.
#[tokio::test]
async fn a_lost_last_answer_is_asked_for_again() -> TestResult {
    let house = House::new().await?;
    let mut memory = Memory::lamp()?;
    memory.habits.insert(Habit::LosesLastAnswer);
    let lamp = Device::start(memory, &house.network).await?;
    let added = house.matter.add(DIGITS).await?;
    assert_eq!(added.entities, ["light.example_lamp"]);
    assert!(lamp.is_member());
    Ok(())
}

/// It says nothing at the end, but takes note that nobody goes on.
#[tokio::test]
async fn a_device_that_does_not_finish_is_not_in_the_home() -> TestResult {
    let house = House::new().await?;
    let lamp = Device::start(Memory::lamp()?, &house.network).await?;
    lamp.refuse(0x30, 4, NO_ANSWER);
    let added = house.matter.add(DIGITS).await;
    assert!(
        matches!(added, Err(AddError::Join(JoinError::Lost))),
        "{added:?}"
    );
    assert!(!lamp.is_member());
    assert_eq!(house.matter.devices().await, []);
    lamp.refuse(0x30, 4, 0);
    house.matter.add(DIGITS).await?;
    assert!(lamp.is_member());
    Ok(())
}

/// The terms of a maker are between him and whoever buys his device, so the
/// home does not agree to them. It says where that is done.
#[tokio::test]
async fn a_device_with_terms_is_not_in_the_home_before_somebody_agrees() -> TestResult {
    let house = House::new().await?;
    let mut memory = Memory::lamp()?;
    memory.habits.insert(Habit::WantsConsent);
    let lamp = Device::start(memory, &house.network).await?;
    let added = house.matter.add(DIGITS).await;
    let text = added.err().ok_or("it was added")?.to_string();
    assert!(text.contains("app of its maker"), "{text}");
    assert!(!lamp.is_member());
    assert_eq!(house.matter.devices().await, []);
    Ok(())
}

/// To switch it off and on helps with neither of these.
#[tokio::test]
async fn a_device_that_takes_no_other_home_says_why() -> TestResult {
    for (why, words) in [(5, "as many homes"), (9, "belongs to your home already")] {
        let house = House::new().await?;
        let mut memory = Memory::lamp()?;
        memory.has_no_room_for_us = Some(why);
        let lamp = Device::start(memory, &house.network).await?;
        let added = house.matter.add(DIGITS).await;
        let text = added.err().ok_or("it was added")?.to_string();
        assert!(text.contains(words), "{text}");
        assert!(text.contains("reset"), "{text}");
        assert!(!text.contains("switch it off"), "{text}");
        assert!(!lamp.is_member());
    }
    Ok(())
}

/// Whoever adds a second device can be told that he has to wait.
#[tokio::test]
async fn one_device_is_added_after_the_other() -> TestResult {
    let house = House::new().await?;
    assert!(!house.matter.is_adding());
    let mut memory = Memory::lamp()?;
    memory.habits.insert(Habit::Slow);
    let _lamp = Device::start(memory, &house.network).await?;
    let adding = house.matter.add(DIGITS);
    let (added, seen) = tokio::join!(adding, until(|| house.matter.is_adding()));
    added?;
    seen?;
    assert!(!house.matter.is_adding());
    Ok(())
}

/// The network fails at the very end, so nobody knows how it went. The home
/// remembers the device, and has it when it answers.
#[tokio::test]
async fn a_device_that_may_belong_to_the_home_is_not_forgotten() -> TestResult {
    let relay = Relay::new().await?;
    let house = House::new().await?;
    let mut memory = Memory::lamp()?;
    memory.seen_at = Some(relay.address);
    memory.habits.insert(Habit::LosesLastAnswer);
    let lamp = Device::start(memory, &house.network).await?;
    relay.leads_to(lamp.address()?);
    let cut = async {
        until(|| lamp.is_member()).await?;
        relay.cut(true);
        TestResult::Ok(())
    };
    let (added, cut) = tokio::join!(house.matter.add(DIGITS), cut);
    cut?;
    assert!(
        matches!(added, Err(AddError::Join(JoinError::Unsure))),
        "{added:?}"
    );
    assert_eq!(house.matter.devices().await.len(), 1);
    relay.cut(false);
    house.is("light.example_lamp", "off").await
}

/// The lamp is new and has no time to say whether it is on. That is not to say
/// that the home does not know lamps.
#[tokio::test]
async fn a_new_device_that_is_busy_shows_up_later() -> TestResult {
    let house = House::new().await?;
    let lamp = Device::start(Memory::lamp()?, &house.network).await?;
    lamp.hide(at(1, 6, 0));
    let added = house.matter.add(DIGITS).await?;
    assert_eq!(added.entities, Vec::<String>::new());
    let warning = added.warning.unwrap_or_default();
    assert!(!warning.contains("does not know this kind"), "{warning}");
    assert!(warning.contains("in some minutes"), "{warning}");
    lamp.hide_nothing();
    house.is("light.example_lamp", "off").await
}

/// Its last word gets lost, and when it is asked again it has no time. It
/// belongs to the home by then.
#[tokio::test]
async fn a_device_that_is_busy_at_the_end_is_not_forgotten() -> TestResult {
    let house = House::new().await?;
    let mut memory = Memory::lamp()?;
    memory.habits.insert(Habit::LosesLastAnswer);
    memory.habits.insert(Habit::BusyAfterThat);
    let lamp = Device::start(memory, &house.network).await?;
    let added = house.matter.add(DIGITS).await;
    assert!(
        matches!(added, Err(AddError::Join(JoinError::Unsure))),
        "{added:?}"
    );
    assert!(lamp.is_member());
    house.is("light.example_lamp", "off").await
}
