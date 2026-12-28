// SPDX-License-Identifier: Apache-2.0
//! A Z-Wave stick, played by `cave-home-zwave-stick`: how it starts, what it
//! says, and what goes wrong with it.

use std::time::{Duration, Instant};

use cave_home_zwave::serial::stick::NewsOfStick;
use cave_home_zwave::serial::{Cast, News, Outcome, Patience, Port, Stick, StickError};
use cave_home_zwave_stick::{Air, Comeback, Fault, Stick as Imitated, World};
use tokio::time::timeout;

type TestError = Box<dyn std::error::Error + Send + Sync>;
type TestResult = Result<(), TestError>;

const WAIT: Duration = Duration::from_secs(20);
/// A lamp.
const LAMP: u8 = 5;
/// "On" for it.
const ON: [u8; 3] = [0x25, 0x01, 0xFF];

const PATIENCE: Patience = Patience {
    answer: Duration::from_millis(1500),
    abort: Duration::from_millis(300),
    report: Duration::from_millis(600),
    restart: Duration::from_millis(300),
    started: Duration::from_millis(500),
    again: Duration::from_millis(20),
};

fn port(stick: &Imitated) -> Port {
    Port::from_text(&format!("tcp://{}", stick.address))
}

async fn start(stick: &Imitated) -> Result<(Stick, NewsOfStick), StickError> {
    let port = port(stick);
    let start = Stick::start(&port, PATIENCE);
    timeout(WAIT, start)
        .await
        .unwrap_or(Err(StickError::Silent))
}

fn world() -> World {
    let mut world = World::default();
    world.nodes.insert(LAMP, Air::Free);
    world.nodes.insert(232, Air::Free);
    world
}

async fn next(news: &mut NewsOfStick) -> Result<Option<News>, TestError> {
    Ok(timeout(WAIT, news.next()).await?)
}

#[tokio::test]
async fn a_stick_says_what_it_is() -> TestResult {
    let imitated = Imitated::new(world()).await?;
    let (stick, _news) = start(&imitated).await?;
    let info = stick.info();
    assert_eq!((info.home_id, info.own_node), (0xC0FF_EE01, 1));
    assert_eq!(info.nodes, [1, LAMP, 232]);
    assert_eq!(info.version, (7, 23, 2));
    assert_eq!(info.product, (0x0086, 0x0001, 0x005A));
    assert!(info.is_primary);
    assert!(info.knows(0x13) && !info.knows(0x14));
    imitated.with(|world| {
        assert_eq!((world.restarts, world.connections), (1, 1));
        assert_eq!(world.octets, 1);
        // The one with which the home begins.
        assert_eq!(world.not_taken, 1);
        assert!(world.taken > 8, "{}", world.taken);
    });
    Ok(())
}

/// node-zwave-js 15.34.1 has given the same stick the same orders, with these
/// octets. It asked for the version of the library and the region as well.
#[tokio::test]
async fn a_new_network_begins_as_with_the_original() -> TestResult {
    let imitated = Imitated::new(world()).await?;
    let (stick, _news) = start(&imitated).await?;
    let expected: [(u8, &[u8]); 13] = [
        (0x07, &[]),
        (0x02, &[]),
        (0x09, &[]),
        (
            0x03,
            &[1, 1, 0, 8, 0x5E, 0x98, 0x9F, 0x55, 0x6C, 0x56, 0x8F, 0x74],
        ),
        (0x08, &[]),
        (0x0B, &[0x01]),
        (0x0B, &[0x80, 0x01]),
        (0x20, &[]),
        (0x0B, &[0x02, 0xFF]),
        (0x05, &[]),
        (0x56, &[]),
        // The last is the number of this order.
        (0x54, &[1, 1, 0x25, 1, 1]),
        (0x13, &[LAMP, 3, 0x25, 0x01, 0xFF, 0x25, 2]),
    ];
    stick.send(LAMP, &ON).await?;
    let orders = imitated.with(|world| world.orders.clone());
    let orders: Vec<(u8, &[u8])> = orders
        .iter()
        .map(|(function, payload)| (*function, payload.as_slice()))
        .collect();
    assert_eq!(orders, expected);
    Ok(())
}

