// SPDX-License-Identifier: Apache-2.0
//! The open pages, and what each of them still has to be told.
//!
//! The home tells its listeners of a change on the thread that makes it, and
//! whoever wants to change something else waits meanwhile. So nothing is made
//! or sent there. [`Streams::hear`] writes down for every open page which
//! device it is about, and wakes the connection of the page. That looks the
//! device up and sends its tile when the browser takes it
//! ([`crate::events`]).
//!
//! What waits for a page is a list of devices, each of them once, and never an
//! old state. When there are more than [`WAITING_DEVICES`] the page does not
//! keep up. It is told once to load itself again instead. That has everything
//! in it, and is not more for whatever else happens until then.

use crate::limits::{STREAMS, STREAMS_OF_A_SESSION, WAITING_DEVICES};
use crate::sessions::Id;
use crate::view;
use cave_home_hub::Event;
use parking_lot::Mutex;
use serde_json::Value;
use std::collections::VecDeque;
use std::sync::Arc;
use std::task::{Context, Poll, Waker};

/// The streams of all open pages.
#[derive(Default)]
pub struct Streams(Mutex<All>);

#[derive(Default)]
struct All {
    /// In the order in which they were opened.
    open: Vec<Open>,
    /// Whether the Portal is at its end.
    is_over: bool,
}

struct Open {
    session: Id,
    page: Arc<Page>,
}

/// One open page.
#[derive(Default)]
struct Page(Mutex<News>);

/// What a page still has to be told.
#[derive(Default)]
struct News {
    devices: VecDeque<String>,
    /// Whether it has to load itself again. Then no device waits: whatever
    /// happens before the page hears of it is on the page it loads.
    home: bool,
    is_over: bool,
    /// Who is waiting for something to be told.
    reader: Option<Waker>,
}

/// What a page is told next.
#[derive(Debug, PartialEq, Eq)]
pub enum Next {
    /// The device with this id has another state.
    Device(String),
    /// There are other devices or names.
    Home,
}

/// The stream of one page. It is open until this is dropped or
/// [`poll_next`](Self::poll_next) returns `None`.
pub struct Stream {
    streams: Arc<Streams>,
    page: Arc<Page>,
}

impl News {
    fn device(&mut self, id: &str) {
        if self.home || self.is_over || self.devices.iter().any(|waiting| waiting == id) {
            return;
        }
        if self.devices.len() == WAITING_DEVICES {
            self.home();
        } else {
            self.devices.push_back(id.to_owned());
        }
    }

    fn home(&mut self) {
        self.devices.clear();
        self.home = true;
    }

    const fn end(&mut self) {
        self.is_over = true;
    }
}

impl Page {
    /// Change what the page has to be told. Returns who has to be woken.
    fn tell(&self, change: impl Fn(&mut News)) -> Option<Waker> {
        let mut news = self.0.lock();
        change(&mut news);
        news.reader.take()
    }
}

impl Streams {
    /// Open a stream for a page of `session`. It is told of everything that
    /// happens from now on. If there are too many, the one that has been open
    /// longest ends: with a phone that left the network without a word it is
    /// one that nobody listens to any more.
    pub fn open(self: &Arc<Self>, session: Id) -> Stream {
        let page = Arc::new(Page::default());
        let mut all = self.0.lock();
        if all.is_over {
            page.tell(News::end);
        }
        let of_session = |open: &Open| open.session == session;
        let oldest =
            if all.open.iter().filter(|open| of_session(open)).count() >= STREAMS_OF_A_SESSION {
                all.open.iter().position(of_session)
            } else {
                (all.open.len() >= STREAMS).then_some(0)
            };
        let ended = oldest.map(|oldest| all.open.remove(oldest));
        all.open.push(Open {
            session,
            page: page.clone(),
        });
        drop(all);
        if let Some(reader) = ended.and_then(|ended| ended.page.tell(News::end)) {
            reader.wake();
        }
        Stream {
            streams: self.clone(),
            page,
        }
    }

    /// Take a `state_changed` event of the home. This is called on the thread
    /// of whoever changes something, and waits for nothing.
    pub fn hear(&self, event: &Event) {
        let Some(id) = event.data["entity_id"].as_str() else {
            return;
        };
        if view::kind(id).is_none() {
            return;
        }
        let state = |name: &str| Some(&event.data[name]).filter(|state| !state.is_null());
        let name = |state: &Value| state["attributes"]["friendly_name"].clone();
        match (state("old_state"), state("new_state")) {
            (Some(old), Some(new)) if name(old) == name(new) => {
                self.tell(|_| true, |news| news.device(id));
            }
            // It is new, gone, or called something else.
            _ => self.tell(|_| true, News::home),
        }
    }

