// SPDX-License-Identifier: Apache-2.0
//! Whoever was wrong several times waits before the next password is looked at.
//!
//! The rule is that of the page of the home ([`Rule::DEVICES`]), for one address and
//! for all listeners of the server together. It is about the sign-in alone: who is
//! connected does not notice it, nor does anybody at another address.
//!
//! The server forgets it when it ends. So a home that has been restarted lets all
//! of its devices in at once.

use super::{Hub, Limits, Outbox, Registration, log};
use crate::v5::packet::{ConnAckV5, ConnectV5, PacketV5};
use crate::v5::reason::ReasonCode;
use cave_home_sign_in::counted_as;
use cave_home_sign_in::tries::{Rule, Tried, Tries};
use std::collections::{HashMap, HashSet};
use std::net::IpAddr;
use std::sync::{Mutex, MutexGuard, PoisonError};

/// So many bytes of a client identifier are remembered. One that is longer counts as
/// none.
const LONGEST_NAME: usize = 256;

/// So many devices are remembered as right.
const REMEMBERED: usize = 1024;

/// So often one of them can be wrong before it has to stand in line again.
const FREE: u8 = 5;

/// Where a device is and what it calls itself. Here each address is one of its own.
type Client = (IpAddr, String);

/// The passwords that are tried.
///
/// Many devices can share an address, behind a bridge or a proxy. Those of them that
/// are wrong again and again are not to keep the others out. So each has one place in
/// the line of its address, also if it hangs up and comes again, and one that was right
/// does not stand in it the next time.
pub(super) struct Door {
    tries: Tries,
    clients: Mutex<Clients>,
}

#[derive(Default)]
struct Clients {
    in_line: HashSet<Client>,
    /// Those that were right, and how often each can still be wrong.
    right: HashMap<Client, u8>,
}

/// The place of a client in line, for as long as this is there.
struct Place<'a>(&'a Door, Client);

impl Drop for Place<'_> {
    fn drop(&mut self) {
        self.0.clients().in_line.remove(&self.1);
    }
}

impl Default for Door {
    /// The log hears of every wrong try from the listener
    /// ([`log::not_let_in`]), and not from here.
    fn default() -> Self {
        Self {
            tries: Tries::new(Rule::DEVICES, |_, _| {}),
            clients: Mutex::default(),
        }
    }
}

impl Door {
    fn clients(&self) -> MutexGuard<'_, Clients> {
        self.clients.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Look at the password of the device at `address` that calls itself `name`, when
    /// it has its turn. Those without a name cannot be told from each other.
    async fn look_at(
        &self,
        address: IpAddr,
        name: &str,
        is_right: impl FnOnce() -> bool + Send,
    ) -> Tried {
        let address = address.to_canonical();
        if name.is_empty() || name.len() > LONGEST_NAME {
            return self.tries.look_at(counted_as(address), is_right).await;
        }
        let client = (address, name.to_owned());
        let left = self.clients().right.remove(&client);
        if let Some(left) = left {
            let is_right = is_right();
            let left = if is_right { FREE } else { left - 1 };
            if left > 0 {
                self.clients().right.insert(client, left);
            }
            return if is_right { Tried::Right } else { Tried::Wrong };
        }
        if !self.clients().in_line.insert(client.clone()) {
            return Tried::NotNow;
        }
        let place = Place(self, client.clone());
        let tried = self.tries.look_at(counted_as(address), is_right).await;
        drop(place);
        if tried == Tried::Right {
            let right = &mut self.clients().right;
            if right.len() >= REMEMBERED {
                right.clear();
            }
            right.insert(client, FREE);
        }
        tried
    }
}

impl Hub {
    /// [`Self::connect`], once the password of `connect` has its turn. If too many
    /// wait at its address already, the client is told to come later, and nobody has
    /// looked at the password.
    pub(super) async fn sign_in(
        &self,
        connect: ConnectV5,
        outbox: &Outbox,
        limits: Limits,
    ) -> Option<Registration> {
        if let Ok(address) = log::FROM.try_with(|address| *address) {
            let is_right = || self.enter(|state| state.broker.signs_in(&connect));
            let tried = self.door.look_at(address, &connect.client_id, is_right);
            if tried.await == Tried::NotNow {
                // 5.0 §3.2.2.2; in 3.1.1 it is Server unavailable (§3.2.2.3).
                let _ = outbox.send(PacketV5::ConnAck(ConnAckV5 {
                    session_present: false,
                    reason_code: ReasonCode::ServerBusy,
                    properties: vec![],
                }));
                outbox.close();
                return None;
            }
        }
        self.connect(connect, outbox, limits)
    }
}

