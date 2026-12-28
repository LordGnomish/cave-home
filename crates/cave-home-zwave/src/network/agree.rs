// SPDX-License-Identifier: Apache-2.0
//! How a device that has just joined gets its keys.
//!
//! With Security 2 the two agree on a key that nobody else has, and the number
//! on the label shows that the other one is this device. Then the device asks
//! for each key it may have, and shows that it has it.

use tokio::sync::oneshot;
use tokio::time::timeout;

use super::device::{self, SECURITY_0, SECURITY_2};
use super::door::Asked;
use super::speak::{Heard, arrived};
use super::{Device, Inner, Joining, NetworkError, Trouble, With, ZeroKey};
use crate::security::two::{DeviceKey, Level, Offer};
use crate::security::{Class, NoChance};
use crate::serial::StickError;

/// The commands of Security 2 for this.
mod command {
    pub const WISHES_GET: u8 = 0x04;
    pub const WISHES: u8 = 0x05;
    pub const GRANTED: u8 = 0x06;
    pub const FAILED: u8 = 0x07;
    pub const PUBLIC_KEY: u8 = 0x08;
    pub const KEY_GET: u8 = 0x09;
    pub const KEY: u8 = 0x0A;
    pub const KEY_WORKS: u8 = 0x0B;
    pub const DONE: u8 = 0x0C;
    pub const CLASSES_GET: u8 = 0x0D;
    pub const CLASSES: u8 = 0x0E;
}

/// Those of Security 0.
mod old {
    pub const CLASSES_GET: u8 = 0x02;
    pub const CLASSES: u8 = 0x03;
    pub const SCHEME_GET: u8 = 0x04;
    pub const SCHEME: u8 = 0x05;
    pub const KEY: u8 = 0x06;
    pub const KEY_WORKS: u8 = 0x07;
}

/// Why the home gives up, as the device hears it: "KEX Fail Type".
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Reason {
    NoKeyFits = 0x01,
    NoScheme = 0x02,
    NoCurve = 0x03,
    Stopped = 0x06,
    NotAsAgreed = 0x07,
    NotGranted = 0x08,
    KeyDoesNotWork = 0x09,
}

/// Why a device has not got its keys.
enum End {
    /// It is in trouble. The device is told the reason, if it does not know it.
    Trouble(Trouble, Option<Reason>),
    /// The home cannot go on.
    Error(NetworkError),
}

impl From<StickError> for End {
    fn from(error: StickError) -> Self {
        Self::Error(error.into())
    }
}

impl From<NoChance> for End {
    fn from(error: NoChance) -> Self {
        Self::Error(error.into())
    }
}

/// A device that has gone silent has not got its keys, and that is no error of
/// the home.
impl From<NetworkError> for End {
    fn from(error: NetworkError) -> Self {
        match error {
            NetworkError::NoAnswer => Self::Trouble(Trouble::NoKey, Some(Reason::Stopped)),
            error => Self::Error(error),
        }
    }
}

const fn no_key(reason: Reason) -> End {
    End::Trouble(Trouble::NoKey, Some(reason))
}

/// "Only the first way of agreeing", "Curve25519", as a device says it and as
/// the home answers.
const SCHEME: u8 = 0x02;
const CURVE: u8 = 0x01;

impl Inner {
    /// Give a device that has just joined the keys that it gets, and say what
    /// it knows with them. The device in the end has them, or is in trouble.
    pub(super) async fn give_keys(
        &self,
        device: &mut Device,
        asked: &Asked,
    ) -> Result<(), NetworkError> {
        let node = device.node;
        {
            let mut state = self.state();
            state.begin_anew(node);
            state.joining = Some(Joining {
                node,
                agreed: None,
                new: None,
            });
        }
        let ended = if device.knows(SECURITY_2) {
            self.agree(device, asked).await
        } else if device.knows(SECURITY_0) && device.opens_a_house() {
            // Each time this key is handed over, it is less safe for a moment.
            // So nothing gets it that does not need it.
            self.give_old_key(node).await.map(|()| Class::Legacy)
        } else {
            self.state().joining = None;
            device.trouble = device.judge();
            return Ok(());
        };
        if let Err(End::Trouble(_, Some(reason))) = &ended {
            self.give_up(node, *reason).await;
        }
        self.state().joining = None;
        match ended {
            Ok(key) => device.key = Some(key),
            Err(End::Trouble(trouble, _)) => {
                device.trouble = Some(trouble);
                return Ok(());
            }
            Err(End::Error(error)) => return Err(error),
        }
        // It speaks with its key from now on, so it has to be known with it. It
        // is not used before it has said what it can.
        let known = Device {
            trouble: Some(Trouble::NoKey),
            ..device.clone()
        };
        self.state().devices.insert(node, known);
        device.sealed = self.classes_of(node, device.key).await?;
        device.trouble = device.judge();
        Ok(())
    }

