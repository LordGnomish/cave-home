// SPDX-License-Identifier: Apache-2.0
//! The history from its opening to its closing: what is told goes to memory
//! and to the log.

use super::disk::{Disk, Folder};
use super::hot::Hot;
use super::log::{LOG, Log, Op, Reading, UNFINISHED, log_name, read_log};
use super::segment::{DAY, Segment, Unreadable, read_name};
use super::tidy::id_now;
use super::value::{Change, Description, LAST_RESET, Move, Value, split};
use super::{HistoryError, Settings};
use parking_lot::{Mutex, RwLock};
use std::collections::BTreeMap;
use std::io;
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicI64, AtomicU64, Ordering};

/// The folder of the history in the data folder.
pub const FOLDER_NAME: &str = "history";

/// What the name of a file begins with that cannot be read and was set aside.
pub const DAMAGED: &str = "damaged-";

/// The last millisecond of the year 9999. No state is later.
const LATEST: i64 = 253_402_300_799_999;

/// How much is held in memory and in one log. A test takes little.
#[derive(Debug, Clone, Copy)]
pub struct Sizes {
    /// The bytes of a log.
    pub log: usize,
    /// So many states in memory are written to a segment.
    pub hot: usize,
    /// More than so many are never in memory. There are that many only when
    /// the disk does not take them.
    pub most: usize,
}

impl Default for Sizes {
    fn default() -> Self {
        Self {
            log: 1 << 20,
            hot: 1 << 16,
            most: 3 << 16,
        }
    }
}

/// What a reader sees.
#[derive(Debug, Default)]
pub struct View {
    pub hot: Hot,
    /// The first log with something of `hot` in it.
    pub hot_log: u64,
    /// What is being written to a segment.
    pub frozen: Option<Arc<Hot>>,
    /// In the order of their numbers.
    pub segments: Vec<Arc<Segment>>,
    /// The first and the last day of files that were set aside.
    pub holes: Vec<(i64, i64)>,
    /// What is known about each entity now, and since when.
    pub entities: BTreeMap<Arc<str>, (i64, Arc<Description>)>,
    /// [`Unfinished::moves`], for whoever reads.
    pub moves: Vec<Move>,
}

impl View {
    /// How many states are in memory.
    fn len(&self) -> usize {
        self.hot.len + self.frozen.as_ref().map_or(0, |frozen| frozen.len)
    }

    /// The files, without those in which `id` is something else: it was taken
    /// out, or got another id, and they are not written anew yet.
    pub fn segments_of(&self, id: &str) -> Vec<Arc<Segment>> {
        let mut segments = self.segments.clone();
        if self.moves.iter().any(|it| it.concerns(id)) {
            let id: Arc<str> = id.into();
            segments.retain(|s| id_now(&self.moves, s.about.number, &id).as_ref() == Some(&id));
        }
        segments
    }

    pub fn move_entity(&mut self, it: &Move) {
        self.hot.move_entity(it);
        if let Some(frozen) = &mut self.frozen {
            Arc::make_mut(frozen).move_entity(it);
        }
        for (id, (at, description)) in std::mem::take(&mut self.entities) {
            if let Some(id) = it.now(&id) {
                self.describe(&id, at, &description);
            }
        }
    }

    fn describe(&mut self, id: &Arc<str>, at: i64, description: &Arc<Description>) {
        let known = self.entities.get(id);
        if known.is_none_or(|(before, _)| *before <= at) {
            let description = (at, description.clone());
            self.entities.insert(id.clone(), description);
        }
    }
}

/// What the tidying has to remember from one time to the next.
#[derive(Debug, Default)]
pub struct Unfinished {
    /// The logs in which [`View::frozen`] is.
    pub logs: Vec<u64>,
    /// Files whose content is in another one and that could not be removed.
    pub left: BTreeMap<u64, String>,
    /// Logs that are damaged.
    pub damaged_logs: Vec<u64>,
    /// Entities that have another id and are under the earlier one in some
    /// file yet.
    pub moves: Vec<Move>,
    /// Whether the logs may have such an earlier id in them.
    pub is_in_logs: bool,
    /// The numbers of the files that the disk did not read at the start.
    pub unread: Vec<u64>,
}