#[cfg(test)]
mod tests {
    //! Connections in memory, and a clock that moves only while everybody waits.

    use super::super::frame::{read_packet, write_packet};
    use super::super::{Hub, Limits, log, serve_stream};
    use super::{Door, LONGEST_NAME, REMEMBERED};
    use crate::broker::auth::Authenticator;
    use crate::broker::{Broker, BrokerConfig};
    use crate::v5::packet::{ConnectV5, PacketV5};
    use crate::v5::reason::ReasonCode;
    use bytes::Bytes;
    use std::net::{IpAddr, Ipv4Addr};
    use std::sync::Arc;
    use std::time::Duration;
    use tokio::io::{AsyncReadExt, AsyncWriteExt, DuplexStream};
    use tokio::task::JoinSet;
    use tokio::time::{Instant, advance, sleep, timeout};

    type TestError = Box<dyn std::error::Error + Send + Sync>;
    type TestResult = Result<(), TestError>;

    const RIGHT: &[u8] = b"daylight";
    const WRONG: &[u8] = b"moonlight";

    fn hub() -> Arc<Hub> {
        let mut auth = Authenticator::default();
        auth.add_user("anna", RIGHT);
        auth.set_default_allow(true);
        Hub::new(Broker::new(BrokerConfig::default(), auth))
    }

    const fn at(last: u8) -> IpAddr {
        IpAddr::V4(Ipv4Addr::new(192, 0, 2, last))
    }

    /// A connection from `address`, served as a listener serves one over TCP.
    fn connected(hub: &Arc<Hub>, address: IpAddr) -> DuplexStream {
        let (device, listener) = tokio::io::duplex(4096);
        let limits = Limits::DEFAULT;
        let serving = serve_stream(hub.clone(), listener, limits, limits.connect_deadline());
        tokio::spawn(log::FROM.scope(address, serving));
        device
    }

    /// The connection of a device that has sent its CONNECT.
    async fn arrived(
        hub: &Arc<Hub>,
        address: IpAddr,
        name: &str,
        password: &'static [u8],
    ) -> Result<DuplexStream, TestError> {
        let mut device = connected(hub, address);
        let connect = ConnectV5 {
            client_id: name.to_owned(),
            clean_start: true,
            keep_alive_secs: 0,
            properties: vec![],
            will: None,
            username: Some("anna".to_owned()),
            password: Some(Bytes::from_static(password)),
        };
        write_packet(&mut device, &PacketV5::Connect(connect)).await?;
        Ok(device)
    }

    async fn answer(device: &mut DuplexStream) -> Result<ReasonCode, TestError> {
        match read_packet(device).await? {
            Some(PacketV5::ConnAck(ack)) => Ok(ack.reason_code),
            other => Err(format!("{other:?}").into()),
        }
    }

    /// Have a device sign in, and return what it is told and after how many
    /// seconds.
    async fn sign_in(
        hub: &Arc<Hub>,
        address: IpAddr,
        name: &str,
        password: &'static [u8],
    ) -> Result<(ReasonCode, u64), TestError> {
        let begun = Instant::now();
        let mut device = arrived(hub, address, name, password).await?;
        let told = answer(&mut device).await?;
        Ok((told, begun.elapsed().as_secs()))
    }

    async fn wrong(hub: &Arc<Hub>, address: IpAddr, times: usize) -> TestResult {
        for _ in 0..times {
            let (told, _) = sign_in(hub, address, "porch", WRONG).await?;
            assert_eq!(told, ReasonCode::BadUserNameOrPassword);
        }
        Ok(())
    }

    #[tokio::test(start_paused = true)]
    async fn after_five_wrong_passwords_each_answer_comes_later_up_to_ten_seconds() -> TestResult {
        let hub = hub();
        let mut waits = Vec::new();
        for _ in 0..12 {
            let (told, waited) = sign_in(&hub, at(1), "porch", WRONG).await?;
            assert_eq!(told, ReasonCode::BadUserNameOrPassword);
            waits.push(waited);
        }
        assert_eq!(waits, [0, 0, 0, 0, 0, 1, 2, 4, 8, 10, 10, 10]);
        Ok(())
    }