    /// Say to a device that nothing comes of it.
    async fn give_up(&self, node: u8, reason: Reason) {
        let command = [SECURITY_2, command::FAILED, reason as u8];
        let is_secret = matches!(
            reason,
            Reason::NotAsAgreed | Reason::NotGranted | Reason::KeyDoesNotWork
        );
        let has_key = self.state().sealing(node, Level::Joining).is_some();
        // It gives up by itself if it does not hear this.
        if is_secret && has_key {
            let _ = self.say_new(node, Level::Joining, &command).await;
        } else {
            let _ = self.stick.send(node, &command).await;
        }
    }

    /// What a device knows, as it says with its key. `None` if it does not
    /// answer.
    async fn classes_of(
        &self,
        node: u8,
        key: Option<Class>,
    ) -> Result<Option<Vec<u8>>, NetworkError> {
        /// What stands after it is what the device controls.
        const MARK: u8 = 0xEF;
        let (question, answer) = match key {
            Some(Class::Legacy) => ([SECURITY_0, old::CLASSES_GET], old::CLASSES),
            _ => ([SECURITY_2, command::CLASSES_GET], command::CLASSES),
        };
        let wants = Some((question[0], answer));
        let said = match self.say(node, key.into(), &question, wants).await {
            Ok(said) => said,
            Err(NetworkError::NoAnswer) => None,
            Err(error) => return Err(error),
        };
        // The older one says first how many more lists come.
        let skipped = if key == Some(Class::Legacy) { 3 } else { 2 };
        Ok(said.map(|said| {
            let classes = said.into_iter().skip(skipped);
            classes.take_while(|class| *class != MARK).collect()
        }))
    }

    /// Wait for the next step of the device.
    async fn next_step(&self, step: oneshot::Receiver<Heard>) -> Result<Heard, End> {
        let heard = timeout(self.waits.step, step).await;
        let heard = heard
            .ok()
            .and_then(Result::ok)
            .ok_or(no_key(Reason::Stopped))?;
        if heard.command.starts_with(&[SECURITY_2, command::FAILED]) {
            return Err(End::Trouble(Trouble::NoKey, None));
        }
        Ok(heard)
    }

    /// Wait for a command of Security 2, or that the device gives up.
    fn step(&self, node: u8, command: u8) -> oneshot::Receiver<Heard> {
        let commands = [command, command::FAILED];
        self.state().wait_for(node, SECURITY_2, &commands, false)
    }

    /// Agree on a key with a device, and give it those of the network that it
    /// may have. The best one is returned.
    async fn agree(&self, device: &Device, asked: &Asked) -> Result<Class, End> {
        let node = device.node;
        let wishes = self.step(node, command::WISHES);
        arrived(
            self.stick
                .send(node, &[SECURITY_2, command::WISHES_GET])
                .await,
        )?;
        let wishes = self.next_step(wishes).await?.command;
        let [_, _, flags, scheme, curve, mask] = *wishes else {
            return Err(no_key(Reason::Stopped));
        };
        if scheme != SCHEME {
            return Err(no_key(Reason::NoScheme));
        }
        if curve != CURVE {
            return Err(no_key(Reason::NoCurve));
        }
        // It would like to be let in without a look at its label, or repeats
        // something that nobody has said.
        if flags & 0x03 != 0 {
            return Err(no_key(Reason::Stopped));
        }
        let wanted = Class::in_mask(mask);
        let opens_a_house = device.opens_a_house();
        let could_need_number = device::grant(&wanted, opens_a_house, true)
            .is_ok_and(|granted| granted.iter().any(|class| class.needs_number()));
        let pin = if could_need_number {
            asked.pin(self.waits.number).await
        } else {
            None
        };
        let granted = device::grant(&wanted, opens_a_house, pin.is_some()).map_err(|trouble| {
            let reason = match trouble {
                Trouble::NoNumber => Reason::Stopped,
                _ => Reason::NoKeyFits,
            };
            End::Trouble(trouble, Some(reason))
        })?;
        let mask = Class::mask(&granted);

        let public = self.step(node, command::PUBLIC_KEY);
        let order = [SECURITY_2, command::GRANTED, 0, SCHEME, CURVE, mask];
        arrived(self.stick.send(node, &order).await)?;
        let public = self.next_step(public).await?.command;
        let [_, _, 0, key @ ..] = &*public else {
            return Err(no_key(Reason::Stopped));
        };
        let key = DeviceKey(key.try_into().map_err(|_| no_key(Reason::Stopped))?);
        if asked.label().is_some_and(|label| !key.belongs_to(&label)) {
            return Err(End::Trouble(Trouble::WrongNumber, Some(Reason::Stopped)));
        }
        let needs_number = granted.iter().any(|class| class.needs_number());
        let whole = pin
            .filter(|_| needs_number)
            .map_or(key.0, |pin| key.with_pin(pin));
        let offer = Offer::new()?;
        let mut own = vec![SECURITY_2, command::PUBLIC_KEY, 1];
        own.extend(offer.public());
        let agreed = offer.agree(&whole).ok_or(no_key(Reason::Stopped))?;
        if let Some(joining) = &mut self.state().joining {
            joining.agreed = Some(agreed);
        }

        // The device repeats what it was told, now that nobody else can change
        // it. If it has another key, one of the two has the wrong number.
        let echo = self.state().wait_for(
            node,
            SECURITY_2,
            &[command::GRANTED, command::FAILED, Heard::OTHER_KEY[1]],
            false,
        );
        arrived(self.stick.send(node, &own).await)?;
        let heard = self.next_step(echo).await?;
        if heard.command == Heard::OTHER_KEY {
            let trouble = if needs_number {
                Trouble::WrongNumber
            } else {
                Trouble::NoKey
            };
            return Err(End::Trouble(trouble, Some(Reason::Stopped)));
        }
        let expected = [SECURITY_2, command::GRANTED, 1, SCHEME, CURVE, mask];
        if heard.level != Some(Level::Joining) || heard.command != expected {
            return Err(no_key(Reason::NotAsAgreed));
        }
        // And the home repeats what the device has said.
        let echo = [
            SECURITY_2,
            command::WISHES,
            flags | 1,
            scheme,
            curve,
            wishes[5],
        ];
        self.hand_out(node, &granted, &echo).await?;
        granted.first().copied().ok_or(no_key(Reason::NoKeyFits))
    }

