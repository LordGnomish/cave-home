// SPDX-License-Identifier: Apache-2.0
//! What a page can ask the history of the home, and what a person at the hub can
//! have done with it.
//!
//! The history is written by an adapter ([`crate::adapters`]), which may start
//! later than the page, or never. So whoever shows something has a [`Memory`],
//! which is there from the beginning and says when there is nothing to ask.
//!
//! `cave-home history remove` and `cave-home history rename` ([`remove`],
//! [`rename`]) open the files themselves, while the home does not run: one
//! program at a time has them.

use cave_home_energy::EnergyConfig;
use cave_home_history::recorder::is_private;
use cave_home_history::store::{FOLDER_NAME, History, HistoryError, Recent, Settings, Span, split};
use cave_home_hub::BoxFuture;
use cave_home_portal::past::{self, Wanted};
use cave_home_portal_server::{Asked, Forgotten, Remembers};
use std::fmt;
use std::io::ErrorKind;
use std::path::Path;
use std::sync::{Arc, PoisonError, RwLock};
use std::time::Duration;
use tokio::sync::Semaphore;
use tokio::time::timeout;

/// How many questions are answered at once. Each reads files and keeps a
/// processor busy, and a small computer has four of those for the whole home.
const AT_ONCE: usize = 2;

/// How long another question waits for its turn.
const PATIENCE: Duration = Duration::from_secs(5);

/// A way to ask what the home remembers. Every clone asks the same home, and all
/// of them together ask no more than two things at once.
#[derive(Clone, Default)]
pub struct Memory(Arc<Shared>);

struct Shared {
    /// `None` as long as the home does not remember anything.
    history: RwLock<Option<Arc<History>>>,
    asking: Arc<Semaphore>,
    /// Which counters stand for which part of the house, `None` as long as the
    /// home does not count its energy.
    house: RwLock<Option<EnergyConfig>>,
}

impl Default for Shared {
    fn default() -> Self {
        Self {
            history: RwLock::default(),
            asking: Arc::new(Semaphore::new(AT_ONCE)),
            house: RwLock::default(),
        }
    }
}

/// Why there is nothing to show.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NoPage {
    /// The home does not remember anything, or nothing of this entity.
    NotRemembered,
    /// Too many ask at the moment: somebody can try it again.
    Busy,
}

impl fmt::Display for NoPage {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::NotRemembered => "your home does not remember anything about this",
            Self::Busy => "your home is busy — try it again in a moment",
        })
    }
}

impl std::error::Error for NoPage {}

impl Memory {
    /// What a page shows of the entity `id` in the time `span` up to `now`, in
    /// milliseconds since 1970, as JSON. The documentation of
    /// [`Page`](cave_home_history::store::Page) says what is in it.
    ///
    /// Whoever asks has to be signed in: that is for the caller to see to.
    ///
    /// # Errors
    /// There is nothing to show, for one of two reasons.
    pub async fn page(&self, id: &str, span: Span, now: i64) -> Result<String, NoPage> {
        let id = id.to_owned();
        let page = self.ask(move |history| {
            let page = history.page(&id, span, now);
            page.map(|page| page.to_json())
        });
        page.await?.ok_or(NoPage::NotRemembered)
    }