    /// End the streams of `session`.
    pub fn end_of(&self, session: Id) {
        self.tell(|open| open.session == session, News::end);
    }

    /// End the streams of every session there is.
    pub fn end_all(&self) {
        self.tell(|_| true, News::end);
    }

    /// Say to every page that there are other names or rooms.
    pub fn home_has_changed(&self) {
        self.tell(|_| true, News::home);
    }

    /// End all streams, also those that are still to be opened.
    pub fn end(&self) {
        self.0.lock().is_over = true;
        self.tell(|_| true, News::end);
    }

    /// The sessions that have a page open.
    pub fn sessions(&self) -> Vec<Id> {
        self.0.lock().open.iter().map(|open| open.session).collect()
    }

    /// Change what the pages that are `meant` have to be told, and wake those
    /// who wait for it.
    fn tell(&self, meant: impl Fn(&Open) -> bool, change: impl Fn(&mut News)) {
        let all = self.0.lock();
        let meant = all.open.iter().filter(|open| meant(open));
        let readers: Vec<Waker> = meant.filter_map(|open| open.page.tell(&change)).collect();
        drop(all);
        readers.into_iter().for_each(Waker::wake);
    }
}

impl Stream {
    /// What the page is told next, `None` if the stream is at its end.
    pub fn poll_next(&self, context: &Context<'_>) -> Poll<Option<Next>> {
        let mut news = self.page.0.lock();
        if news.is_over {
            return Poll::Ready(None);
        }
        if std::mem::take(&mut news.home) {
            return Poll::Ready(Some(Next::Home));
        }
        if let Some(id) = news.devices.pop_front() {
            return Poll::Ready(Some(Next::Device(id)));
        }
        news.reader = Some(context.waker().clone());
        Poll::Pending
    }
}

impl Drop for Stream {
    fn drop(&mut self) {
        let is_other = |open: &Open| !Arc::ptr_eq(&open.page, &self.page);
        self.streams.0.lock().open.retain(is_other);
    }
}

#[cfg(test)]
impl Streams {
    /// Nobody can open or end a stream until this is dropped.
    pub fn hold(&self) -> impl Drop + '_ {
        self.0.lock()
    }
}

#[cfg(test)]
mod tests {
    use super::{Next, Stream, Streams};
    use crate::limits::{STREAMS_OF_A_SESSION, WAITING_DEVICES};
    use crate::sessions::Id;
    use crate::testing::TestResult;
    use cave_home_hub::{Context, Event, EventOrigin};
    use serde_json::{Value, json};
    use std::future::poll_fn;
    use std::sync::Arc;
    use std::task::{Poll, Waker};
    use std::time::Duration;
    use tokio::task::yield_now;
    use tokio::time::{Instant, timeout};

    const SOMEBODY: Id = Id([7; 32]);

    /// The home says that the state of `id` went from `old` to `new`.
    fn changed(streams: &Streams, id: &str, old: &Value, new: &Value) {
        let data = json!({ "entity_id": id, "old_state": old, "new_state": new });
        let (origin, context) = (EventOrigin::Local, Context::new());
        streams.hear(&Event::new(
            "state_changed".to_owned(),
            data,
            origin,
            context,
        ));
    }

    /// A state of something with this name.
    fn called(name: &str) -> Value {
        json!({ "state": "on", "attributes": { "friendly_name": name } })
    }

    fn switched(streams: &Streams, id: &str) {
        changed(streams, id, &called("Lamp"), &called("Lamp"));
    }

    /// Everything the page would be told now, and whether it is over then.
    fn told(stream: &Stream) -> (Vec<Next>, bool) {
        let mut told = Vec::new();
        let context = std::task::Context::from_waker(Waker::noop());
        loop {
            match stream.poll_next(&context) {
                Poll::Ready(Some(next)) => told.push(next),
                Poll::Ready(None) => return (told, true),
                Poll::Pending => return (told, false),
            }
        }
    }

    fn device(id: &str) -> Next {
        Next::Device(id.to_owned())
    }

    #[test]
    fn a_device_waits_once_however_often_it_changes() {
        let streams = Arc::new(Streams::default());
        let stream = streams.open(SOMEBODY);
        for id in ["light.a", "switch.b", "light.a", "light.a", "switch.b"] {
            switched(&streams, id);
        }
        let expected = vec![device("light.a"), device("switch.b")];
        assert_eq!(told(&stream), (expected, false));
        // Once it was told of it a further change is news again.
        switched(&streams, "light.a");
        assert_eq!(told(&stream), (vec![device("light.a")], false));
    }