    /// Give a device the keys of the network that it was granted. `echo` is
    /// said first.
    async fn hand_out(&self, node: u8, granted: &[Class], echo: &[u8]) -> Result<(), End> {
        const WORKS: u8 = 0x02;
        const ALL_DONE: u8 = 0x01;
        let mut left = granted.to_vec();
        let mut last = echo.to_vec();
        while !left.is_empty() {
            let question = self.step(node, command::KEY_GET);
            self.say_new(node, Level::Joining, &last).await?;
            let question = self.next_step(question).await?;
            let [_, _, mask] = *question.command else {
                return Err(no_key(Reason::NotGranted));
            };
            if question.level != Some(Level::Joining) {
                return Err(no_key(Reason::NotAsAgreed));
            }
            let place = left.iter().position(|class| Class::mask(&[*class]) == mask);
            let class = left.remove(place.ok_or(no_key(Reason::NotGranted))?);

            let key = {
                let mut state = self.state();
                if let Some(joining) = &mut state.joining {
                    joining.new = Some(class);
                }
                state.network.keys.of(class).in_command()
            };
            let works = self.step(node, command::KEY_WORKS);
            let mut answer = vec![SECURITY_2, command::KEY, mask];
            answer.extend(key);
            self.say_new(node, Level::Joining, &answer).await?;
            let works = self.next_step(works).await?;
            if works.level != Some(Level::Of(class)) {
                return Err(no_key(Reason::KeyDoesNotWork));
            }
            if let Some(joining) = &mut self.state().joining {
                joining.new = None;
            }
            // Back to the key that only the two have.
            self.state().session(node)?.forget();
            last = vec![SECURITY_2, command::DONE, WORKS];
        }
        let done = self.step(node, command::DONE);
        self.say_new(node, Level::Joining, &last).await?;
        let done = self.next_step(done).await?;
        if done.level != Some(Level::Joining) || done.command.get(2) != Some(&ALL_DONE) {
            return Err(no_key(Reason::KeyDoesNotWork));
        }
        self.state().session(node)?.forget();
        Ok(())
    }

    /// Give a device the key of Security 0.
    async fn give_old_key(&self, node: u8) -> Result<(), End> {
        let ended = async {
            let scheme = self
                .state()
                .wait_for(node, SECURITY_0, &[old::SCHEME], false);
            let question = [SECURITY_0, old::SCHEME_GET, 0];
            arrived(self.stick.send(node, &question).await)?;
            self.next_step(scheme).await?;
            let works = self
                .state()
                .wait_for(node, SECURITY_0, &[old::KEY_WORKS], true);
            let mut order = vec![SECURITY_0, old::KEY];
            order.extend(self.state().network.keys.of(Class::Legacy).in_command());
            self.say(node, With::Zero(ZeroKey::First), &order, None)
                .await?;
            self.next_step(works).await.map(drop)
        };
        ended.await.map_err(|end| match end {
            // It does not know how to be told.
            End::Trouble(trouble, _) => End::Trouble(trouble, None),
            error @ End::Error(_) => error,
        })
    }
}