    /// What `question` finds in the history, once it is its turn.
    ///
    /// # Errors
    /// There is no history, or too many ask.
    pub(crate) async fn ask<T: Send + 'static>(
        &self,
        question: impl FnOnce(&History) -> T + Send + 'static,
    ) -> Result<T, NoPage> {
        let turn = timeout(PATIENCE, self.0.asking.clone().acquire_owned()).await;
        // Nobody closes it.
        let turn = turn.map_err(|_| NoPage::Busy)?.map_err(|_| NoPage::Busy)?;
        let history = self.history().ok_or(NoPage::NotRemembered)?;
        let answer = tokio::task::spawn_blocking(move || {
            let answer = question(&history);
            // Also if nobody waits for it any more, it is over only now.
            drop((history, turn));
            answer
        });
        answer.await.map_err(|_| NoPage::Busy)
    }

    fn history(&self) -> Option<Arc<History>> {
        let history = self.0.history.read();
        history.unwrap_or_else(PoisonError::into_inner).clone()
    }

    /// The home counts its energy with these counters from now on, or no longer.
    pub(crate) fn counts_with(&self, house: Option<EnergyConfig>) {
        *self.0.house.write().unwrap_or_else(PoisonError::into_inner) = house;
    }

    /// The counters of the house, if the home counts its energy and remembers it.
    pub(crate) fn house(&self) -> Option<EnergyConfig> {
        self.history()?;
        let house = self.0.house.read();
        house.unwrap_or_else(PoisonError::into_inner).clone()
    }

    /// The home remembers with this from now on, or no longer.
    pub(crate) fn is_now(&self, history: Option<Arc<History>>) {
        *self
            .0
            .history
            .write()
            .unwrap_or_else(PoisonError::into_inner) = history;
    }
}

/// The page of a device asks this.
impl Remembers for Memory {
    fn recent(&self, asked: Asked) -> BoxFuture<'_, Result<past::Recent, Forgotten>> {
        let question = move |history: &History| {
            let attribute = match asked.wanted {
                Wanted::Attribute(name) => Some(name),
                Wanted::Number | Wanted::OnAndOff => None,
            };
            let span = match asked.span {
                past::Span::Day => Span::Day,
                past::Span::Week => Span::Week,
                past::Span::Month => Span::Month,
            };
            let is_on = |state: &str| past::is_on(asked.domain, state);
            let recent = history.recent(&asked.id, attribute, span, asked.now, &is_on)?;
            Some(for_a_page(&recent))
        };
        Box::pin(async move {
            let recent = self.ask(question).await.map_err(|why| match why {
                NoPage::NotRemembered => Forgotten::Nothing,
                NoPage::Busy => Forgotten::NotNow,
            })?;
            recent.ok_or(Forgotten::Nothing)
        })
    }
}

/// The same in the words of the pages.
fn for_a_page(recent: &Recent) -> past::Recent {
    let points = recent.line.iter().map(|point| past::Point {
        at: point.at,
        value: point.value.map(|known| past::Range {
            mean: known.mean,
            smallest: known.smallest,
            largest: known.largest,
        }),
    });
    let parts = recent.parts.iter().map(|part| past::Part {
        from: part.from,
        to: part.to,
        number: part.number.map(|number| past::Range {
            mean: number.mean,
            smallest: number.smallest,
            largest: number.largest,
        }),
        growth: part.growth,
        on: part.on.map(|on| past::On {
            times: on.times,
            lasted: on.lasted,
        }),
    });
    let pieces = recent.pieces.iter().map(|piece| past::Piece {
        from: piece.from,
        to: piece.to,
        is_on: piece.is_on,
    });
    past::Recent {
        unit: recent.unit.as_deref().map(str::to_owned),
        step: recent.step,
        line: points.collect(),
        parts: parts.collect(),
        pieces: pieces.collect(),
        is_rough: recent.is_rough,
        to: recent.to,
    }
}

/// Take what the home in `folder` remembers about the entity `id` out of all
/// files. Returns what to say about it.
///
/// # Errors
/// Why that is not possible, and what to do about it.
pub fn remove(folder: &Path, id: &str) -> Result<String, String> {
    let history = open(folder, id)?;
    history
        .remove(id)
        .map_err(|reason| not_all(folder, &history, reason))?;
    Ok(format!(
        "Your home does not remember anything about `{id}` any more. If the device is still \
         there, it begins anew with the next start: leave it out in `configuration.yaml` if you \
         do not want that."
    ))
}