/// The history of a home on its disk.
///
/// Whatever is asked reads files: ask it where waiting is allowed
/// (`tokio::task::spawn_blocking`). Asking does not hold up the writing.
#[derive(Debug)]
pub struct History {
    pub(super) disk: Arc<dyn Disk>,
    pub(super) settings: Settings,
    pub(super) sizes: Sizes,
    pub(super) numbers: Arc<AtomicU64>,
    /// Taken before `view` by whoever needs both.
    pub(super) log: Mutex<Log>,
    pub(super) view: RwLock<View>,
    /// Held by whoever writes, puts together and removes segments.
    pub(super) unfinished: Mutex<Unfinished>,
    /// The first log since the home was started.
    first_log: AtomicU64,
    /// Up to when a state that has not changed is known to be the state.
    known_until: AtomicI64,
}

impl History {
    /// Open the history in the folder [`FOLDER_NAME`] of `data_dir`, which is
    /// made if it is missing, for its owner only.
    ///
    /// # Errors
    /// The folder cannot be used, or somebody holds a history that is open in
    /// it, or a newer version of the program wrote something in it. Nothing in
    /// it has been changed then.
    pub fn open(data_dir: &Path, settings: &Settings) -> Result<Self, HistoryError> {
        let path = data_dir.join(FOLDER_NAME);
        let disk = Folder::open(&path).map_err(|reason| {
            let folder = path.clone();
            match reason.kind() {
                io::ErrorKind::WouldBlock => HistoryError::InUse { folder },
                _ => HistoryError::Folder { folder, reason },
            }
        })?;
        Self::on(Arc::new(disk), settings, Sizes::default()).map_err(|error| match error {
            Unreadable::Newer => HistoryError::Newer { folder: path },
            Unreadable::Disk(reason) => HistoryError::Folder {
                folder: path,
                reason,
            },
            Unreadable::Damaged => HistoryError::Folder {
                folder: path,
                reason: io::ErrorKind::InvalidData.into(),
            },
        })
    }

    pub(super) fn on(
        disk: Arc<dyn Disk>,
        settings: &Settings,
        sizes: Sizes,
    ) -> Result<Self, Unreadable> {
        let mut found = Found::read(&*disk)?;
        found.clean(&*disk)?;
        let mut view = View {
            holes: found.holes,
            ..View::default()
        };
        let mut record = 0;
        let ops = in_order(found.records, &mut record);
        let moves = moves_of(&ops);
        // A file with a lower number would be one from before the move.
        let latest = moves.iter().map(|it| it.before).max();
        let highest = found.highest.max(latest.unwrap_or(0));
        let numbers = Arc::new(AtomicU64::new(highest + 1));
        // What the files know, under the ids of now. What the logs know comes
        // to it at the end, for a move there is not about the later files.
        let mut filed = View::default();
        for segment in &found.segments {
            for listed in segment.entities() {
                let id = id_now(&moves, segment.about.number, &listed.id);
                if let (Some(id), Some((at, description))) = (id, listed.descriptions.last()) {
                    filed.describe(&id, *at, description);
                }
            }
        }
        view.segments = found.segments;
        let mut newest = view.segments.last().map_or(0, |last| last.about.written_at);
        let mut done = 0;
        for (number, op) in ops {
            match op {
                Op::State { entity, at, value } => {
                    let now = id_now(&moves[done..], 0, &entity);
                    let known = view.entities.get(&entity);
                    let known = known.or_else(|| filed.entities.get(&now?));
                    let known = known.map(|(_, known)| known);
                    view.hot.insert(&entity, at, value, number, known);
                    newest = at;
                }
                Op::Describe {
                    entity,
                    at,
                    description,
                } => {
                    view.describe(&entity, at, &description);
                    view.hot.describe(&entity, at, description, number);
                }
                // One that was done already is told again when its log goes.
                Op::Move(it) => {
                    if moves[done..].first() == Some(&it) {
                        view.move_entity(&it);
                        done += 1;
                    }
                }
                Op::Shift { first, by } => {
                    view.hot.shift(first, by);
                    newest = newest.saturating_add(by);
                }
            }
        }
        for (id, (at, description)) in &filed.entities {
            view.describe(id, *at, description);
        }
        view.moves.clone_from(&moves);
        let mut log = Log::new(disk.clone(), numbers.clone(), sizes.log, record + 1);
        for (number, size) in found.logs {
            log.add_file(number, size);
        }
        let history = Self {
            disk,
            settings: settings.clone(),
            sizes,
            numbers,
            first_log: AtomicU64::new(log.number()),
            log: Mutex::new(log),
            view: RwLock::new(view),
            unfinished: Mutex::new(Unfinished {
                left: found.left,
                damaged_logs: found.damaged_logs,
                is_in_logs: !moves.is_empty(),
                moves,
                unread: found.unread,
                ..Unfinished::default()
            }),
            known_until: AtomicI64::new(newest),
        };
        // If the disk does not take it, the tidying tries again.
        let _ = history.finish_moves(&mut history.unfinished.lock());
        Ok(history)
    }

