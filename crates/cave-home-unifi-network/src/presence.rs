//! Presence / device-tracker model — "is this person home?".
//!
//! Ports HA `unifi`'s `device_tracker` semantics as pure logic: a tracked
//! client is **home** while the network has seen it recently, and flips to
//! **away** once it has been silent longer than a consider-home timeout. This
//! is the input to presence automations ("turn the heating down when everyone
//! leaves").
//!
//! The crate reads no clock: the caller supplies `now` and the `timeout`, both
//! on the same monotonic tick scale as [`crate::client::NetworkClient::last_seen`].

use std::time::Duration;

use crate::client::NetworkClient;

/// How long somebody's phone may be silent before its owner has left, unless
/// the household says otherwise. A phone that sleeps is silent for minutes.
///
/// It is the default of Home Assistant 2026.5.2 (`DEFAULT_DETECTION_TIME`,
/// `components/unifi/const.py`).
pub const AWAY_AFTER: Duration = Duration::from_secs(300);

/// Whether a tracked client is considered present.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Presence {
    /// Seen within the timeout — treat the owner as home.
    Home,
    /// Silent longer than the timeout — treat the owner as away.
    Away,
}

impl Presence {
    #[must_use]
    pub const fn is_home(self) -> bool {
        matches!(self, Self::Home)
    }
}

/// Derive presence for a client from its last-seen tick.
///
/// `now` and `timeout` share the client's tick scale. The client is [`Home`]
/// while `now - last_seen <= timeout`, and [`Away`] once the gap exceeds the
/// timeout. A `now` earlier than `last_seen` (clock went backwards / a future
/// stamp) is treated as just-seen, i.e. [`Home`] — we never report a present
/// device as away on a clock glitch.
///
/// A blocked client is reported [`Away`] regardless of last-seen: cave-home
/// must not light up "home" for a device it has deliberately cut off.
///
/// [`Home`]: Presence::Home
/// [`Away`]: Presence::Away
#[must_use]
pub fn presence_of(client: &NetworkClient, now: u64, timeout: u64) -> Presence {
    if client.is_blocked() {
        return Presence::Away;
    }
    let last = client.last_seen();
    if now <= last {
        return Presence::Home;
    }
    if now - last <= timeout {
        Presence::Home
    } else {
        Presence::Away
    }
}

/// Whether the owner of a phone is at home, over time.
///
/// It goes by the rules of Home Assistant 2026.5.2
/// (`UnifiScannerEntity`, `components/unifi/device_tracker.py`): a phone that is
/// seen is at home at once and stays there until nothing has been heard of it
/// for the whole delay. That it has disconnected only starts the delay again,
/// because a phone does so to save its battery.
///
/// `now` is a moment on any clock that only goes forward.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Stay {
    /// When the phone is away, `None` if it is away already.
    until: Option<Duration>,
}

impl Stay {
    /// The network says something about the phone, which was active last
    /// `silent_for` ago. Something that old says nothing new.
    pub fn heard_of(&mut self, now: Duration, silent_for: Duration, delay: Duration) {
        if silent_for <= delay {
            self.until = Some(now.saturating_add(delay));
        }
    }

    /// The phone has connected, or has gone from one access point to another.
    pub fn connected(&mut self, now: Duration, delay: Duration) {
        self.until = Some(now.saturating_add(delay));
    }

    /// The phone has disconnected, or nobody could hear it for a while because
    /// the network was away. If it was at home, it has the whole delay to come
    /// back.
    pub fn may_be_leaving(&mut self, now: Duration, delay: Duration) {
        self.until = self.until.map(|_| now.saturating_add(delay));
    }

    /// Whether the phone is at home.
    #[must_use]
    pub fn presence(&self) -> Presence {
        self.until.map_or(Presence::Away, |_| Presence::Home)
    }

    /// When it is away if nothing is heard of it until then.
    #[must_use]
    pub fn leaves_at(&self) -> Option<Duration> {
        self.until
    }

    /// Have it be away if it is time. Returns whether it has just left.
    pub fn check(&mut self, now: Duration) -> bool {
        let leaves = self.until.is_some_and(|until| until <= now);
        if leaves {
            self.until = None;
        }
        leaves
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const fn at(seconds: u64) -> Duration {
        Duration::from_secs(seconds)
    }

    #[test]
    fn a_phone_that_sleeps_stays_and_one_that_is_silent_for_long_leaves() {
        let mut stay = Stay::default();
        assert_eq!(stay.presence(), Presence::Away);
        stay.heard_of(at(0), at(0), AWAY_AFTER);
        assert_eq!(stay.presence(), Presence::Home);
        // It wakes up now and then.
        stay.heard_of(at(290), at(5), AWAY_AFTER);
        assert!(!stay.check(at(301)));
        // The network still talks about it, long after it was heard last.
        stay.heard_of(at(589), at(301), AWAY_AFTER);
        assert_eq!(stay.leaves_at(), Some(at(590)));
        assert!(!stay.check(at(589)));
        assert_eq!(stay.presence(), Presence::Home);
        assert!(stay.check(at(590)));
        assert_eq!(stay.presence(), Presence::Away);
        assert!(!stay.check(at(591)), "it leaves once");
    }

    #[test]
    fn a_phone_that_disconnects_has_the_whole_delay_to_come_back() {
        let mut stay = Stay::default();
        stay.may_be_leaving(at(0), AWAY_AFTER);
        assert_eq!(stay.presence(), Presence::Away, "it was not there");
        stay.connected(at(10), AWAY_AFTER);
        stay.may_be_leaving(at(200), AWAY_AFTER);
        assert!(!stay.check(at(499)));
        stay.connected(at(499), AWAY_AFTER);
        assert!(!stay.check(at(500)));
        assert_eq!(stay.leaves_at(), Some(at(799)));
    }

    #[test]
    fn a_delay_without_an_end_has_none() {
        let mut stay = Stay::default();
        stay.connected(at(1), Duration::MAX);
        stay.may_be_leaving(at(2), Duration::MAX);
        stay.heard_of(at(3), at(0), Duration::MAX);
        assert_eq!(stay.leaves_at(), Some(Duration::MAX));
        assert!(!stay.check(at(u64::MAX / 2)));
        assert_eq!(stay.presence(), Presence::Home);
    }

    fn client_seen_at(tick: u64) -> NetworkClient {
        NetworkClient::new("aa:bb", "Phone")
            .wireless("Home", "ap-1")
            .last_seen_at(tick)
    }

    #[test]
    fn recently_seen_is_home() {
        let c = client_seen_at(100);
        assert_eq!(presence_of(&c, 120, 300), Presence::Home);
        assert!(presence_of(&c, 120, 300).is_home());
    }

    #[test]
    fn exactly_at_timeout_is_still_home() {
        let c = client_seen_at(100);
        // now - last == timeout -> boundary is inclusive (still home).
        assert_eq!(presence_of(&c, 400, 300), Presence::Home);
    }

    #[test]
    fn past_timeout_is_away() {
        let c = client_seen_at(100);
        assert_eq!(presence_of(&c, 401, 300), Presence::Away);
    }

    #[test]
    fn future_now_is_treated_as_just_seen() {
        let c = client_seen_at(500);
        assert_eq!(presence_of(&c, 100, 300), Presence::Home);
    }

    #[test]
    fn blocked_client_is_always_away() {
        let c = client_seen_at(100).blocked();
        // Even though it was just seen, a blocked client is not "home".
        assert_eq!(presence_of(&c, 101, 300), Presence::Away);
    }
}