/// Have what the home in `folder` remembers about the entity `from` go on under
/// the name `to`. Returns what to say about it.
///
/// # Errors
/// As for [`remove`].
pub fn rename(folder: &Path, from: &str, to: &str) -> Result<String, String> {
    let is_name = to
        .split_once('.')
        .is_some_and(|(kind, name)| !kind.is_empty() && !name.is_empty());
    if !is_name || split(to).1.is_some() {
        return Err(format!(
            "`{to}` is not what a device can be called in your rules, such as `light.hall`: \
             `cave-home devices` shows what yours are called"
        ));
    }
    if is_private(to) {
        return Err(format!("nothing about `{to}` is ever written down"));
    }
    let history = open(folder, from)?;
    let moved = history.rename(from, to);
    moved.map_err(|reason| not_all(folder, &history, reason))?;
    Ok(format!(
        "What your home remembers about `{from}` belongs to `{to}` now."
    ))
}

/// The history in `folder`, in which there is something about `id`.
fn open(folder: &Path, id: &str) -> Result<History, String> {
    match std::fs::metadata(folder.join(FOLDER_NAME)) {
        Err(error) if error.kind() == ErrorKind::PermissionDenied => {
            return Err(for_its_user(folder));
        }
        Err(_) => {
            return Err(format!(
                "your home in `{}` does not remember anything yet",
                folder.display()
            ));
        }
        Ok(_) => {}
    }
    // A full disk is a reason to take something out.
    let settings = Settings {
        keep_free: 0,
        ..Settings::default()
    };
    let history = History::open(folder, &settings).map_err(|error| match error {
        HistoryError::InUse { .. } => "your home is running, and has its history for itself: stop \
                                       it with `sudo systemctl stop cave-home`, and start it \
                                       again afterwards"
            .to_owned(),
        HistoryError::Folder { reason, .. } if reason.kind() == ErrorKind::PermissionDenied => {
            for_its_user(folder)
        }
        error => error.to_string(),
    })?;
    if history
        .entities()
        .iter()
        .all(|known| &*known.entity_id != id)
    {
        return Err(format!(
            "your home does not remember anything about `{id}`: `cave-home devices` shows what \
             your devices are called"
        ));
    }
    Ok(history)
}

fn for_its_user(folder: &Path) -> String {
    format!(
        "what your home remembers in `{}` is for the user it runs as: put `sudo` in front of this \
         command",
        folder.display()
    )
}

