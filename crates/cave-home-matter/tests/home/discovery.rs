// SPDX-License-Identifier: Apache-2.0
//! Finding devices in the network of the home (Matter core specification, 4.3).

use crate::TestResult;
use cave_home_matter::codes::{Discriminator, SetupCode};
use cave_home_matter::discovery::{Announcement, Kind, Network};
use mdns_sd::{IfKind, ServiceDaemon, ServiceInfo};
use std::collections::BTreeMap;
use std::time::Duration;
use tokio::time::timeout;

fn waiting(instance: &str, text: &[(&str, &str)]) -> Announcement {
    let text = text
        .iter()
        .map(|(name, value)| ((*name).into(), (*value).into()));
    Announcement {
        instance: instance.into(),
        addresses: vec![([127, 0, 0, 1], 5540).into()],
        text: text.collect(),
    }
}

const fn code(discriminator: Discriminator, maker: Option<(u16, u16)>) -> SetupCode {
    SetupCode {
        passcode: 1,
        discriminator,
        maker,
    }
}

#[test]
fn a_device_is_found_by_what_its_code_says() {
    let network = Network::by_hand();
    let lamp = [("D", "3840"), ("CM", "1"), ("VP", "65521+32768")];
    network.announce(Kind::Waiting, waiting("AA", &lamp));
    // Another one, and one that is there and does not want to be added.
    network.announce(Kind::Waiting, waiting("BB", &[("D", "100"), ("CM", "2")]));
    network.announce(Kind::Waiting, waiting("CC", &[("D", "3841"), ("CM", "0")]));
    let found = |code: SetupCode| -> Vec<String> {
        let found = network.waiting(&code);
        found.into_iter().map(|one| one.instance).collect()
    };
    assert_eq!(found(code(Discriminator::Long(3840), None)), ["AA"]);
    assert_eq!(found(code(Discriminator::Short(15), None)), ["AA"]);
    assert_eq!(
        found(code(Discriminator::Long(3841), None)),
        Vec::<String>::new()
    );
    assert_eq!(found(code(Discriminator::Long(100), None)), ["BB"]);
    // The long code says the maker as well.
    let maker = |product| code(Discriminator::Short(15), Some((65_521, product)));
    assert_eq!(found(maker(32_768)), ["AA"]);
    assert_eq!(found(maker(32_769)), Vec::<String>::new());
    // A device need not say who has made it.
    let by_maker = code(Discriminator::Long(100), Some((1, 2)));
    assert_eq!(found(by_maker), ["BB"]);
    network.is_gone(Kind::Waiting, "AA");
    assert_eq!(
        found(code(Discriminator::Long(3840), None)),
        Vec::<String>::new()
    );
}

#[test]
fn a_device_says_how_fast_it_answers() {
    let timing = |text: &[(&str, &str)]| waiting("AA", text).timing();
    assert_eq!(timing(&[]).idle_ms, 500);
    assert_eq!(timing(&[]).active_ms, 300);
    let slow = timing(&[("SII", "5000"), ("SAI", "800"), ("SAT", "1000")]);
    assert_eq!(
        (slow.idle_ms, slow.active_ms, slow.threshold_ms),
        (5000, 800, 1000)
    );
    // Everybody can say this, so nobody waits for long, or for nonsense.
    assert_eq!(timing(&[("SII", "99999999")]).idle_ms, 5000);
    assert_eq!(timing(&[("SII", "soon")]).idle_ms, 500);
}

/// An address that every device in the network can use comes before one that
/// only works at one end of a cable.
#[test]
fn addresses_are_tried_in_a_sensible_order() -> TestResult {
    let mut one = waiting("AA", &[]);
    one.addresses = vec![
        "[fe80::1%2]:5540".parse()?,
        "192.0.2.7:5540".parse()?,
        "[2001:db8::7]:5540".parse()?,
        "[fd00::7]:5540".parse()?,
    ];
    let order: Vec<_> = one.in_order().iter().map(ToString::to_string).collect();
    assert_eq!(
        order,
        [
            "[2001:db8::7]:5540",
            "[fd00::7]:5540",
            "192.0.2.7:5540",
            "[fe80::1%2]:5540"
        ]
    );
    Ok(())
}

/// The only test that uses the network protocol itself, on the loopback of this
/// computer.
#[tokio::test]
async fn a_device_is_found_over_the_network() -> TestResult {
    let device = ServiceDaemon::new()?;
    device.disable_interface(IfKind::All)?;
    device.enable_interface(IfKind::LoopbackV4)?;
    let instance = format!("{:016X}", rand::random::<u64>());
    let text = [("D", "1234"), ("CM", "1"), ("SII", "700")];
    let service = |kind: &str| {
        let host = format!("{instance}.local.");
        ServiceInfo::new(kind, &instance, &host, "127.0.0.1", 5541, &text[..])
    };
    device.register(service("_matterc._udp.local.")?)?;
    device.register(service("_matter._tcp.local.")?)?;

    let network = Network::on(IfKind::LoopbackV4)?;
    let mut changes = network.changes();
    let code = code(Discriminator::Long(1234), None);
    let found = timeout(Duration::from_secs(20), async {
        loop {
            let mine = |one: &Announcement| one.instance == instance;
            let waiting = network.waiting(&code).into_iter().find(mine);
            if let Some(both) = waiting.zip(network.member(&instance)) {
                return Ok::<_, crate::TestError>(both);
            }
            changes.changed().await?;
        }
    });
    let (waiting, member) = found.await??;
    assert_eq!(waiting.addresses, [([127, 0, 0, 1], 5541).into()]);
    assert_eq!(member.addresses, waiting.addresses);
    assert_eq!(waiting.timing().idle_ms, 700);
    assert!(member.text.contains_key("SII"));
    assert_eq!(BTreeMap::from_iter(waiting.text.clone()).len(), 3);

    let fullname = format!("{instance}._matter._tcp.local.");
    device.unregister(&fullname)?;
    timeout(Duration::from_secs(20), async {
        while network.member(&instance).is_some() {
            changes.changed().await?;
        }
        Ok::<_, crate::TestError>(())
    })
    .await??;
    device.shutdown()?;
    Ok(())
}

/// Everybody can announce something, so there is an end to it.
#[test]
fn there_is_room_for_so_many_devices() {
    let network = Network::by_hand();
    let text = [("D", "3840"), ("CM", "1")];
    for number in 0..1100 {
        network.announce(Kind::Waiting, waiting(&format!("{number:04}"), &text));
    }
    assert_eq!(network.changes().borrow().len(), 1024);
    // Those that belong to a home have a room of their own.
    network.announce(Kind::Member, waiting("AA", &[]));
    assert!(network.member("AA").is_some());
    // One that is known can still say something new.
    network.announce(Kind::Waiting, waiting("0007", &[("D", "9"), ("CM", "1")]));
    let found = network.waiting(&code(Discriminator::Long(9), None));
    assert_eq!(found.len(), 1);
}
