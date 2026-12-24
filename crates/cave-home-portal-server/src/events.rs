// SPDX-License-Identifier: Apache-2.0
//! What an open page is sent (`cave_home_portal::live`).
//!
//! hyper asks for the next event when there is room for it on the way to the
//! browser, which is not much (`crate::socket`). The tile is made only then, so
//! what a page hears is never older than those few that are on their way.

use crate::changes::Changes;
use crate::device::news;
use crate::streams::{Next, Stream};
use crate::view::{self, Places};
use cave_home_hub::Home;
use cave_home_portal::alarm::Alarm;
use cave_home_portal::label::Lang;
use cave_home_portal::live::{
    HOME_CHANGED, LONGEST_SILENCE, STILL_THERE, alarm_changed, device_changed,
};
use cave_home_portal::page::Pages;
use cave_home_portal::serving::Address;
use cave_home_portal::theme::Theme;
use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;
use std::task::{Context, Poll, ready};
use std::time::Duration;
use time::Date;
use tokio::time::{Instant, Sleep, sleep};

/// How often a stream looks whether the rooms and the day are the same. The home
/// fires no event when a room gets another name or a device another room. When
/// somebody does that on a page, the pages hear of it at once
/// ([`Streams::home_has_changed`](crate::streams::Streams::home_has_changed)).
const LOOK_AGAIN: Duration = LONGEST_SILENCE;

/// The events for one open page.
pub struct Events {
    /// Whether nothing has been sent yet.
    is_new: bool,
    stream: Stream,
    home: Home,
    changes: Arc<Changes>,
    lang: Lang,
    form_token: String,
    /// Which page it is. It hears of what it shows.
    page: Address,
    /// The rooms the page knows, or is about to load.
    places: Places,
    /// The dangers the page knows, or is about to load.
    alarms: Vec<Alarm>,
    /// What is told after that of a danger.
    then: Option<String>,
    /// The day on which it was loaded, by the clock of the home.
    day: Date,
    look: Pin<Box<Sleep>>,
    /// How long nothing has been sent.
    silence: Pin<Box<Sleep>>,
}

impl Events {
    /// The events on `stream` for a reader of `lang` whose forms have
    /// `form_token`, and who has the page of the home open.
    pub fn new(
        stream: Stream,
        home: Home,
        changes: Arc<Changes>,
        lang: Lang,
        form_token: String,
    ) -> Self {
        Self {
            is_new: true,
            places: view::places(&home),
            alarms: view::alarms(&home, &changes),
            then: None,
            day: home.clock().now().date(),
            stream,
            home,
            changes,
            lang,
            form_token,
            page: Address::Home,
            look: Box::pin(sleep(LOOK_AGAIN)),
            silence: Box::pin(sleep(LONGEST_SILENCE)),
        }
    }

    /// The same for a reader who has another page open.
    pub fn of_page(self, page: Address) -> Self {
        Self { page, ..self }
    }

    /// The next event, `None` if the stream is at its end.
    pub fn poll_next(&mut self, context: &mut Context<'_>) -> Poll<Option<String>> {
        let event = loop {
            if std::mem::take(&mut self.is_new) {
                break STILL_THERE.to_owned();
            }
            if let Some(event) = self.then.take() {
                break event;
            }
            match self.stream.poll_next(context) {
                // What the home says about itself comes and goes.
                Poll::Ready(Some(Next::Device(id))) if self.is_about_the_home(&id) => {
                    break self.home_changed();
                }
                Poll::Ready(Some(Next::Device(id))) => {
                    // One that is gone by now is the next news, and one that
                    // is not on the page is none.
                    let event = self.device_changed(&id);
                    if let Some(alarm) = self.alarm_changed() {
                        self.then = event;
                        break alarm;
                    }
                    if let Some(event) = event {
                        break event;
                    }
                }
                Poll::Ready(Some(Next::Home)) => break self.home_changed(),
                Poll::Ready(None) => return Poll::Ready(None),
                Poll::Pending if self.look.as_mut().poll(context).is_ready() => {
                    self.look.as_mut().reset(Instant::now() + LOOK_AGAIN);
                    if self.is_another_day() || view::places(&self.home) != self.places {
                        break self.home_changed();
                    }
                }
                Poll::Pending => {
                    ready!(self.silence.as_mut().poll(context));
                    break STILL_THERE.to_owned();
                }
            }
        };
        let silence = Instant::now() + LONGEST_SILENCE;
        self.silence.as_mut().reset(silence);
        Poll::Ready(Some(event))
    }