/// The bits of the settings stood one place too high once, and older software
/// has its version only in words.
#[tokio::test]
async fn older_software_is_understood() -> TestResult {
    for version in [[7, 18, 1], [7, 19, 0], [7, 19, 1], [8, 0, 0]] {
        for has_numbers in [true, false] {
            let mut world = world();
            world.version = version;
            if !has_numbers {
                world.functions.retain(|function| *function != 0x09);
            }
            let imitated = Imitated::new(world).await?;
            let (stick, _news) = start(&imitated).await?;
            let [major, minor, patch] = version;
            let patch = if has_numbers { patch } else { 0 };
            assert_eq!(stick.info().version, (major, minor, patch));
            // Whoever reads the bits one place wrong does not find this setting.
            if version != [7, 19, 1] || has_numbers {
                let short_numbers = (0x0B, vec![0x80, 0x01]);
                let is_set = imitated.with(|world| world.orders.contains(&short_numbers));
                assert!(is_set, "{version:?}");
            }
        }
    }
    Ok(())
}

/// A stick of the 500 series may not come back from a restart.
#[tokio::test]
async fn a_very_old_stick_is_not_restarted() -> TestResult {
    let mut world = world();
    world.version = [6, 81, 0];
    world.octets = 1;
    world.functions.retain(|function| *function != 0x0B);
    let imitated = Imitated::new(world).await?;
    let (stick, _news) = start(&imitated).await?;
    assert_eq!(stick.info().home_id, 0xC0FF_EE01);
    assert_eq!(imitated.with(|world| world.restarts), 0);
    Ok(())
}

#[tokio::test]
async fn a_network_has_one_that_keeps_its_list() -> TestResult {
    // Role, keeper, devices, and who keeps the list then.
    for (role, keeper, lamp, after) in [
        // A new network.
        (0x28, 0, false, 1),
        // A network that somebody keeps, or this stick already.
        (0x28, LAMP, true, LAMP),
        (0x38, 1, false, 1),
        // The keeper is not there any more.
        (0x08, 77, true, 1),
        // An old network without one stays as it is.
        (0x08, 0, true, 0),
        (0x2C, 0, false, 0),
        // Another controller lets devices in.
        (0x29, 0, false, 0),
    ] {
        let mut world = World::default();
        (world.role, world.keeper) = (role, keeper);
        if lamp {
            world.nodes.insert(LAMP, Air::Free);
        }
        let imitated = Imitated::new(world).await?;
        let (stick, _news) = start(&imitated).await?;
        assert_eq!(stick.info().is_primary, role & 1 == 0);
        let found = imitated.with(|world| world.keeper);
        assert_eq!(found, after, "{role:#x} {keeper} {lamp}");
    }
    Ok(())
}

#[tokio::test]
async fn nobody_at_the_port_is_told() -> TestResult {
    let mut world = world();
    world.fault = Some(Fault::Deaf);
    let deaf = Imitated::new(world).await?;
    let begin = Instant::now();
    assert_eq!(start(&deaf).await.err(), Some(StickError::Silent));
    // Four times, as the guide wants it.
    assert!(begin.elapsed() > Duration::from_millis(6400));
    let gone = Imitated::new(World::default()).await?;
    gone.with(|world| world.plugged = false);
    assert_eq!(start(&gone).await.err(), Some(StickError::Gone));
    let nothing = Stick::start(&Port::from_text("/dev/there-is-no-stick"), PATIENCE).await;
    assert_eq!(nothing.err(), Some(StickError::Gone));
    Ok(())
}

#[tokio::test]
async fn a_stick_that_takes_an_order_and_does_not_answer_is_stuck() -> TestResult {
    let mut world = world();
    world.fault = Some(Fault::NoAnswerTo(0x20));
    let imitated = Imitated::new(world).await?;
    assert_eq!(start(&imitated).await.err(), Some(StickError::Silent));
    Ok(())
}

#[tokio::test]
async fn a_line_that_damages_things_is_no_reason_to_give_up() -> TestResult {
    for fault in [Fault::Collides(2), Fault::Mishears(2), Fault::Garbles(3)] {
        let mut world = world();
        world.fault = Some(fault);
        let imitated = Imitated::new(world).await?;
        let (stick, _news) = start(&imitated).await?;
        assert_eq!(stick.info().nodes, [1, LAMP, 232], "{fault:?}");
        if fault == Fault::Garbles(3) {
            assert_eq!(imitated.with(|world| world.not_taken), 1 + 3);
        }
    }
    Ok(())
}

#[tokio::test]
async fn a_stick_comes_back_from_a_restart() -> TestResult {
    for (comeback, connections) in [
        (Comeback::Announced, 1),
        (Comeback::Silent, 1),
        (Comeback::Vanishes, 2),
    ] {
        let mut world = world();
        world.comeback = comeback;
        let imitated = Imitated::new(world).await?;
        let (stick, _news) = start(&imitated).await?;
        assert_eq!(stick.info().home_id, 0xC0FF_EE01);
        assert_eq!(stick.send(LAMP, &ON).await?, Outcome::Arrived);
        let found = imitated.with(|world| (world.restarts, world.connections));
        assert_eq!(found, (1, connections), "{comeback:?}");
    }
    let mut world = world();
    world.comeback = Comeback::Leaves;
    let imitated = Imitated::new(world).await?;
    assert!(start(&imitated).await.is_err());
    Ok(())
}

