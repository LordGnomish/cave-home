// SPDX-License-Identifier: Apache-2.0
//! What a person has to know and only the log can say: one sentence, with the
//! address of the device, what is the matter and what to do.

use crate::node::{Setup, Wire};
use crate::support::{Hub, Log, Scratch, TestError, TestResult, at, with_key};
use cave_home_esphome::adapter::{DeviceConfig, MAX_THINGS, Password};
use cave_home_esphome::messages::*;
use serde_json::json;
use tokio::net::TcpListener;

const KEY: [u8; 32] = [65; 32];
/// The same as the settings of the device show it.
const KEY_AS_TEXT: &str = "QUFBQUFBQUFBQUFBQUFBQUFBQUFBQUFBQUFBQUFBQUE=";

fn setup() -> Setup {
    Setup::new("garage-node", "Garage", "00:00:5E:00:53:27").with(&ListEntitiesSwitchResponse {
        key: 1,
        ..Default::default()
    })
}

/// The one line in the log about a device that the home cannot show.
async fn said(config: DeviceConfig) -> Result<String, TestError> {
    let (log, _listening) = Log::new();
    let scratch = Scratch::new()?;
    let hub = Hub::start(&scratch, vec![config])?;
    let line = log.line(1).await?;
    assert_eq!(hub.ids(), [""; 0]);
    hub.stop().await?;
    log.line(1).await?;
    Ok(line)
}

#[tokio::test]
async fn a_device_that_needs_a_key_or_has_another_one() -> TestResult {
    let node = setup().with_key(KEY).plug_in().await?;
    assert_eq!(
        said(with_key(&node, [66; 32])).await?,
        "the device at `127.0.0.1` has another key than your home has for it; copy the key from \
         the settings of the device once more"
    );
    // The key is not in the log, whoever writes the settings into it.
    let config = with_key(&node, KEY);
    assert_eq!(config.key, Some(KEY_AS_TEXT.parse()?));
    let shown = format!("{config:?}");
    assert!(shown.contains("key: Some(Key(..))"), "{shown}");
    Ok(())
}

/// Some devices answer in their own way when nobody has told them the key.
#[tokio::test]
async fn a_device_that_answers_with_an_encrypted_message() -> TestResult {
    let config = answering(|mut wire| async move { wire.raw(&[1, 0, 0]).await }).await?;
    assert_eq!(
        said(config).await?,
        "the device at `127.0.0.1` only speaks to those who have its key; copy the key from the \
         settings of the device"
    );
    Ok(())
}

/// The home never goes on in the clear.
#[tokio::test]
async fn a_device_without_the_key_that_it_should_have() -> TestResult {
    let config = answering(|mut wire| async move {
        let hello = HelloResponse {
            api_version_major: 1,
            api_version_minor: 21,
            ..Default::default()
        };
        wire.send(&[hello.body()]).await
    })
    .await?;
    let config = DeviceConfig {
        key: Some(KEY.into()),
        ..config
    };
    assert_eq!(
        said(config).await?,
        "the device at `127.0.0.1` has no key, but your home has one for it, so the two do not \
         speak; give the device its key, or remove the one your home has"
    );
    Ok(())
}

#[tokio::test]
async fn a_device_with_another_password() -> TestResult {
    let mut setup = setup();
    setup.password = Some("open please".into());
    let node = setup.plug_in().await?;
    let wrong = DeviceConfig {
        password: Some(Password::from("open now".to_owned())),
        ..at(&node)
    };
    let expected = "the device at `127.0.0.1` has another password than your home has for it; \
                    copy the password from the settings of the device once more";
    assert_eq!(said(wrong).await?, expected);
    assert_eq!(said(at(&node)).await?, expected);

    let scratch = Scratch::new()?;
    let right = DeviceConfig {
        password: Some(Password::from("open please".to_owned())),
        ..at(&node)
    };
    let hub = Hub::start(&scratch, vec![right])?;
    hub.until_it_is("switch.garage", "unknown").await?;
    hub.stop().await
}

/// No lock with `ESPHome` that somebody has was ever recorded, so it is in the
/// home only when somebody asks for it. One from before stays until somebody says
/// no, because rules go by it. The rest of the device is there.
#[tokio::test]
async fn a_lock_is_left_out_unless_somebody_asks_for_it() -> TestResult {
    let scratch = Scratch::new()?;
    let lock = |key, name: &str| ListEntitiesLockResponse {
        key,
        object_id: name.into(),
        name: name.into(),
        ..Default::default()
    };
    let setup = setup().with(&lock(2, "gate")).with(&lock(3, "vault"));
    let node = setup.plug_in().await?;
    let hub = Hub::start(&scratch, vec![at(&node)])?;
    hub.until_it_is("lock.garage_gate", "unknown").await?;
    hub.stop().await?;

    let old = "the device at `127.0.0.1` has a lock that was in your home before, so it stays: locks \
               with ESPHome have not been tried with a real one yet; write `locks: true` next to \
               the address of the device if you want it, and `locks: false` if not";
    let new = "the device at `127.0.0.1` has a lock, and your home does not show it: locks with \
               ESPHome have not been tried with a real one yet; if you want it all the same, write \
               `locks: true` next to the address of the device";
    let all = ["lock.garage_gate", "lock.garage_vault", "switch.garage"];
    for (locks, ids, said) in [
        (None, &all[..], vec![old]),
        // Those from before are not there any more.
        (Some(false), &all[2..], vec![]),
        (None, &all[2..], vec![new]),
    ] {
        let (log, _listening) = Log::new();
        let config = DeviceConfig { locks, ..at(&node) };
        let hub = Hub::start(&scratch, vec![config])?;
        hub.until_it_is("switch.garage", "unknown").await?;
        assert_eq!(hub.ids(), ids, "{locks:?}");
        assert_eq!(log.lines(), said, "{locks:?}");
        if ids.len() == 1 {
            hub.call("lock.unlock", "all", json!({})).await?;
            assert_eq!(node.commands_left(), 0);
        }
        hub.stop().await?;
    }
    Ok(())
}

