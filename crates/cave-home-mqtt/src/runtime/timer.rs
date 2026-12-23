// SPDX-License-Identifier: Apache-2.0
//! The one timer of the server.
//!
//! The broker has no clock. It is told the time with everything that is done
//! with it ([`Hub::enter`]), and when nothing is done, something can still be
//! due: when a client does not come back, its Will is published and its session
//! ends at a certain moment, and a retained message can expire
//! ([`Broker::next_due`](crate::broker::Broker::next_due)). The timer waits for
//! that moment, and only for the next one, however much is stored. It does not
//! look in between.
//!
//! It has no task of its own. Every `serve_*` call of the server would keep it
//! next to accepting connections, and one at a time does; when that one ends,
//! another one takes over. So it is there as long as a listener is, and
//! [`Server::stop`](super::Server::stop), which ends them all, ends it.

use super::{Deadline, Hub, in_time};
use std::convert::Infallible;

impl Hub {
    /// Tell the broker the time whenever it is due, for as long as this is
    /// polled and nobody else does it.
    pub(super) async fn keep_time(&self) -> Infallible {
        let _alone = self.timekeeper.lock().await;
        let mut due = self.due.subscribe();
        loop {
            let next = Deadline(*due.borrow_and_update());
            // The moment can move in the meantime. An error would mean that
            // the sender is gone, and it is in `self`.
            if in_time(next, due.changed()).await.is_none() {
                self.enter(|_| ()).await;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    //! The clock of these tests is paused: it stands still while something can
    //! be done and then moves to the end of the next wait.

    use super::super::{Limits, Registration, outbox::outbox};
    use super::Hub;
    use crate::broker::auth::Authenticator;
    use crate::broker::{Broker, BrokerConfig};
    use crate::v5::packet::ConnectV5;
    use crate::v5::property::Property;
    use std::sync::Arc;
    use std::time::Duration;
    use tokio::sync::watch;
    use tokio::time::{Instant, sleep, timeout};

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    const SECOND: Duration = Duration::from_secs(1);

    fn hub() -> Arc<Hub> {
        let mut auth = Authenticator::default();
        auth.set_anonymous(true);
        auth.set_default_allow(true);
        Hub::new(Broker::new(BrokerConfig::default(), auth))
    }

    /// `client_id` connects, for a session that is kept for `seconds`.
    async fn connected(
        hub: &Hub,
        client_id: &str,
        seconds: u32,
    ) -> Result<Registration, &'static str> {
        let connect = ConnectV5 {
            client_id: client_id.to_owned(),
            clean_start: false,
            keep_alive_secs: 0,
            properties: vec![Property::SessionExpiryInterval(seconds)],
            will: None,
            username: None,
            password: None,
        };
        let (outbox, _inbox) = outbox(1 << 20);
        let accepted = hub.connect(connect, &outbox, Limits::DEFAULT).await;
        accepted.ok_or("the CONNECT was refused")
    }

    /// `client_id` connects and loses its connection.
    async fn away(hub: &Hub, client_id: &str, seconds: u32) -> TestResult {
        let registration = connected(hub, client_id, seconds).await?;
        hub.enter(|state| state.disconnect(&registration)).await;
        Ok(())
    }

    /// Wait until the next moment is as `expected` has it. If nothing is going
    /// to happen any more, the clock moves to the end of this wait at once, and
    /// the test fails.
    async fn until(
        due: &mut watch::Receiver<Option<Instant>>,
        expected: impl FnMut(&Option<Instant>) -> bool,
    ) -> TestResult {
        timeout(10_000 * 3600 * SECOND, due.wait_for(expected)).await??;
        Ok(())
    }

    /// How many sessions there are. The broker is not told the time by this.
    async fn sessions(hub: &Hub) -> usize {
        hub.state.lock().await.broker.session_count()
    }

    #[tokio::test(start_paused = true)]
    async fn a_session_ends_at_its_moment_although_nothing_else_happens() -> TestResult {
        let hub = hub();
        let start = Instant::now();
        for (client_id, seconds) in [("a", 30), ("b", 10), ("c", 3600), ("d", u32::MAX)] {
            away(&hub, client_id, seconds).await?;
        }
        let timer = tokio::spawn({
            let hub = hub.clone();
            async move { hub.keep_time().await }
        });
        let mut due = hub.due.subscribe();
        for (seconds, left) in [(10, 3), (30, 2), (3600, 1)] {
            let moment = Some(start + seconds * SECOND);
            until(&mut due, |due| *due == moment).await?;
            until(&mut due, |due| *due != moment).await?;
            // At this moment, and not at one a little later at which somebody
            // has looked.
            assert_eq!(start.elapsed(), seconds * SECOND);
            assert_eq!(sessions(&hub).await, left);
        }
        // The last one has no end, and the timer waits for something new.
        assert_eq!(*due.borrow(), None);
        sleep(1000 * 3600 * SECOND).await;
        assert_eq!(sessions(&hub).await, 1);
        let start = Instant::now();
        away(&hub, "e", 5).await?;
        until(&mut due, Option::is_some).await?;
        until(&mut due, Option::is_none).await?;
        assert_eq!(start.elapsed(), 5 * SECOND);
        assert_eq!(sessions(&hub).await, 1);
        timer.abort();
        Ok(())
    }

    /// A session that is due earlier than the others, and one that goes on.
    #[tokio::test(start_paused = true)]
    async fn the_moment_the_timer_waits_for_can_move() -> TestResult {
        let hub = hub();
        let timer = tokio::spawn({
            let hub = hub.clone();
            async move { hub.keep_time().await }
        });
        let start = Instant::now();
        away(&hub, "a", 100).await?;
        sleep(SECOND).await;
        away(&hub, "b", 10).await?;
        sleep(SECOND).await;
        // "b" is back before its moment has come.
        let registration = connected(&hub, "b", 10).await?;
        sleep(20 * SECOND).await;
        assert_eq!(sessions(&hub).await, 2);
        hub.enter(|state| state.disconnect(&registration)).await;
        let mut due = hub.due.subscribe();
        until(&mut due, |due| *due == Some(start + 100 * SECOND)).await?;
        assert_eq!(start.elapsed(), 32 * SECOND);
        assert_eq!(sessions(&hub).await, 1);
        timer.abort();
        Ok(())
    }

    /// However many listeners there are, one of them has the timer, and another
    /// one takes over from it.
    #[tokio::test(start_paused = true)]
    async fn there_is_one_timer_as_long_as_there_is_a_listener() -> TestResult {
        let hub = hub();
        let listener = |hub: &Arc<Hub>| {
            let hub = hub.clone();
            tokio::spawn(async move { hub.keep_time().await })
        };
        let first = listener(&hub);
        sleep(SECOND).await;
        let second = listener(&hub);
        sleep(SECOND).await;
        // The first one waits for news, and nobody else.
        assert_eq!(hub.due.receiver_count(), 1);
        away(&hub, "a", 10).await?;
        first.abort();
        assert!(first.await.is_err_and(|error| error.is_cancelled()));
        sleep(11 * SECOND).await;
        assert_eq!(sessions(&hub).await, 0);
        assert_eq!(hub.due.receiver_count(), 1);

        second.abort();
        assert!(second.await.is_err_and(|error| error.is_cancelled()));
        assert_eq!(hub.due.receiver_count(), 0);
        // Without a listener nobody waits, and whoever does something with the
        // broker tells it the time.
        away(&hub, "b", 10).await?;
        sleep(20 * SECOND).await;
        assert_eq!(sessions(&hub).await, 1);
        connected(&hub, "c", 0).await?;
        assert_eq!(sessions(&hub).await, 1);
        Ok(())
    }
}