    /// Whether this is the page of the home, and `id` what the home says about
    /// itself there.
    fn is_about_the_home(&self, id: &str) -> bool {
        self.page == Address::Home
            && view::own(&self.home, id).is_some()
            && self.home.entities().area_of(id).is_none()
    }

    /// `None` if there is no other danger than before. Every page is told.
    fn alarm_changed(&mut self) -> Option<String> {
        let alarms = view::alarms(&self.home, &self.changes);
        if alarms == self.alarms {
            return None;
        }
        self.alarms = alarms;
        Some(alarm_changed(&self.pages(&Theme::default_in(self.lang))))
    }

    fn pages<'a>(&'a self, theme: &'a Theme) -> Pages<'a> {
        Pages {
            theme,
            lang: self.lang,
            form_token: &self.form_token,
            alarms: &self.alarms,
            refused: None,
        }
    }

    /// `None` if the page does not show the device.
    fn device_changed(&self, id: &str) -> Option<String> {
        let theme = Theme::default_in(self.lang);
        let pages = self.pages(&theme);
        match &self.page {
            Address::Home => self.tile_changed(&pages, id),
            Address::Room(room) => {
                let is_here = self.home.entities().area_of(id)?.id == *room;
                is_here.then(|| self.tile_changed(&pages, id))?
            }
            Address::Device(shown) => news(&self.home, &self.changes, &pages, shown, id),
        }
    }

    fn tile_changed(&self, pages: &Pages<'_>, id: &str) -> Option<String> {
        let (device, state) = view::placed(&self.home, &self.home.states().get(id)?)?;
        let state = view::noted(&device, state, &self.changes);
        Some(device_changed(pages, &device, Some(&state)))
    }

    /// Whether the page may have a day on it that is not right any more: that of a
    /// device says when it has changed last, and many a tile when something was,
    /// "yesterday" perhaps.
    fn is_another_day(&self) -> bool {
        self.home.clock().now().date() != self.day
    }

    /// The page loads itself again, and then knows the rooms and the day as they
    /// are now.
    fn home_changed(&mut self) -> String {
        self.places = view::places(&self.home);
        self.alarms = view::alarms(&self.home, &self.changes);
        self.day = self.home.clock().now().date();
        HOME_CHANGED.to_owned()
    }
}

#[cfg(test)]
mod tests {
    //! The clock is paused and moves to the end of the next wait.

    use super::{Events, LOOK_AGAIN};
    use crate::testing::{Hub, TestResult};
    use cave_home_hub::{Attributes, TestClock};
    use cave_home_portal::label::Lang;
    use cave_home_portal::live::{HOME_CHANGED, LONGEST_SILENCE, STILL_THERE};
    use cave_home_portal::serving::Address;
    use std::future::poll_fn;
    use std::io;
    use std::time::{Duration, SystemTime};
    use time::macros::datetime;
    use tokio::time::{Instant, advance};

    fn new_events(hub: &Hub) -> io::Result<Events> {
        let cookie = hub.signed_in()?;
        let site = &hub.show.site;
        let signed_in = site.sessions.find(vec![cookie], SystemTime::now());
        let id = signed_in.ok_or_else(|| io::Error::other("nobody is signed in"))?;
        let stream = site.streams.open(id.id);
        let (home, token) = (hub.home.clone(), id.cookie.form_token());
        let changes = site.changes.clone();
        Ok(Events::new(stream, home, changes, Lang::En, token))
    }

    /// The next event and how long it took to come.
    async fn next(events: &mut Events) -> (String, Duration) {
        let begun = Instant::now();
        let event = poll_fn(|context| events.poll_next(context)).await;
        (event.unwrap_or_default(), begun.elapsed())
    }

    /// The events after the first one.
    async fn events(hub: &Hub) -> io::Result<Events> {
        let mut events = new_events(hub)?;
        next(&mut events).await;
        Ok(events)
    }

    fn still_there(after: Duration) -> (String, Duration) {
        (STILL_THERE.to_owned(), after)
    }