    #[test]
    fn a_page_that_does_not_keep_up_loads_itself_again() {
        let streams = Arc::new(Streams::default());
        let (keeps_up, slow) = (streams.open(SOMEBODY), streams.open(SOMEBODY));
        let ids: Vec<String> = (0..=WAITING_DEVICES)
            .map(|number| format!("light.l{number}"))
            .collect();
        let (last, first) = ids.split_last().unwrap_or((&ids[0], &[]));
        for id in first {
            switched(&streams, id);
        }
        // As many as may wait, and one that waits already.
        switched(&streams, &ids[0]);
        let all: Vec<Next> = first.iter().map(|id| device(id)).collect();
        assert_eq!(told(&keeps_up), (all, false));
        switched(&streams, last);
        assert_eq!(told(&keeps_up), (vec![device(last)], false));
        // What happens before the page has heard is on the page it loads.
        switched(&streams, "light.late");
        assert_eq!(told(&slow), (vec![Next::Home], false));
        switched(&streams, "light.late");
        assert_eq!(told(&slow), (vec![device("light.late")], false));
    }

    #[test]
    fn another_device_or_another_name_is_another_home() {
        let nothing = Value::Null;
        for (old, new) in [
            (nothing.clone(), called("Lamp")),
            (called("Lamp"), nothing),
            (called("Lamp"), called("Reading lamp")),
            (json!({ "state": "on", "attributes": {} }), called("Lamp")),
        ] {
            let streams = Arc::new(Streams::default());
            let stream = streams.open(SOMEBODY);
            switched(&streams, "light.b");
            changed(&streams, "light.a", &old, &new);
            assert_eq!(told(&stream), (vec![Next::Home], false), "{old} {new}");
        }
    }

    #[test]
    fn a_page_hears_nothing_of_what_it_does_not_show() {
        let streams = Arc::new(Streams::default());
        let stream = streams.open(SOMEBODY);
        changed(&streams, "vacuum.robot", &Value::Null, &called("Robot"));
        switched(&streams, "vacuum.robot");
        switched(&streams, "");
        let event = Event::new(
            "state_changed".to_owned(),
            Value::Null,
            EventOrigin::Local,
            Context::new(),
        );
        streams.hear(&event);
        assert_eq!(told(&stream), (vec![], false));
    }

    #[test]
    fn a_stream_that_has_ended_says_nothing_more() {
        let streams = Arc::new(Streams::default());
        let (mine, other) = (streams.open(SOMEBODY), streams.open(Id([8; 32])));
        switched(&streams, "light.a");
        streams.end_of(SOMEBODY);
        switched(&streams, "light.b");
        assert_eq!(told(&mine), (vec![], true));
        let expected = vec![device("light.a"), device("light.b")];
        assert_eq!(told(&other), (expected, false));

        streams.end();
        assert_eq!(told(&other), (vec![], true));
        // One that comes too late has never begun.
        assert_eq!(told(&streams.open(SOMEBODY)), (vec![], true));
    }

    /// The clock stands still, so it shows whether anybody had to wait.
    #[tokio::test(start_paused = true)]
    async fn a_page_that_waits_is_told_at_once() -> TestResult {
        let switch = |streams: &Arc<Streams>| {
            switched(streams, "light.a");
            Vec::new()
        };
        let end_its_session = |streams: &Arc<Streams>| {
            streams.end_of(SOMEBODY);
            Vec::new()
        };
        let end_all = |streams: &Arc<Streams>| {
            streams.end();
            Vec::new()
        };
        let take_its_place = |streams: &Arc<Streams>| {
            let others = (0..STREAMS_OF_A_SESSION).map(|_| streams.open(SOMEBODY));
            others.collect::<Vec<_>>()
        };
        for (happens, told) in [
            (switch as fn(&_) -> _, Some(device("light.a"))),
            (end_its_session, None),
            (end_all, None),
            (take_its_place, None),
        ] {
            let streams = Arc::new(Streams::default());
            let stream = streams.open(SOMEBODY);
            let begun = Instant::now();
            // A task of its own runs again when somebody wakes it.
            let waits = tokio::spawn(async move {
                let next = poll_fn(|context| stream.poll_next(context));
                timeout(Duration::from_secs(1), next).await
            });
            yield_now().await;
            let _others = happens(&streams);
            assert_eq!(waits.await??, told);
            assert_eq!(begun.elapsed(), Duration::ZERO);
        }
        Ok(())
    }

    #[test]
    fn a_page_that_is_closed_leaves_nothing_behind() {
        let streams = Arc::new(Streams::default());
        let first = streams.open(SOMEBODY);
        for _ in 0..100 {
            drop(streams.open(SOMEBODY));
        }
        assert_eq!(streams.sessions(), [SOMEBODY]);
        switched(&streams, "light.a");
        assert_eq!(told(&first), (vec![device("light.a")], false));
        drop(first);
        assert_eq!(streams.sessions(), []);
    }
}