    /// Take `changes` into memory, from where they can be read at once.
    /// [`save`](Self::save) brings them to the disk.
    ///
    /// Two states of an entity never have the same millisecond: the later one
    /// gets the next. Returns how many there was no place for, which happens
    /// when the disk has not taken anything for long.
    pub fn record(&self, changes: &[Change]) -> usize {
        let mut log = self.log.lock();
        let mut view = self.view.write();
        let mut lost = 0;
        for change in changes {
            if view.len() >= self.sizes.most {
                lost += 1;
                continue;
            }
            let (entity, number) = (&change.entity_id, log.number());
            let at = change.at.clamp(0, LATEST);
            let known = view.entities.get(entity).map(|(_, known)| known.clone());
            // Every entity has a description, if only an empty one.
            let new = change.description.clone();
            let new = new.or_else(|| known.is_none().then(Arc::default));
            if let Some(new) = new.filter(|new| Some(new) != known.as_ref()) {
                view.describe(entity, at, &new);
                view.hot.describe(entity, at, new.clone(), number);
                log.tell(Op::Describe {
                    entity: entity.clone(),
                    at,
                    description: new,
                });
            }
            let value = change.value.clone();
            let at = view
                .hot
                .insert(entity, at, value.clone(), number, known.as_ref());
            log.tell(Op::State {
                entity: entity.clone(),
                at,
                value,
            });
        }
        drop(view);
        drop(log);
        lost
    }

    /// Bring everything that was recorded to the disk. It is there after a
    /// power cut from then on.
    ///
    /// # Errors
    /// The disk did not take it. It stays in memory, and the next call tries
    /// again.
    pub fn save(&self) -> io::Result<()> {
        self.log.lock().write_out(self.settings.keep_free)
    }

    /// Say that `description` is known about an entity from the time `at` on,
    /// when its state has not changed.
    pub fn describe(&self, entity: &Arc<str>, at: i64, description: &Arc<Description>) {
        let mut log = self.log.lock();
        let mut view = self.view.write();
        let at = at.clamp(0, LATEST);
        view.describe(entity, at, description);
        let number = log.number();
        view.hot.describe(entity, at, description.clone(), number);
        log.tell(Op::Describe {
            entity: entity.clone(),
            at,
            description: description.clone(),
        });
        drop(view);
        drop(log);
    }

    /// Say that nobody knows from the time `at` on what the states are,
    /// because the home was off, or will be. They stay unknown until something
    /// is [recorded](Self::record) again.
    pub fn break_off(&self, at: i64) {
        let known = self.view.read().entities.clone();
        // When a meter began again stays true.
        let is_known =
            |id: &Arc<str>| split(id).1 != Some(LAST_RESET) && self.state_at(id, at).is_some();
        let changes = known.into_keys().filter(is_known).map(|entity_id| Change {
            entity_id,
            at,
            value: Value::Nothing,
            description: None,
        });
        self.record(&changes.collect::<Vec<_>>());
    }