    /// 3.1.1 §3.1, byte by byte: anna with the password `no`.
    #[tokio::test(start_paused = true)]
    async fn the_same_for_a_device_that_speaks_the_older_version() -> TestResult {
        let hub = hub();
        let hello = [
            0x10, 0x16, // CONNECT, Remaining Length 22
            0x00, 0x04, b'M', b'Q', b'T', b'T', 0x04, // protocol name and level
            0xc2, 0x00, 0x00, // user name, password, Clean Session; no Keep Alive
            0x00, 0x00, // no client identifier
            0x00, 0x04, b'a', b'n', b'n', b'a', // user name
            0x00, 0x02, b'n', b'o', // password
        ];
        let mut waits = Vec::new();
        for _ in 0..7 {
            let begun = Instant::now();
            let mut device = connected(&hub, at(1));
            device.write_all(&hello).await?;
            let mut told = Vec::new();
            device.read_to_end(&mut told).await?;
            assert_eq!(told, [0x20, 0x02, 0x00, 0x04]);
            waits.push(begun.elapsed().as_secs());
        }
        assert_eq!(waits, [0, 0, 0, 0, 0, 1, 2]);
        Ok(())
    }

    /// With IPv6 a device gives itself as many addresses as it likes.
    #[tokio::test(start_paused = true)]
    async fn the_addresses_of_an_ipv6_network_wait_together() -> TestResult {
        let hub = hub();
        for host in 1..=20_u128 {
            let address = IpAddr::from((0x2001_0db8_u128 << 96 | host).to_be_bytes());
            wrong(&hub, address, 1).await?;
        }
        let begun = Instant::now();
        wrong(&hub, "2001:db8::ffff".parse()?, 1).await?;
        assert_eq!(begun.elapsed().as_secs(), 10);
        let (_, waited) = sign_in(&hub, "2001:db8::fffe".parse()?, "", WRONG).await?;
        assert_eq!(waited, 10, "also one without a name");
        let begun = Instant::now();
        wrong(&hub, "2001:db8:0:1::1".parse()?, 1).await?;
        assert_eq!(begun.elapsed().as_secs(), 0, "that is another network");
        Ok(())
    }

    /// A device whose settings somebody has put right is in with its next try.
    #[tokio::test(start_paused = true)]
    async fn the_right_password_is_right_after_any_number_of_wrong_ones() -> TestResult {
        let hub = hub();
        wrong(&hub, at(1), 50).await?;
        let told = sign_in(&hub, at(1), "porch", RIGHT).await?;
        assert_eq!(told, (ReasonCode::Success, 10));
        let told = sign_in(&hub, at(1), "porch", RIGHT).await?;
        assert_eq!(told, (ReasonCode::Success, 0));
        // Most devices take a while before they come again, and do not wait.
        wrong(&hub, at(2), 50).await?;
        advance(Duration::from_secs(10)).await;
        let told = sign_in(&hub, at(2), "attic", RIGHT).await?;
        assert_eq!(told, (ReasonCode::Success, 0));
        Ok(())
    }

    /// However many addresses are wrong: nobody at another one notices, and
    /// nobody who is connected.
    #[tokio::test(start_paused = true)]
    async fn who_is_right_does_not_wait_for_who_is_wrong() -> TestResult {
        let hub = hub();
        // From the same address as one of those that will be wrong.
        let mut lamp = arrived(&hub, at(1), "lamp", RIGHT).await?;
        assert_eq!(answer(&mut lamp).await?, ReasonCode::Success);
        for last in 1..=40 {
            wrong(&hub, at(last), 6).await?;
        }
        let mut waiting = Vec::new();
        for last in 1..=40 {
            waiting.push(arrived(&hub, at(last), "porch", WRONG).await?);
        }
        let begun = Instant::now();
        write_packet(&mut lamp, &PacketV5::PingReq).await?;
        assert_eq!(read_packet(&mut lamp).await?, Some(PacketV5::PingResp));
        let told = sign_in(&hub, at(100), "attic", RIGHT).await?;
        assert_eq!(told, (ReasonCode::Success, 0));
        assert_eq!(begun.elapsed(), Duration::ZERO);
        for mut device in waiting {
            assert_eq!(
                answer(&mut device).await?,
                ReasonCode::BadUserNameOrPassword
            );
        }
        Ok(())
    }

    /// After a restart everybody comes at the same moment, some of them through
    /// one computer.
    #[tokio::test(start_paused = true)]
    async fn a_whole_home_comes_back_at_once() -> TestResult {
        let hub = hub();
        let mut coming = JoinSet::new();
        for number in 0..200_u8 {
            let hub = hub.clone();
            let address = if number < 100 { at(1) } else { at(number) };
            coming.spawn(async move {
                let name = format!("device-{number}");
                sign_in(&hub, address, &name, RIGHT).await
            });
        }
        while let Some(told) = coming.join_next().await {
            assert_eq!(told??, (ReasonCode::Success, 0));
        }
        Ok(())
    }

