// SPDX-License-Identifier: Apache-2.0
//! Somebody types the digits from the box, and the device is in the home.

use crate::TestResult;
use crate::device::{DIGITS, Device, Memory, at};
use crate::support::Folder;
use cave_home_matter::attestation::{Maker, NotGenuine, Trusted, WhoSigned};
use cave_home_matter::commissioner::{Added, Hub, JoinError};
use cave_home_matter::discovery::{Announcement, Kind, Network};
use cave_home_matter::im::Attribute;
use cave_home_matter::link::Link;
use cave_home_matter::store::Store;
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
    memory.has_old_request = true;
    let lamp = Device::start(memory, &home.network).await?;
    let added = home.add(DIGITS).await;
    assert!(
        matches!(added, Err(JoinError::NotGenuine(NotGenuine::OldAnswer))),
        "{added:?}"
    );
    assert!(!lamp.is_member());

    let mut memory = lamp.stop().await?;
    memory.has_old_request = false;
    memory.signs_for_others = true;
    let lamp = Device::start(memory, &home.network).await?;
    let added = home.add(DIGITS).await;
    assert!(
        matches!(added, Err(JoinError::NotGenuine(NotGenuine::Signature))),
        "{added:?}"
    );
    assert!(!lamp.is_member());
    Ok(())
}