    /// Say that the home has started: what is recorded from now on is what
    /// [`shift`](Self::shift) moves.
    ///
    /// # Errors
    /// The disk did not take what was recorded before.
    pub fn begin(&self) -> io::Result<()> {
        let mut log = self.log.lock();
        log.write_out(self.settings.keep_free)?;
        log.next_file();
        self.first_log.store(log.number(), Ordering::Relaxed);
        drop(log);
        Ok(())
    }

    /// The clock was wrong since the [beginning](Self::begin), and is right now:
    /// what was recorded in between happened `by` milliseconds later than it
    /// says. What is in a segment already keeps its time.
    pub fn shift(&self, by: i64) {
        let mut log = self.log.lock();
        let mut view = self.view.write();
        let first = self.first_log.load(Ordering::Relaxed).max(view.hot_log);
        view.hot.shift(first, by);
        log.tell(Op::Shift { first, by });
        drop(view);
        drop(log);
    }

    /// Say that the home was there until `now`: the states that have not
    /// changed were the states up to then.
    pub fn know_until(&self, now: i64) {
        self.known_until.store(now, Ordering::Relaxed);
    }

    /// The time up to which the home was there.
    #[must_use]
    pub fn known_until(&self) -> i64 {
        self.known_until.load(Ordering::Relaxed)
    }

    pub(super) fn next_number(&self) -> u64 {
        self.numbers.fetch_add(1, Ordering::Relaxed)
    }
}

/// The operations of all logs in their order, each with the number of its
/// log. A record that was written again, because nobody knew whether it had
/// come to the disk, counts once: the later one has all that is in the
/// first.
fn in_order(records: Vec<(u64, u64, Vec<Op>)>, last: &mut u64) -> Vec<(u64, Op)> {
    let mut once: Vec<(u64, u64, Vec<Op>)> = Vec::with_capacity(records.len());
    for record in records {
        while once.last().is_some_and(|before| before.1 >= record.1) {
            once.pop();
        }
        once.push(record);
    }
    *last = once.last().map_or(0, |record| record.1);
    let ops = once.into_iter();
    ops.flat_map(|(log, _, ops)| ops.into_iter().map(move |op| (log, op)))
        .collect()
}

/// The moves that `ops` tell of, each once.
fn moves_of(ops: &[(u64, Op)]) -> Vec<Move> {
    let mut moves: Vec<Move> = Vec::new();
    for (_, op) in ops {
        if let Op::Move(it) = op {
            if moves.iter().all(|known| known.before != it.before) {
                moves.push(it.clone());
            }
        }
    }
    moves
}

/// What is in the folder of a store.
#[derive(Debug, Default)]
struct Found {
    segments: Vec<Arc<Segment>>,
    /// The numbers and sizes of the logs.
    logs: Vec<(u64, u64)>,
    damaged_logs: Vec<u64>,
    /// The number of the log, the number of the record, and what it says.
    records: Vec<(u64, u64, Vec<Op>)>,
    holes: Vec<(i64, i64)>,
    /// The numbers of the files that the disk does not read.
    unread: Vec<u64>,
    /// Files whose content is in another one.
    left: BTreeMap<u64, String>,
    /// Files that nobody finished.
    unfinished: Vec<String>,
    /// Files to set aside.
    damaged: Vec<String>,
    /// The highest number a file has had.
    highest: u64,
}