#[tokio::test]
async fn a_command_reaches_its_device() -> TestResult {
    let imitated = Imitated::new(world()).await?;
    let (stick, _news) = start(&imitated).await?;
    for _ in 0..300 {
        assert_eq!(stick.send(LAMP, &ON).await?, Outcome::Arrived);
    }
    imitated.with(|world| {
        assert_eq!(world.arrived.len(), 300);
        assert!(
            world
                .arrived
                .iter()
                .all(|sent| *sent == (LAMP, ON.to_vec()))
        );
        // The numbers of the reports are never 0.
        let numbers = world
            .orders
            .iter()
            .filter(|(function, _)| *function == 0x13);
        assert!(
            numbers
                .clone()
                .all(|(_, payload)| payload.last() != Some(&0))
        );
    });
    // What does not fit is not sent.
    let long = stick.send(LAMP, &[0; 249]).await;
    assert_eq!(long, Err(StickError::Refused));
    assert_eq!(stick.send(LAMP, &[0; 300]).await, Err(StickError::Refused));
    assert_eq!(stick.send(LAMP, &[0; 248]).await, Ok(Outcome::Arrived));
    Ok(())
}

#[tokio::test]
async fn a_command_that_gets_lost_is_sent_again() -> TestResult {
    let imitated = Imitated::new(world()).await?;
    let (stick, _news) = start(&imitated).await?;
    let sent = |imitated: &Imitated| {
        imitated.with(|world| {
            let sent = world
                .orders
                .iter()
                .filter(|(function, _)| *function == 0x13);
            let count = sent.count();
            world.orders.clear();
            count
        })
    };
    for (air, outcome, count) in [
        (Air::Lost(2), Outcome::Arrived, 3),
        (Air::Lost(3), Outcome::NoAnswer, 3),
        (Air::Noisy(4), Outcome::Arrived, 5),
        (Air::Noisy(5), Outcome::NotSent, 5),
    ] {
        imitated.with(|world| world.nodes.insert(LAMP, air));
        assert_eq!(stick.send(LAMP, &ON).await?, outcome, "{air:?}");
        assert_eq!(sent(&imitated), count, "{air:?}");
    }
    imitated.with(|world| {
        world.nodes.insert(LAMP, Air::Free);
        world.fault = Some(Fault::IsFull(2));
    });
    assert_eq!(stick.send(LAMP, &ON).await?, Outcome::Arrived);
    assert_eq!(sent(&imitated), 3);
    // Nobody has this number.
    assert_eq!(stick.send(9, &ON).await?, Outcome::NoAnswer);
    Ok(())
}

#[tokio::test]
async fn a_command_without_a_report_is_taken_back() -> TestResult {
    let imitated = Imitated::new(world()).await?;
    let (stick, mut news) = start(&imitated).await?;
    imitated.with(|world| world.fault = Some(Fault::NoReport));
    let begin = Instant::now();
    assert_eq!(stick.send(LAMP, &ON).await, Err(StickError::Silent));
    assert!(begin.elapsed() >= PATIENCE.report);
    let taken_back = imitated.with(|world| {
        let orders = world.orders.iter();
        orders.filter(|(function, _)| *function == 0x16).count()
    });
    assert_eq!(taken_back, 1);
    // It is stuck, so it has to be started again.
    assert_eq!(next(&mut news).await?, None);
    assert_eq!(stick.send(LAMP, &ON).await, Err(StickError::Gone));
    Ok(())
}

