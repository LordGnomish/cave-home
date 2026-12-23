// SPDX-License-Identifier: Apache-2.0
//! A connection from the first word until the device has said who it is and
//! what it can do, and what is answered to a device in between.
//!
//! The order and the times are those of `aioesphomeapi` 44.24.1 (MIT,
//! `connection.py` and `client.py`).

use super::DeviceConfig;
use super::channel::{Channel, Greeting};
use super::key::Password;
use super::mac::MacAddress;
use super::trouble::Trouble;
use crate::messages::{
    AuthenticationRequest, DeviceInfoRequest, DeviceInfoResponse, DisconnectResponse, FromDevice,
    GetTimeResponse, HelloRequest, HelloResponse, ListEntitiesRequest, Listed, Numbered,
    PingResponse,
};
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use tokio::io::{AsyncRead, AsyncWrite};
use tokio::time::{Instant, timeout_at};

/// How long the two may take to make their keys. A small device with weak
/// Wi-Fi has been seen to need half of that.
const KEYS: Duration = Duration::from_secs(60);
/// How long a device may take to say hello.
const HELLO: Duration = Duration::from_secs(30);
/// How long it may take to say who it is and what it can do.
const INTRODUCTION: Duration = Duration::from_secs(60);

/// The version of the protocol that the home speaks.
const SPOKEN: Version = Version(1, 14);
/// The first one whose lights say which color modes they have. Devices with
/// older software are not taken in (Charter §8).
const OLDEST: Version = Version(1, 6);
/// The last major version whose messages are the ones known here.
const NEWEST_MAJOR: u32 = 2;

/// How many things of one device the home takes in. A device keeps each of
/// them in its small memory, so none has nearly as many.
pub const MAX_THINGS: usize = 1024;
/// How many bytes it may take for that, with everything else it says until
/// then.
const LONGEST_INTRODUCTION: usize = 1024 * 1024;

/// A version of the protocol.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct Version(pub u32, pub u32);

/// What a device has said about itself.
#[derive(Debug, Clone, PartialEq)]
pub struct Introduction {
    pub version: Version,
    pub info: DeviceInfoResponse,
    pub things: Vec<Listed>,
    /// How many more things it has that the home knows nothing about.
    pub unknown: usize,
}

/// Why a connection is over.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum End {
    /// The device has said that it goes: to restart, or to sleep.
    Goodbye,
    Trouble(Trouble),
}

impl From<Trouble> for End {
    fn from(trouble: Trouble) -> Self {
        Self::Trouble(trouble)
    }
}