impl Found {
    /// Read the folder, and change nothing in it.
    fn read(disk: &dyn Disk) -> Result<Self, Unreadable> {
        let mut found = Self::default();
        let mut logs = Vec::new();
        for (name, size) in disk.list()? {
            if let Some(name) = name.strip_prefix(DAMAGED) {
                if let Some((_, day, days, number)) = read_name(name) {
                    found.holes.push((day, day + days - 1));
                    found.highest = found.highest.max(number);
                }
            } else if name.starts_with(UNFINISHED) {
                found.unfinished.push(name);
            } else if let Some(number) = name.strip_prefix(LOG).and_then(|n| n.parse().ok()) {
                logs.push((number, size));
                found.highest = found.highest.max(number);
            } else if let Some((_, day, days, number)) = read_name(&name) {
                found.highest = found.highest.max(number);
                match Segment::open_sized(disk, &name, size) {
                    Ok(segment) => found.segments.push(Arc::new(segment)),
                    Err(Unreadable::Newer) => return Err(Unreadable::Newer),
                    Err(Unreadable::Damaged) => {
                        found.holes.push((day, day + days - 1));
                        found.damaged.push(name);
                    }
                    Err(Unreadable::Disk(error)) => {
                        // It may be there again the next time.
                        found.holes.push((day, day + days - 1));
                        found.unread.push(number);
                        tracing::warn!(
                            target: "cave_home_history",
                            "a part of the history of your home cannot be read at the moment \
                             (`{name}`: {error})"
                        );
                    }
                }
            }
        }
        found.segments.sort_by_key(|segment| segment.about.number);
        found.leave_out_replaced(&mut logs);
        logs.sort_unstable();
        for (number, size) in logs {
            found.read_log(disk, number, size)?;
        }
        Ok(found)
    }

    /// A file that was put together from others counts, and the others do
    /// not: the power failed before they were removed.
    fn leave_out_replaced(&mut self, logs: &mut Vec<(u64, u64)>) {
        let segments = self.segments.iter();
        let replaced: Vec<u64> = segments.flat_map(|s| s.about.replaces.clone()).collect();
        self.highest = self
            .highest
            .max(replaced.iter().copied().max().unwrap_or(0));
        for segment in &self.segments {
            if replaced.contains(&segment.about.number) {
                let about = &segment.about;
                self.left.insert(about.number, about.name());
            }
        }
        for (number, _) in logs.iter().filter(|(log, _)| replaced.contains(log)) {
            self.left.insert(*number, log_name(*number));
        }
        let left = &self.left;
        self.segments
            .retain(|segment| !left.contains_key(&segment.about.number));
        logs.retain(|(number, _)| !left.contains_key(number));
    }

    fn read_log(&mut self, disk: &dyn Disk, number: u64, size: u64) -> Result<(), Unreadable> {
        let name = log_name(number);
        let (records, reading) = read_log(disk, &name)?;
        match reading {
            Reading::Newer => return Err(Unreadable::Newer),
            Reading::Damaged if records.is_empty() => self.damaged.push(name),
            Reading::Whole | Reading::Damaged => {
                self.logs.push((number, size));
                if reading == Reading::Damaged {
                    self.damaged_logs.push(number);
                }
            }
        }
        let records = records.into_iter();
        self.records
            .extend(records.map(|(r, ops)| (number, r, ops)));
        Ok(())
    }

    /// Remove what nobody needs, and set aside what nobody can read.
    fn clean(&mut self, disk: &dyn Disk) -> io::Result<()> {
        let is_clean =
            self.unfinished.is_empty() && self.damaged.is_empty() && self.left.is_empty();
        if is_clean {
            return Ok(());
        }
        for name in &self.unfinished {
            disk.remove(name)?;
        }
        for name in &self.damaged {
            set_aside(disk, name)?;
        }
        self.left.retain(|_, name| disk.remove(name).is_err());
        disk.sync_folder()
    }
}

/// Give the file `name`, which cannot be read, a name by which the store
/// leaves it alone, and say so.
pub fn set_aside(disk: &dyn Disk, name: &str) -> io::Result<()> {
    let aside = format!("{DAMAGED}{name}");
    disk.rename(name, &aside)?;
    tracing::warn!(
        target: "cave_home_history",
        "a part of the history of your home is damaged and was set aside as `{aside}`; the rest \
         of the history is there"
    );
    Ok(())
}

/// The day, since 1970 in UTC, in which `at` is.
pub const fn day_of(at: i64) -> i64 {
    at.div_euclid(DAY)
}