    /// Each has a connection, and there are not many for one address.
    #[tokio::test(start_paused = true)]
    async fn sixteen_of_one_address_wait_and_the_next_is_told_to_come_later() -> TestResult {
        let hub = hub();
        wrong(&hub, at(1), 20).await?;
        let begun = Instant::now();
        let mut waiting = Vec::new();
        for number in 0..16 {
            let name = format!("porch-{number}");
            waiting.push(arrived(&hub, at(1), &name, WRONG).await?);
            tokio::task::yield_now().await;
            // The same device once more has no second place.
            let told = sign_in(&hub, at(1), &name, WRONG).await?;
            assert_eq!(told, (ReasonCode::ServerBusy, 0));
        }
        let told = sign_in(&hub, at(1), "porch", WRONG).await?;
        assert_eq!(told, (ReasonCode::ServerBusy, 0));
        for (mut device, turn) in waiting.into_iter().zip(1..) {
            assert_eq!(
                answer(&mut device).await?,
                ReasonCode::BadUserNameOrPassword
            );
            assert_eq!(begun.elapsed().as_secs(), 10 * turn);
        }
        Ok(())
    }

    #[tokio::test(start_paused = true)]
    async fn a_stop_does_not_wait_for_who_waits() -> TestResult {
        let hub = hub();
        wrong(&hub, at(1), 20).await?;
        let mut porch = arrived(&hub, at(1), "porch", WRONG).await?;
        let begun = Instant::now();
        assert!(
            timeout(Duration::from_secs(1), answer(&mut porch))
                .await
                .is_err()
        );
        hub.stop();
        assert_eq!(read_packet(&mut porch).await?, None);
        assert_eq!(begun.elapsed(), Duration::from_secs(1));
        Ok(())
    }

    /// A device with eight others at its address that are wrong, and hang up before it is
    /// their turn: a bridge or a proxy has one address for all of them.
    #[tokio::test(start_paused = true)]
    async fn who_is_wrong_does_not_keep_out_the_others_at_an_address() -> TestResult {
        let hub = hub();
        let mut others = JoinSet::new();
        for number in 0..8 {
            let hub = hub.clone();
            others.spawn(async move {
                let name = format!("wrong-{number}");
                loop {
                    let told = sign_in(&hub, at(1), &name, WRONG);
                    let _ = timeout(Duration::from_secs(10), told).await;
                    sleep(Duration::from_secs(2)).await;
                }
            });
        }
        sleep(Duration::from_secs(120)).await;
        for name in ["lamp", "attic"] {
            let is_in = async {
                loop {
                    let told = sign_in(&hub, at(1), name, RIGHT);
                    let told = timeout(Duration::from_secs(10), told).await;
                    if matches!(told, Ok(Ok((ReasonCode::Success, _)))) {
                        break;
                    }
                    sleep(Duration::from_secs(30)).await;
                }
            };
            timeout(Duration::from_secs(300), is_in).await?;
            // From here on it does not stand in line.
            for _ in 0..5 {
                let told = sign_in(&hub, at(1), name, RIGHT).await?;
                assert_eq!(told, (ReasonCode::Success, 0));
                sleep(Duration::from_secs(20)).await;
            }
        }
        Ok(())
    }

    /// Whoever takes the name of a device that was right can be wrong five times, and
    /// waits like everybody after that.
    #[tokio::test(start_paused = true)]
    async fn a_name_that_was_right_helps_nobody_for_long() -> TestResult {
        let hub = hub();
        wrong(&hub, at(1), 20).await?;
        let told = sign_in(&hub, at(1), "lamp", RIGHT).await?;
        assert_eq!(told, (ReasonCode::Success, 10));
        wrong(&hub, at(1), 20).await?;
        let mut waits = Vec::new();
        for _ in 0..7 {
            let (told, waited) = sign_in(&hub, at(1), "lamp", WRONG).await?;
            assert_eq!(told, ReasonCode::BadUserNameOrPassword);
            waits.push(waited);
        }
        assert_eq!(waits, [0, 0, 0, 0, 0, 10, 10]);
        // At another address the name is a new one.
        wrong(&hub, at(2), 20).await?;
        let (_, waited) = sign_in(&hub, at(2), "lamp", WRONG).await?;
        assert_eq!(waited, 10);
        Ok(())
    }

    #[tokio::test(start_paused = true)]
    async fn only_so_many_names_are_remembered() {
        let door = Door::default();
        for number in 0..REMEMBERED + 10 {
            door.look_at(at(1), &number.to_string(), || true).await;
            assert!(door.clients().right.len() <= REMEMBERED);
        }
        let long = "n".repeat(LONGEST_NAME + 1);
        let before = door.clients().right.len();
        door.look_at(at(1), &long, || true).await;
        assert_eq!(door.clients().right.len(), before);
        assert!(door.clients().in_line.is_empty());
    }
}
