// SPDX-License-Identifier: Apache-2.0
//! Tasmota devices: lamps, plugs and switches with a firmware that talks to the
//! home and to nobody else.
//!
//! What such a device says and understands is in [`cave_home_tasmota`]; here it
//! becomes a part of the home. How a device becomes entities is as in Home
//! Assistant (`components/tasmota`, `components/light`).
//!
//! # What the home gets
//!
//! A device that says that it is there is asked who it is, which outputs it has
//! and what the household calls them. When it has answered it is in the home,
//! with an entity for each output: a `light` for the one its light has, a
//! `switch` for every other one.
//!
//! | | |
//! |---|---|
//! | platform, unique id | `tasmota`, and the MAC address with the number of the output: `00005E005301-1`. That is for ever, whatever the device is called and wherever it is reached. |
//! | name | what the household calls the output, else the device, and then with the number of the output if there are several. A device without a name is called like its topic. |
//! | device | identifier `tasmota` `00005E005301`, connection `mac` `00:00:5e:00:53:01`, name, manufacturer, model, version |
//! | attributes of a light | `supported_color_modes`, `color_mode`, `brightness` from 1 to 255, `hs_color`, `color_temp_kelvin` with `min_color_temp_kelvin` and `max_color_temp_kelvin`, as far as its kind has them; `null` for what is not known, and for all values while it is off |
//!
//! Names, models and versions are cut to 64 characters in one line. A device
//! that is set up differently is what it is now: what it is not any more is
//! taken out of the home when it has introduced itself again. The home remembers
//! it for when the device is that again, a minute later perhaps, because the
//! small firmware that a device starts while its own is renewed may have no
//! outputs.
//!
//! # States
//!
//! Only the device says what its state is, and only what it has said since it
//! connected counts. A command changes nothing until the device says what it
//! has done, a state the broker kept for later is not used, and a word that
//! nobody understands makes the state `unknown`.
//!
//! A device that goes is `unavailable`. When it is back and has said who it
//! is, it is `unknown` until it has said how it is. When messages got lost,
//! because the hub was too slow for them, every device is asked again; the home
//! keeps the last state until it has answered, so that no automation takes the
//! answer for a change.
//!
//! # Who is there
//!
//! A last will is that of a topic. One that says that the device has gone, or
//! that is taken away (`SetOption10`), can be about another device than the home
//! thinks: two can have one topic, until the household gives each its own. And
//! anybody can clear what the broker keeps while the device is there. So the home
//! shows the device as `unavailable`, and asks whoever is there who it is, as
//! often as a device that has just connected.
//!
//! When nobody answers, a device that has no power keeps its topic, and one that
//! has another topic from now on gives it up. When a device turns up at another
//! topic, whoever is at the one it had is asked as well.
//!
//! # Commands
//!
//! A command goes out once, at `QoS` 0 and not retained, and counts for ten
//! seconds. So no lamp is switched again whenever it connects, and no gate, which
//! can hang at any output, opens later when nobody expects it any more. A light is
//! told how it is to be first, its brightness and its color or its white, and then
//! to go on. Whoever wants something of a device that listens to nobody is told that
//! it cannot be reached. A command nobody waits for any more does not go out.
//!
//! # What only the log says
//!
//! One sentence each time it begins, with the topic and with nothing else the
//! device has said: two devices have one topic; a device does not say who it
//! is; a device has a topic that none can have for itself; there are more
//! devices than [`MAX_DEVICES`].
//!
//! Two more name what rules go by: what a device does not have any more, and
//! what was told something and has not answered when the device goes. Nobody
//! else would say that this command went nowhere.
//!
//! # What is not here
//!
//! Devices that put their topics together in another way than the default
//! `%prefix%/%topic%/` are not heard. The rest is in `parity.manifest.toml`.

mod control;
mod devices;
mod entities;
mod place;

pub use devices::MAX_DEVICES;

use cave_home_hub::Home;
use cave_home_mqtt::packet::QoS;
use cave_home_mqtt::runtime::{LocalClient, LocalClientError};
use cave_home_tasmota::FullTopic;
use control::{Order, tell};
use devices::Devices;
use tokio::sync::{mpsc, oneshot};
use tokio::task::JoinHandle;
use tokio::time::{Instant, sleep_until};

/// How many orders of the home wait while the adapter is busy. Whoever has
/// another one waits until there is room.
const WAITING_ORDERS: usize = 16;