    /// Not every browser takes a stream for open before something of it has
    /// arrived.
    #[tokio::test(start_paused = true)]
    async fn a_stream_begins_with_a_sign_of_life() -> TestResult {
        let hub = Hub::new()?;
        let lamp = hub.add_lamp("Lamp")?;
        let mut quiet = new_events(&hub)?;
        assert_eq!(next(&mut quiet).await, still_there(Duration::ZERO));
        assert_eq!(next(&mut quiet).await, still_there(LONGEST_SILENCE));
        // Also when there is something to tell already.
        let mut busy = new_events(&hub)?;
        hub.home.report(&lamp, "on", Attributes::new())?;
        assert_eq!(next(&mut busy).await, still_there(Duration::ZERO));
        let (event, took) = next(&mut busy).await;
        assert!(event.starts_with("data: "), "{event}");
        assert_eq!(took, Duration::ZERO);
        Ok(())
    }

    #[tokio::test(start_paused = true)]
    async fn a_page_hears_that_the_home_is_there_when_nothing_happens() -> TestResult {
        let hub = Hub::new()?;
        let lamp = hub.add_lamp("Lamp")?;
        let mut events = events(&hub).await?;
        for _ in 0..5 {
            assert_eq!(next(&mut events).await, still_there(LONGEST_SILENCE));
        }
        // It is the silence that counts, and not the time.
        advance(LONGEST_SILENCE / 2).await;
        hub.home.report(&lamp, "on", Attributes::new())?;
        let (event, took) = next(&mut events).await;
        assert!(event.starts_with("data: "), "{event}");
        assert_eq!(took, Duration::ZERO);
        assert_eq!(next(&mut events).await, still_there(LONGEST_SILENCE));
        Ok(())
    }

    /// The home does not say when a room is another one.
    #[tokio::test(start_paused = true)]
    async fn a_page_loads_itself_again_when_a_room_is_another_one() -> TestResult {
        let hub = Hub::new()?;
        let lamp = hub.add_lamp("Lamp")?;
        let mut events = events(&hub).await?;
        let home_changed = || (HOME_CHANGED.to_owned(), LOOK_AGAIN);
        let room = hub.home.areas().create("Kitchen")?;
        assert_eq!(next(&mut events).await, home_changed());
        hub.home.entities().set_area(&lamp, Some(&room.id))?;
        assert_eq!(next(&mut events).await, home_changed());
        hub.home.areas().rename(&room.id, "Bathroom")?;
        assert_eq!(next(&mut events).await, home_changed());
        assert_eq!(next(&mut events).await, still_there(LONGEST_SILENCE));
        let other = hub.home.areas().create("Attic")?;
        assert_eq!(next(&mut events).await, home_changed());
        hub.home.entities().set_area(&lamp, Some(&other.id))?;
        assert_eq!(next(&mut events).await, home_changed());
        hub.home.areas().remove(&room.id)?;
        assert_eq!(next(&mut events).await, home_changed());
        Ok(())
    }

    /// It says "yesterday" by the clock of the home. That of the tablet on the wall
    /// may be ahead or behind.
    #[tokio::test(start_paused = true)]
    async fn a_page_loads_itself_again_on_another_day() -> TestResult {
        // The page of a device says when it has changed last, and a tile when the
        // last copy of the home was made.
        for is_of_a_device in [true, false] {
            let hands = TestClock::at(datetime!(2026-12-23 22:00 UTC));
            let hub = Hub::by_the_clock(hands.clock().in_zone("Europe/Berlin")?)?;
            let lamp = hub.add_lamp("Lamp")?;
            let mut events = events(&hub).await?;
            if is_of_a_device {
                events = events.of_page(Address::Device(lamp));
            }
            assert_eq!(next(&mut events).await, still_there(LONGEST_SILENCE));
            // It is midnight in Berlin.
            hands.pass(Duration::from_secs(60 * 60));
            let (event, took) = next(&mut events).await;
            assert_eq!(event, HOME_CHANGED);
            assert!(took <= LOOK_AGAIN, "{took:?}");
            for _ in 0..3 {
                assert_eq!(next(&mut events).await, still_there(LONGEST_SILENCE));
            }
        }
        Ok(())
    }

    #[tokio::test(start_paused = true)]
    async fn a_new_device_is_told_once() -> TestResult {
        let hub = Hub::new()?;
        let mut events = events(&hub).await?;
        hub.add_lamp("Lamp")?;
        let home_changed = (HOME_CHANGED.to_owned(), Duration::ZERO);
        assert_eq!(next(&mut events).await, home_changed);
        for _ in 0..3 {
            assert_eq!(next(&mut events).await, still_there(LONGEST_SILENCE));
        }
        Ok(())
    }
}