/// Sign in to the device behind `stream`, and ask it who it is and what it can
/// do. `check` looks at what a device says about itself before it hears anything
/// that is not for everybody.
pub async fn begin<S: AsyncRead + AsyncWrite + Unpin>(
    stream: S,
    config: &DeviceConfig,
    check: impl Fn(&Greeting) -> Result<(), Trouble> + Send + Sync,
) -> Result<(Channel<S>, Introduction), End> {
    let open = Channel::open(stream, config.key.as_ref(), &check);
    let mut channel = timeout_at(Instant::now() + KEYS, open)
        .await
        .map_err(|_| Trouble::Silent)??;

    let password = config.password.as_ref().map(Password::text);
    // The password is for this device alone, so it waits until the device has
    // said who it is. That needs no password (`needs_authentication`).
    let is_first_checked = password.is_some();
    let hello = HelloRequest {
        client_info: "cave-home".to_owned(),
        api_version_major: SPOKEN.0,
        api_version_minor: SPOKEN.1,
    };
    let sign_in = AuthenticationRequest {
        password: password.unwrap_or_default().to_owned(),
    };
    let mut first = vec![hello.body()];
    if !is_first_checked {
        first.push(sign_in.body());
    }
    channel.send(first).await?;
    let limit = Instant::now() + HELLO;
    let version = loop {
        if let (FromDevice::Hello(hello), _) = hear(&mut channel, limit).await? {
            break version(&hello)?;
        }
    };

    let (who, what) = (DeviceInfoRequest {}.body(), ListEntitiesRequest {}.body());
    let mut info = None;
    if is_first_checked {
        channel.send(vec![who]).await?;
        while info.is_none() {
            if let (FromDevice::DeviceInfo(said), _) = hear(&mut channel, limit).await? {
                let mac = said.mac_address.parse::<MacAddress>();
                mac.map_err(|_| Trouble::Nameless)?;
                check(&Greeting {
                    name: Some(said.name.clone()),
                    mac: Some(said.mac_address.clone()),
                })?;
                info = Some(said);
            }
        }
        channel.send(vec![sign_in.body(), what]).await?;
    } else {
        channel.send(vec![who, what]).await?;
    }
    let limit = Instant::now() + INTRODUCTION;
    let (mut things, mut unknown) = (Vec::new(), 0);
    let mut is_complete = false;
    let mut length = 0;
    while info.is_none() || !is_complete {
        let (message, bytes) = hear(&mut channel, limit).await?;
        match message {
            FromDevice::DeviceInfo(said) => info = Some(said),
            FromDevice::Listed(thing) => things.push(thing),
            FromDevice::ListedOther => unknown += 1,
            FromDevice::ListEntitiesDone => is_complete = true,
            _ => {}
        }
        if things.len() + unknown > MAX_THINGS {
            return Err(Trouble::TooMany.into());
        }
        length += bytes;
        if length > LONGEST_INTRODUCTION {
            return Err(Trouble::TooLong.into());
        }
    }
    let introduction = Introduction {
        version,
        info: info.unwrap_or_default(),
        things,
        unknown,
    };
    Ok((channel, introduction))
}

/// The version `hello` names, if the home can speak it with this device.
fn version(hello: &HelloResponse) -> Result<Version, Trouble> {
    let version = Version(hello.api_version_major, hello.api_version_minor);
    if version.0 > NEWEST_MAJOR {
        Err(Trouble::TooNew)
    } else if version < OLDEST {
        Err(Trouble::TooOld)
    } else {
        Ok(version)
    }
}

/// The next message until `limit`, whatever it is, and how long it was.
async fn hear<S: AsyncRead + AsyncWrite + Unpin>(
    channel: &mut Channel<S>,
    limit: Instant,
) -> Result<(FromDevice, usize), End> {
    let frame = timeout_at(limit, channel.next())
        .await
        .map_err(|_| Trouble::Silent)??;
    let message = read(frame.message_type, &frame.payload)?;
    answer(channel, &message).await?;
    Ok((message, frame.payload.len()))
}

pub fn read(number: u32, body: &[u8]) -> Result<FromDevice, Trouble> {
    FromDevice::read(number, body).map_err(|_| Trouble::Garbled)
}

/// Answer what a device may ask at any time.
///
/// # Errors
/// The connection is over: the device has said that it goes, or that the
/// password is wrong, or it hears nothing any more.
pub async fn answer<S: AsyncRead + AsyncWrite + Unpin>(
    channel: &mut Channel<S>,
    message: &FromDevice,
) -> Result<(), End> {
    match message {
        FromDevice::PingRequest => channel.send(vec![PingResponse {}.body()]).await?,
        FromDevice::GetTimeRequest => channel.send(vec![now().body()]).await?,
        FromDevice::Authentication(answer) if answer.invalid_password => {
            return Err(Trouble::WrongPassword.into());
        }
        FromDevice::DisconnectRequest => {
            // It goes, whether it hears this or not.
            let _ = channel.send(vec![DisconnectResponse {}.body()]).await;
            return Err(End::Goodbye);
        }
        _ => {}
    }
    Ok(())
}

fn now() -> GetTimeResponse {
    let since = SystemTime::now().duration_since(UNIX_EPOCH);
    let seconds = since.map_or(0, |since| since.as_secs());
    GetTimeResponse {
        epoch_seconds: u32::try_from(seconds).unwrap_or(u32::MAX),
    }
}