/// The Tasmota devices of a home, from the start to the stop.
///
/// It is to be [stopped](Self::stop). One that is only dropped ends as well,
/// some time later.
#[derive(Debug)]
pub struct Tasmota {
    stop: oneshot::Sender<()>,
    /// One task for all devices.
    running: JoinHandle<()>,
}

impl Tasmota {
    /// Listens on `client` and keeps `home` up to date until it is stopped or
    /// the broker ends.
    ///
    /// It runs on the runtime this is called on. Devices that were there
    /// before are found by what the broker has kept of them, so it does not
    /// matter when it is started.
    ///
    /// # Errors
    /// [`LocalClientError::Closed`]: the broker has been stopped already.
    pub async fn start(client: LocalClient, home: Home) -> Result<Self, LocalClientError> {
        Self::start_with(client, home, |_: &str, _: &str, _: bool| true).await
    }

    /// The same, where not every device can say that it is every other one. The MAC
    /// address is who a device is, and it says that itself. `can_have` is asked with the
    /// topic of a device, the address, and whether the one with this address is there
    /// under another topic at this moment.
    ///
    /// # Errors
    /// [`LocalClientError::Closed`]: the broker has been stopped already.
    pub async fn start_with(
        client: LocalClient,
        home: Home,
        can_have: impl Fn(&str, &str, bool) -> bool + Send + 'static,
    ) -> Result<Self, LocalClientError> {
        let full_topic = FullTopic::default();
        for filter in full_topic.filters() {
            client.subscribe(&filter).await?;
        }
        let (orders, waiting) = mpsc::channel(WAITING_ORDERS);
        let (stop, stopped) = oneshot::channel();
        let mut devices = Devices::new(full_topic, home, orders);
        devices.can_have = Box::new(can_have);
        Ok(Self {
            stop,
            running: tokio::spawn(run(client, devices, waiting, stopped)),
        })
    }

    /// Stop listening, and wait until nothing of it runs any more. The devices
    /// stay in the home and are `unavailable`.
    ///
    /// If the broker or the home has been stopped before, it has ended by
    /// itself or ends now.
    pub async fn stop(self) {
        let Self { stop, running } = self;
        // Nobody hears it if it has ended already.
        let _ = stop.send(());
        if let Err(error) = running.await {
            tracing::error!(
                target: "cave_home_devices",
                "the Tasmota devices ended: {error} — start your home again"
            );
        }
    }
}

/// Everything the devices and the home want of each other, one after the other,
/// until `stopped` resolves, or the broker or the home has ended.
async fn run(
    mut client: LocalClient,
    mut devices: Devices,
    mut orders: mpsc::Receiver<Order>,
    mut stopped: oneshot::Receiver<()>,
) {
    let publisher = client.publisher();
    loop {
        // In this order: what somebody wants does not wait behind everything
        // the devices have to say.
        let questions = tokio::select! {
            biased;
            _ = &mut stopped => break,
            Some(order) = orders.recv() => {
                if !order.is_given_up() {
                    let Order { address, output, command, .. } = &order;
                    let answer = match devices.messages(*address, *output, command) {
                        Ok(messages) => tell(&publisher, messages).await,
                        Err(error) => Err(error),
                    };
                    if answer.is_ok() {
                        devices.has_told(*address, *output);
                    }
                    order.answer(answer);
                }
                Vec::new()
            }
            () = until(devices.next_moment()) => {
                if devices.makes_up(now()) {
                    // It fails if the broker has ended. The next message says
                    // so as well.
                    let _ = client.subscribe(&devices.last_wills()).await;
                }
                devices.due(now())
            }
            message = client.next() => {
                let Some(message) = message else {
                    break;
                };
                match devices.hear(&message, now()) {
                    Ok(question) => Vec::from_iter(question),
                    // The home has stopped.
                    Err(_) => break,
                }
            }
        };
        for question in questions {
            // At `QoS` 0: it is asked again if it gets lost, and the broker
            // need not keep it for a device that is away.
            let _ = publisher
                .publish(&question.topic, question.payload, QoS::AtMostOnce)
                .await;
        }
    }
    // Whoever is about to send an order gets an answer as well. One that comes
    // into a queue nobody reads any more would stay there as long as somebody
    // can send, and that is whoever waits for the answer.
    orders.close();
    while orders.recv().await.is_some() {}
    devices.leave();
}

/// The time by the clock of the runtime, which tests can stop.
fn now() -> std::time::Instant {
    Instant::now().into_std()
}

/// Wait until `moment`, for ever if there is none.
async fn until(moment: Option<std::time::Instant>) {
    match moment {
        Some(moment) => sleep_until(Instant::from_std(moment)).await,
        None => std::future::pending().await,
    }
}