/// What to say when not all of it could be done. It goes on with the next start
/// if the order at least is on the disk.
fn not_all(folder: &Path, history: &History, reason: std::io::Error) -> String {
    let folder = folder.join(FOLDER_NAME);
    match history.save() {
        Ok(()) => HistoryError::NotMoved { folder, reason }.to_string(),
        Err(reason) => format!(
            "nothing was changed: the history of your home in `{}` cannot be written ({reason}) — \
             make some room on the disk, and give the command again",
            folder.display()
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use cave_home_history::store::{Change, Number, Settings, Value};
    use cave_home_portal::area::Domain;
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicU32, Ordering};
    use tokio::time::Instant;

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    /// Some day in the year 2027.
    const NOW: i64 = 1_800_000_000_000;

    /// A folder of its own, which is removed when the test is over.
    struct Place(PathBuf);

    impl Place {
        fn new() -> std::io::Result<Self> {
            /// Tells the folders of one test process apart.
            static NUMBER: AtomicU32 = AtomicU32::new(0);
            let number = NUMBER.fetch_add(1, Ordering::Relaxed);
            let name = format!("cave-home-memory-{}-{number}", std::process::id());
            let folder = std::env::temp_dir().join(name);
            let _ = std::fs::remove_dir_all(&folder);
            std::fs::create_dir_all(&folder)?;
            Ok(Self(folder))
        }

        /// The history of a lamp that was switched on, which is open.
        fn history(&self) -> Result<Arc<History>, Box<dyn std::error::Error>> {
            let settings = Settings {
                keep_free: 0,
                ..Settings::default()
            };
            let history = History::open(&self.0, &settings)?;
            let changes = [("off", 2_000), ("on", 1_000)].map(|(state, before)| Change {
                entity_id: "light.hall".into(),
                at: NOW - before,
                value: Value::Word(state.into()),
                description: None,
            });
            history.record(&changes);
            history.save()?;
            history.know_until(NOW);
            Ok(Arc::new(history))
        }
    }

    impl Drop for Place {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[tokio::test]
    async fn a_page_is_there_while_the_home_remembers() -> TestResult {
        let place = Place::new()?;
        let memory = Memory::default();
        let ask = |id: &'static str| memory.page(id, Span::Day, NOW);
        assert_eq!(ask("light.hall").await, Err(NoPage::NotRemembered));
        memory.is_now(Some(place.history()?));
        let page = ask("light.hall").await.map_err(|why| why.to_string())?;
        let page: serde_json::Value = serde_json::from_str(&page)?;
        assert_eq!(page["last_active"], NOW - 1_000);
        assert_eq!(ask("light.none").await, Err(NoPage::NotRemembered));
        memory.is_now(None);
        assert_eq!(ask("light.hall").await, Err(NoPage::NotRemembered));
        // Nobody holds it any more: it can be opened again.
        place.history()?;
        Ok(())
    }

    /// What the page of a device gets is what the history says, by its kind.
    #[tokio::test]
    async fn the_page_of_a_device_is_told_what_it_did() -> TestResult {
        let place = Place::new()?;
        let memory = Memory::default();
        let ask = |id: &str, domain, wanted, span| {
            memory.recent(Asked {
                id: id.to_owned(),
                domain,
                wanted,
                span,
                now: NOW,
            })
        };
        let lamp = |span| ask("light.hall", Domain::Light, Wanted::OnAndOff, span);
        assert_eq!(lamp(past::Span::Day).await, Err(Forgotten::Nothing));
        let history = place.history()?;
        let warm = |at, value| Change {
            entity_id: "climate.bath#current_temperature".into(),
            at,
            value: Value::Number(Number::decimal(value, 1)),
            description: None,
        };
        history.record(&[warm(NOW - 3_000, 195), warm(NOW - 1_000, 205)]);
        memory.is_now(Some(history));
        let day = lamp(past::Span::Day)
            .await
            .map_err(|why| format!("{why:?}"))?;
        assert_eq!(day.parts.len(), 24);
        let on: Vec<_> = day
            .pieces
            .iter()
            .map(|one| (NOW - one.from, one.is_on))
            .collect();
        assert_eq!(on, [(2_000, false), (1_000, true)]);
        for (span, count) in [(past::Span::Week, 7), (past::Span::Month, 30)] {
            let recent = lamp(span).await.map_err(|why| format!("{why:?}"))?;
            assert_eq!(recent.parts.len(), count);
            let last = recent.parts[count - 1].on.ok_or("nothing today")?;
            assert_eq!((last.times, last.lasted), (1, 1_000));
        }
        let attribute = Wanted::Attribute("current_temperature");
        let bath = ask("climate.bath", Domain::Climate, attribute, past::Span::Day).await;
        // It was never told what the thermostat itself was, and that is enough.
        let bath = bath.map_err(|why| format!("{why:?}"))?;
        let line: Vec<_> = bath.line.iter().filter_map(|point| point.value).collect();
        assert_eq!(
            line.iter().map(|one| one.mean).collect::<Vec<_>>(),
            [19.5, 20.5]
        );
        let none = ask(
            "light.none",
            Domain::Light,
            Wanted::OnAndOff,
            past::Span::Day,
        );
        assert_eq!(none.await, Err(Forgotten::Nothing));
        Ok(())
    }

    #[tokio::test(start_paused = true)]
    async fn only_some_ask_at_once_and_the_others_do_not_wait_for_ever() -> TestResult {
        let place = Place::new()?;
        let memory = Memory::default();
        memory.is_now(Some(place.history()?));
        let all = memory.0.asking.clone();
        let many = u32::try_from(AT_ONCE)?;
        let taken = all.acquire_many_owned(many).await?;
        let begun = Instant::now();
        let page = memory.page("light.hall", Span::Day, NOW).await;
        assert_eq!(page, Err(NoPage::Busy));
        assert_eq!(begun.elapsed(), PATIENCE);
        let asked = Asked {
            id: "light.hall".to_owned(),
            domain: Domain::Light,
            wanted: Wanted::OnAndOff,
            span: past::Span::Day,
            now: NOW,
        };
        assert_eq!(memory.recent(asked).await, Err(Forgotten::NotNow));
        drop(taken);
        assert!(memory.page("light.hall", Span::Day, NOW).await.is_ok());
        Ok(())
    }

    #[test]
    fn a_person_can_take_something_out_or_have_it_go_on() -> TestResult {
        let place = Place::new()?;
        let states = |id: &str| -> Result<usize, Box<dyn std::error::Error>> {
            let history = History::open(&place.0, &Settings::default())?;
            Ok(history.states(&[id], 0, i64::MAX)[0].changes.len())
        };
        let nothing = remove(&place.0, "light.hall");
        assert!(nothing.is_err_and(|why| why.contains("does not remember anything yet")));
        // To ask is no beginning of a history.
        assert!(!place.0.join(FOLDER_NAME).exists());

        let history = place.history()?;
        let busy = remove(&place.0, "light.hall");
        assert!(busy.is_err_and(|why| why.contains("sudo systemctl stop cave-home")));
        drop(history);

        let none = remove(&place.0, "light.none");
        assert!(none.is_err_and(|why| why.contains("`light.none`")));
        let said = rename(&place.0, "light.hall", "light.stairs")?;
        assert!(said.contains("`light.stairs`"), "{said}");
        assert_eq!((states("light.hall")?, states("light.stairs")?), (0, 2));
        let wrong = rename(&place.0, "light.stairs", "stairs");
        assert!(wrong.is_err_and(|why| why.contains("light.hall")));
        for private in ["person.ada", "light.a#b"] {
            assert!(rename(&place.0, "light.stairs", private).is_err());
        }
        remove(&place.0, "light.stairs")?;
        assert_eq!(states("light.stairs")?, 0);
        Ok(())
    }

    /// Something else has the names of the next files, all but that of the
    /// first one if it `spares` that.
    fn block(place: &Place, spares: bool) -> Result<Vec<PathBuf>, Box<dyn std::error::Error>> {
        let folder = place.0.join(FOLDER_NAME);
        let mut last = 0;
        for file in std::fs::read_dir(&folder)? {
            let name = file?.file_name().into_string().unwrap_or_default();
            let number = name.rsplit('-').next().and_then(|n| n.parse().ok());
            last = last.max(number.unwrap_or(0));
        }
        let first = last + if spares { 2 } else { 1 };
        let paths = (first..first + 200).map(|n: u64| folder.join(format!("unfinished-{n}")));
        let paths: Vec<PathBuf> = paths.collect();
        for path in &paths {
            std::fs::create_dir(path)?;
        }
        Ok(paths)
    }

    #[test]
    fn whoever_has_no_room_hears_whether_it_goes_on() -> TestResult {
        for (is_told, expected) in [(false, "nothing was changed"), (true, "goes on by itself")] {
            let place = Place::new()?;
            let history = place.history()?;
            // Something that stays, and has to be written anew.
            history.record(&[Change {
                entity_id: "light.stairs".into(),
                at: NOW,
                value: Value::Word("on".into()),
                description: None,
            }]);
            history.save()?;
            drop(history);
            let blocked = block(&place, is_told)?;
            let said = remove(&place.0, "light.hall");
            assert!(
                said.as_ref().is_err_and(|why| why.contains(expected)),
                "{said:?}"
            );
            for path in blocked {
                std::fs::remove_dir(path)?;
            }
            let history = History::open(&place.0, &Settings::default())?;
            let states = history.states(&["light.hall"], 0, i64::MAX).remove(0);
            assert_eq!(states.changes.is_empty(), is_told, "{expected}");
        }
        Ok(())
    }
}