/// The address belongs to another device now.
#[tokio::test]
async fn a_device_that_does_not_belong_there() -> TestResult {
    for node in [
        setup().plug_in().await?,
        setup().with_key(KEY).plug_in().await?,
    ] {
        let config = DeviceConfig {
            key: node.has_key().then(|| KEY.into()),
            ..at(&node)
        };
        let other = DeviceConfig {
            name: Some("attic".into()),
            ..config.clone()
        };
        assert_eq!(
            said(other).await?,
            "the device at `127.0.0.1` has another name than the one you gave for it; check its \
             address and its name"
        );
        let other = DeviceConfig {
            mac: Some("00:00:5E:00:53:99".parse()?),
            ..config.clone()
        };
        assert_eq!(
            said(other).await?,
            "the device at `127.0.0.1` has another MAC address than the one you gave for it, so \
             your home leaves it alone; check its address; if you have replaced the device, write \
             `mac: 00:00:5E:00:53:27` and `replaces: 00:00:5E:00:53:99` for it and start your home \
             again"
        );
        let scratch = Scratch::new()?;
        let right = DeviceConfig {
            name: Some("garage-node".into()),
            mac: Some("00005e005327".parse()?),
            ..config
        };
        let hub = Hub::start(&scratch, vec![right])?;
        hub.until_it_is("switch.garage", "unknown").await?;
        hub.stop().await?;
    }
    Ok(())
}

/// The home shows it once. That it is there twice is said a while later, because
/// two devices may just be swapping their addresses.
#[tokio::test]
async fn a_device_that_is_there_twice() -> TestResult {
    let (log, _listening) = Log::new();
    let scratch = Scratch::new()?;
    let node = setup().plug_in().await?;
    let other = DeviceConfig {
        host: "localhost".into(),
        ..at(&node)
    };
    let hub = Hub::start(&scratch, vec![at(&node), other])?;
    hub.until_it_is("switch.garage", "unknown").await?;
    node.is_heard().await?;
    tokio::time::sleep(std::time::Duration::from_millis(200)).await;
    assert_eq!(hub.ids(), ["switch.garage"]);
    assert_eq!(node.listeners(), 1);
    assert_eq!(log.lines(), [""; 0]);
    hub.stop().await
}

/// It has no key, and nobody gave it one in time.
#[tokio::test]
async fn a_device_that_waits_for_nobody_any_more() -> TestResult {
    let config =
        answering(
            |mut wire| async move { wire.send(&[DisconnectRequest { reason: 1 }.body()]).await },
        )
        .await?;
    assert_eq!(
        said(config).await?,
        "the device at `127.0.0.1` speaks to nobody any more, because it has no key and the time \
         to give it one is over; give it a key in its settings, or take it off power for a moment"
    );
    Ok(())
}

#[tokio::test]
async fn a_device_that_does_not_say_who_it_is() -> TestResult {
    let mut setup = setup();
    setup.info.mac_address = String::new();
    let node = setup.plug_in().await?;
    assert_eq!(
        said(at(&node)).await?,
        "the device at `127.0.0.1` does not say which device it is, by its MAC address, so your \
         home cannot show it"
    );
    Ok(())
}

#[tokio::test]
async fn software_that_does_not_fit() -> TestResult {
    for (version, expected) in [
        (
            (1, 5),
            "has software that is too old for your home; update it",
        ),
        (
            (3, 0),
            "has software that is newer than your home understands; update your home",
        ),
    ] {
        let mut setup = setup();
        setup.version = version;
        let node = setup.plug_in().await?;
        assert_eq!(
            said(at(&node)).await?,
            format!("the device at `127.0.0.1` {expected}")
        );
    }
    Ok(())
}

#[tokio::test]
async fn nobody_is_at_the_address() -> TestResult {
    let node = setup().plug_in().await?;
    let config = at(&node);
    node.unplug().await?;
    assert_eq!(
        said(config).await?,
        "the device at `127.0.0.1` cannot be reached; check that it has power and Wi-Fi"
    );
    Ok(())
}