#[tokio::test]
async fn a_stick_that_is_pulled_out_is_gone() -> TestResult {
    let imitated = Imitated::new(world()).await?;
    let (stick, mut news) = start(&imitated).await?;
    imitated.with(|world| world.fault = Some(Fault::NoReport));
    let waiting = tokio::spawn({
        let stick = stick.clone();
        async move { stick.send(LAMP, &ON).await }
    });
    timeout(WAIT, async {
        while imitated.with(|world| world.orders.last().map(|order| order.0) != Some(0x13)) {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await?;
    imitated.with(|world| world.plugged = false);
    assert_eq!(timeout(WAIT, waiting).await??, Err(StickError::Gone));
    assert_eq!(next(&mut news).await?, None);
    assert_eq!(stick.send(LAMP, &ON).await, Err(StickError::Gone));
    // Put in again, it starts.
    imitated.with(|world| {
        world.plugged = true;
        world.fault = None;
    });
    let (stick, _news) = start(&imitated).await?;
    assert_eq!(stick.send(LAMP, &ON).await?, Outcome::Arrived);
    Ok(())
}

#[tokio::test]
async fn devices_say_something_at_any_time() -> TestResult {
    let imitated = Imitated::new(world()).await?;
    let (stick, mut news) = start(&imitated).await?;
    let said = |from, cast, command: &[u8]| {
        Some(News::Command {
            from,
            cast,
            command: command.to_vec(),
        })
    };
    imitated.with(|world| {
        // On its way through other devices.
        world.say_with(0x01, LAMP, &[0x25, 0x03, 0xFF]);
        world.say_with(0x04, LAMP, &[0x20, 0x01, 0x00]);
        world.say_with(0x08, 232, &[0x20, 0x01, 0xFF]);
        // For somebody else, of another home, and cut off.
        world.say_with(0x40, LAMP, &[0x20, 0x01, 0x01]);
        world.say_with(0x80, LAMP, &[0x20, 0x01, 0x02]);
        world.news(0x04, &[0x00, LAMP, 9, 0x20]);
        // The longer form: the number of the home comes first.
        world.news(0xA8, &[0x00, 1, LAMP, 2, 0x80, 0x02, 0, 0xC4]);
        world.news(0x49, &[0x84, LAMP, 0]);
    });
    let on = said(LAMP, Cast::Single, &[0x25, 0x03, 0xFF]);
    assert_eq!(next(&mut news).await?, on);
    let off = said(LAMP, Cast::Broad, &[0x20, 0x01, 0x00]);
    assert_eq!(next(&mut news).await?, off);
    let far = said(232, Cast::Multi, &[0x20, 0x01, 0xFF]);
    assert_eq!(next(&mut news).await?, far);
    let battery = said(LAMP, Cast::Single, &[0x80, 0x02]);
    assert_eq!(next(&mut news).await?, battery);
    let Some(News::Other(other)) = next(&mut news).await? else {
        return Err("no news".into());
    };
    assert_eq!((other.function, other.payload), (0x49, vec![0x84, LAMP, 0]));
    // While a command is on its way as well.
    imitated.with(|world| world.fault = Some(Fault::NoReport));
    let sending = stick.send(LAMP, &ON);
    let saying = async {
        imitated.with(|world| world.say(LAMP, &[0x25, 0x03, 0x00]));
        next(&mut news).await
    };
    let (sent, heard) = tokio::join!(sending, saying);
    assert_eq!(sent, Err(StickError::Silent));
    let is_off = said(LAMP, Cast::Single, &[0x25, 0x03, 0x00]);
    assert_eq!(heard?, is_off);
    Ok(())
}

#[tokio::test]
async fn a_stick_that_starts_afresh_says_so() -> TestResult {
    let imitated = Imitated::new(world()).await?;
    let (_stick, mut news) = start(&imitated).await?;
    imitated.with(World::restart_by_itself);
    assert_eq!(next(&mut news).await?, Some(News::Restarted));
    Ok(())
}

#[tokio::test]
async fn many_can_speak_at_once() -> TestResult {
    let imitated = Imitated::new(world()).await?;
    let (stick, _news) = start(&imitated).await?;
    // The next one waits until it is known what has become of the last.
    imitated.with(|world| {
        world.is_slow = true;
        world.restart = Duration::from_millis(5);
    });
    let mut all = tokio::task::JoinSet::new();
    for number in 0..40 {
        let stick = stick.clone();
        all.spawn(async move { stick.send(LAMP, &[0x26, 0x01, number]).await });
    }
    while let Some(sent) = timeout(WAIT, all.join_next()).await? {
        assert_eq!(sent?, Ok(Outcome::Arrived));
    }
    let mut arrived = imitated.with(|world| std::mem::take(&mut world.arrived));
    arrived.sort();
    let expected = (0..40).map(|number| (LAMP, vec![0x26, 0x01, number]));
    assert!(arrived.into_iter().eq(expected));
    Ok(())
}

/// Nobody has a connection open that nobody uses.
#[tokio::test]
async fn the_line_ends_with_the_last_one_who_uses_it() -> TestResult {
    let imitated = Imitated::new(world()).await?;
    let (stick, mut news) = start(&imitated).await?;
    let second = stick.clone();
    drop(stick);
    assert_eq!(second.send(LAMP, &ON).await?, Outcome::Arrived);
    drop(second);
    assert_eq!(next(&mut news).await?, None);
    let (_stick, _news) = start(&imitated).await?;
    assert_eq!(imitated.with(|world| world.connections), 2);
    Ok(())
}