/// A web page, a message that is none, one that is far too long, more things
/// than there is room for, and somebody who hangs up.
#[tokio::test]
async fn something_else_is_at_the_address() -> TestResult {
    let page = answering(|mut wire| async move { wire.raw(b"HTTP/1.1 400\r\n\r\n").await }).await?;
    assert_eq!(
        said(page).await?,
        "the device at `127.0.0.1` is no ESPHome device; check the address"
    );

    let garbled = answering(|mut wire| async move { wire.send(&[(2, vec![0xff])]).await }).await?;
    assert_eq!(
        said(garbled).await?,
        "the device at `127.0.0.1` says something your home does not understand; restart the device"
    );

    // It announces 65536 bytes. Nobody waits for them.
    let long =
        answering(|mut wire| async move { wire.raw(&[0, 0x80, 0x80, 0x04, 2]).await }).await?;
    assert_eq!(
        said(long).await?,
        "the device at `127.0.0.1` sends more at once than your home can take; restart the \
         device, and update its software if that does not help"
    );

    let mut setup = setup();
    setup.things = vec![ListEntitiesSwitchResponse::default().body(); MAX_THINGS + 1];
    let node = setup.plug_in().await?;
    assert_eq!(
        said(at(&node)).await?,
        "the device at `127.0.0.1` can do more things than your home has room for"
    );
    // The same with half of them of a kind that nobody knows here.
    let mut setup = node.unplug().await?.0;
    for thing in setup.things.iter_mut().step_by(2) {
        thing.0 = 43;
    }
    let node = setup.plug_in().await?;
    assert_eq!(
        said(at(&node)).await?,
        "the device at `127.0.0.1` can do more things than your home has room for"
    );

    let closed = answering(|_| async { Ok(()) }).await?;
    assert_eq!(
        said(closed).await?,
        "the device at `127.0.0.1` ends the connection as soon as it begins; check that your home \
         has the right key for it, and that not too many others are connected to it"
    );
    Ok(())
}

/// Each message is short enough, and all of them together are not.
#[tokio::test]
async fn an_introduction_that_is_too_long() -> TestResult {
    let mut setup = setup();
    for key in 1..=20 {
        setup = setup.with(&ListEntitiesSwitchResponse {
            key,
            name: "x".repeat(60_000),
            ..ListEntitiesSwitchResponse::default()
        });
    }
    let node = setup.plug_in().await?;
    let line = said(at(&node)).await?;
    assert!(
        line.contains("sends more at once than your home can take"),
        "{line}"
    );
    Ok(())
}

/// The connection was fine until then.
#[tokio::test]
async fn a_device_that_says_something_strange_later() -> TestResult {
    let (log, _listening) = Log::new();
    let scratch = Scratch::new()?;
    let mut setup = setup();
    // The state of a switch whose key ends too early.
    setup.states = vec![(26, vec![0x0d, 1])];
    let node = setup.plug_in().await?;
    let hub = Hub::start(&scratch, vec![at(&node)])?;
    let line = log.line(1).await?;
    assert!(
        line.contains("says something your home does not understand"),
        "{line}"
    );
    hub.until_it_is("switch.garage", "unavailable").await?;
    hub.stop().await
}

#[tokio::test]
async fn two_things_that_cannot_be_told_apart() -> TestResult {
    let (log, _listening) = Log::new();
    let scratch = Scratch::new()?;
    let door = |key, name: &str| ListEntitiesSwitchResponse {
        key,
        object_id: "___".into(),
        name: name.into(),
        ..ListEntitiesSwitchResponse::default()
    };
    let mut setup = setup().with(&door(2, "дом")).with(&door(3, "дом"));
    setup = setup.with(&door(4, "дом")).with(&door(5, "сад"));
    setup.things.push((43, Vec::new()));
    let node = setup.plug_in().await?;
    let hub = Hub::start(&scratch, vec![at(&node)])?;
    log.line(2).await?;
    assert_eq!(
        log.lines(),
        [
            "two things of the device at `127.0.0.1` have the same name, so your home shows only \
             one of them; give them different names",
            "the device at `127.0.0.1` can do 1 more things that your home cannot show yet",
        ]
    );
    // One without a name, the garden, and a house.
    assert_eq!(hub.ids().len(), 3);
    hub.stop().await
}

/// Somebody at an address who takes a connection, does what `answer` says and
/// hangs up when the other side does.
async fn answering<F>(
    answer: impl Fn(Wire) -> F + Send + 'static,
) -> Result<DeviceConfig, TestError>
where
    F: Future<Output = TestResult> + Send,
{
    let listener = TcpListener::bind("127.0.0.1:0").await?;
    let address = listener.local_addr()?;
    tokio::spawn(async move {
        while let Ok((stream, _)) = listener.accept().await {
            let Ok(mut wire) = Wire::accept(stream, &setup()).await else {
                continue;
            };
            // What the home says first has to be read, or the end of the
            // connection takes the answer with it.
            let _ = wire.first().await;
            let _ = answer(wire).await;
        }
    });
    let mut config = DeviceConfig::new(address.ip().to_string());
    config.port = address.port();
    Ok(config)
}
