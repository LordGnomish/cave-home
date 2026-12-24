// SPDX-License-Identifier: Apache-2.0
//! The copies of one home.

use crate::BackupError;
use crate::contents::{About, Contents};
use crate::copying::{Copying, Order, Part, hex};
use crate::folder::Files;
use crate::held::Held;
use crate::keep::Keep;
use crate::key::{Lock, RecoveryKey};
use crate::place::{Place, Unfinished};
use crate::reader::{as_owner_of, is_for_somebody_else};
use crate::reading::{Nowhere, read};
use crate::settings::{LOCK, Made, Problem, SCRATCH, STATUS, Settings, Status};
use cave_home_hub::Clock;
use jiff::tz::TimeZone;
use jiff::{SignedDuration, Timestamp};
use sha2::{Digest, Sha256};
use std::fs::{self, File, OpenOptions};
use std::io::{self, BufWriter, ErrorKind, Write};
use std::os::fd::AsRawFd;
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

/// The copies of the home in one data folder. The home may run meanwhile, in
/// this program or in another one.
#[derive(Clone)]
pub struct Backup {
    data_dir: PathBuf,
    about: About,
    parts: Vec<Arc<dyn Part>>,
    without: Vec<PathBuf>,
    clock: Clock,
    is_over: Arc<AtomicBool>,
}

/// A place, or a key, that is chosen and does not count yet. Nothing has been
/// changed, and nothing is if this is dropped.
#[must_use = "a choice counts when it is saved"]
pub struct Choice<'a> {
    backup: &'a Backup,
    /// What counted when the choice began.
    before: Option<Settings>,
    settings: Settings,
    /// The place, if it is chosen.
    place: Option<Place>,
    chosen: Chosen,
}

impl Choice<'_> {
    /// What is chosen, with the new key if there is one.
    #[must_use]
    pub const fn chosen(&self) -> &Chosen {
        &self.chosen
    }

    /// Of which day the new key is, for the paper.
    #[must_use]
    pub fn key_day(&self) -> Option<String> {
        let made = self.settings.key_made?;
        Some(self.backup.day(made))
    }

    /// Have it count from now on.
    ///
    /// # Errors
    /// It does not count, and a new key is of no use: it cannot be saved, a copy
    /// is being made ([`BackupError::Busy`]), or somebody else has chosen
    /// meanwhile, which is the same error.
    pub fn save(self) -> Result<Chosen, BackupError> {
        let _lock = self.backup.lock()?;
        if Settings::load(&self.backup.data_dir)? != self.before {
            return Err(BackupError::Busy);
        }
        if let Some(place) = &self.place {
            place.mark(&self.settings.home)?;
        }
        self.settings.save(&self.backup.data_dir)?;
        Ok(self.chosen)
    }
}

/// A place that was chosen.
#[derive(Debug)]
pub struct Chosen {
    /// The key for the copies if there was none before. It has to be shown to a
    /// person now: it is kept nowhere.
    pub key: Option<RecoveryKey>,
    /// The folder.
    pub folder: PathBuf,
    /// Whether the copies are on the same disk as the home, and break together
    /// with it.
    pub is_on_the_same_disk: bool,
}

impl Backup {
    /// The copies of the home in `data_dir`. Everything in there is copied that
    /// can be; a part that needs more than that is
    /// [added](Self::with_part).
    #[must_use]
    pub fn new(data_dir: impl Into<PathBuf>, about: About) -> Self {
        Self {
            data_dir: data_dir.into(),
            about,
            parts: Vec::new(),
            without: [STATUS, LOCK, SCRATCH, "lost+found"]
                .map(PathBuf::from)
                .into(),
            clock: Clock::system(),
            is_over: Arc::default(),
        }
    }

    /// Have `part` copy its files itself.
    #[must_use]
    pub fn with_part(mut self, part: Arc<dyn Part>) -> Self {
        self.without.extend(part.owns());
        self.parts.push(part);
        self
    }

    /// Leave a file or a folder of the data folder out, because the home can do
    /// without.
    #[must_use]
    pub fn leaving_out(mut self, path: impl Into<PathBuf>) -> Self {
        self.without.push(path.into());
        self
    }

    /// Go by the clock of the home, which says when the copies are made and when
    /// its days begin. It is that of the computer unless something else is
    /// said.
    #[must_use]
    pub fn by_clock(mut self, clock: Clock) -> Self {
        self.clock = clock;
        self
    }

    pub(crate) fn now(&self) -> Timestamp {
        Timestamp::from_second(self.clock.now().unix_timestamp()).unwrap_or_default()
    }

    /// The time zone of the home.
    pub(crate) fn zone(&self) -> TimeZone {
        let name = self.clock.zone();
        let zone = name.and_then(|name| TimeZone::get(name).ok());
        zone.unwrap_or_else(TimeZone::system)
    }

    /// The data folder.
    #[must_use]
    pub fn data_dir(&self) -> &Path {
        &self.data_dir
    }

    /// Have the copies go to `folder` from now on, and save that at once.
    ///
    /// # Errors
    /// Those of [`choosing`](Self::choosing) and [`Choice::save`].
    pub fn choose(&self, folder: &Path) -> Result<Chosen, BackupError> {
        self.choosing(folder)?.save()
    }

    /// Get ready to have the copies go to `folder`. The first time a key is made
    /// up for them. It counts once the choice is [saved](Choice::save), which is
    /// to be done when a person has seen the key.
    ///
    /// The folder has to exist: one that is made up would be on the disk of the
    /// hub if the stick is not plugged in.
    ///
    /// # Errors
    /// It cannot be the place.
    pub fn choosing(&self, folder: &Path) -> Result<Choice<'_>, BackupError> {
        let home = self.home()?;
        let before = Settings::load(&self.data_dir)?;
        let folder = match fs::canonicalize(folder) {
            Ok(folder) => folder,
            Err(error) if error.kind() == ErrorKind::NotFound => {
                return Err(BackupError::NotThere {
                    folder: folder.to_owned(),
                });
            }
            Err(reason) => return Err(BackupError::writing(folder, reason)),
        };
        if folder.starts_with(&home) {
            return Err(BackupError::InsideHome { folder });
        }
        let (settings, key) = before.clone().map_or_else(
            || {
                let key = RecoveryKey::make();
                let lock = key.lock().to_string();
                // Made from random numbers, it is one itself.
                let mut number = hex(&Sha256::digest(&lock).into());
                number.truncate(16);
                let settings = Settings::new(number, folder.clone(), lock, self.now());
                (settings, Some(key))
            },
            |before| {
                let folder = folder.clone();
                (Settings { folder, ..before }, None)
            },
        );
        let place = Place::choose(&folder, &settings.home, &self.data_dir)?;
        let failed = |reason| BackupError::writing(&folder, reason);
        let is_on_the_same_disk = place.is_on_the_disk_of(&home).map_err(failed)?;
        Ok(Choice {
            backup: self,
            before,
            settings,
            place: Some(place),
            chosen: Chosen {
                key,
                folder,
                is_on_the_same_disk,
            },
        })
    }

    /// Where the data folder really is.
    fn home(&self) -> Result<PathBuf, BackupError> {
        fs::canonicalize(&self.data_dir).map_err(|reason| BackupError::NoHome {
            folder: self.data_dir.clone(),
            reason,
        })
    }

    pub(crate) fn settings(&self) -> Result<Settings, BackupError> {
        self.home()?;
        Settings::load(&self.data_dir)?.ok_or(BackupError::NoPlaceChosen)
    }

    /// Where the copies go, `None` if nobody has said that yet.
    ///
    /// # Errors
    /// The file that says so cannot be used.
    pub fn place(&self) -> Result<Option<PathBuf>, BackupError> {
        Ok(Settings::load(&self.data_dir)?.map(|settings| settings.folder))
    }

    /// Have this many copies kept, and remove those that are too many at once:
    /// the stick may be full. Returns their names. If the place is not there,
    /// they go with the next copy.
    ///
    /// # Errors
    /// Nobody has chosen a place yet, a copy is being made, or it cannot be
    /// saved.
    pub fn keep(&self, keep: Keep) -> Result<Vec<String>, BackupError> {
        self.settings()?;
        let _lock = self.lock()?;
        let settings = self.settings()?;
        let (folder, home) = (settings.folder.clone(), settings.home.clone());
        Settings { keep, ..settings }.save(&self.data_dir)?;
        let Ok(place) = Place::open(&folder, &home, &self.data_dir) else {
            return Ok(Vec::new());
        };
        let last_whole = self.status().unwrap_or_default().last_whole;
        self.tidy(&place, keep, self.now(), last_whole.as_deref())
    }

    /// How many copies are kept, `None` if nobody has chosen a place yet.
    ///
    /// # Errors
    /// The file that says so cannot be used.
    pub fn kept(&self) -> Result<Option<Keep>, BackupError> {
        Ok(Settings::load(&self.data_dir)?.map(|settings| settings.keep))
    }

    /// Make up another key, for the copies from now on, and save that at once.
    /// The ones there are still need the one before. It has to be shown to a
    /// person now: it is kept nowhere.
    ///
    /// # Errors
    /// Those of [`changing_key`](Self::changing_key) and [`Choice::save`].
    pub fn new_key(&self) -> Result<RecoveryKey, BackupError> {
        let chosen = self.changing_key()?.save()?;
        chosen.key.ok_or(BackupError::NoPlaceChosen)
    }

    /// Get ready to have another key. It counts once the choice is
    /// [saved](Choice::save), which is to be done when a person has seen it.
    ///
    /// # Errors
    /// Nobody has chosen a place yet.
    pub fn changing_key(&self) -> Result<Choice<'_>, BackupError> {
        let before = self.settings()?;
        let new = RecoveryKey::make();
        let settings = Settings {
            key: new.lock().to_string(),
            key_made: Some(self.now()),
            ..before.clone()
        };
        Ok(Choice {
            backup: self,
            chosen: Chosen {
                key: Some(new),
                folder: before.folder.clone(),
                is_on_the_same_disk: false,
            },
            before: Some(before),
            settings,
            place: None,
        })
    }

    /// Of which day the key is that opens new copies, for a person who looks for
    /// the right paper. `None` if there is none, or nobody knows.
    ///
    /// # Errors
    /// The file that says so cannot be used.
    pub fn key_day(&self) -> Result<Option<String>, BackupError> {
        let settings = Settings::load(&self.data_dir)?;
        let made = settings.and_then(|settings| settings.key_made);
        Ok(made.map(|made| self.day(made)))
    }

    fn day(&self, time: Timestamp) -> String {
        let date = self.zone().to_datetime(time).date();
        date.strftime("%-d %B %Y").to_string()
    }

    /// How the copies are doing.
    ///
    /// # Errors
    /// The file that says so cannot be used.
    pub fn status(&self) -> Result<Status, BackupError> {
        Status::load(&self.data_dir)
    }

    /// Whether the last good copy is still where it was put. A stick may have
    /// gone, or somebody has removed the file.
    ///
    /// # Errors
    /// What is known about the copies cannot be read.
    pub fn last_is_there(&self) -> Result<bool, BackupError> {
        let last = self.status()?.last_good;
        Ok(last.is_some_and(|last| last.folder.join(last.name).is_file()))
    }

    /// See whether this program can write where the copies go, without making one.
    ///
    /// The home makes those of every night as the user it runs as, and with the
    /// limits it has. That root can write there says nothing about that.
    ///
    /// # Errors
    /// Why it cannot, or that a copy is being made just now.
    pub fn can_write(&self) -> Result<(), BackupError> {
        let settings = self.settings()?;
        let _lock = self.lock()?;
        let place = Place::open(&settings.folder, &settings.home, &self.data_dir)?;
        // It goes again at the end of this.
        let copy = place.begin()?;
        let written = (&copy.file).write_all(b"?");
        written.map_err(|reason| BackupError::writing(&settings.folder, reason))
    }

    /// Write down that the home goes without a place for its copies, and since
    /// when, for its next start.
    pub(crate) fn goes_without_place(&self, since: Timestamp) -> Result<(), BackupError> {
        let _lock = self.lock()?;
        // The command may have chosen one by now, and said how that went.
        if Settings::load(&self.data_dir)?.is_some() {
            return Ok(());
        }
        let status = Status {
            without_place_since: Some(since),
            ..self.status()?
        };
        status.save(&self.data_dir)
    }

    /// Have a copy that is being made come to its end, and make no other. It is
    /// for a program that stops.
    pub fn stop(&self) {
        self.is_over.store(true, Ordering::Relaxed);
    }

    /// Make a copy now, look at it once more, and remove those that are too
    /// many. This takes as long as the disk needs, so it is not to be called
    /// from a task.
    ///
    /// # Errors
    /// There is no new copy. Those that were there are as they were. Except when
    /// nobody has chosen a place, another copy is being made or the program
    /// stops, [`status`](Self::status) says so as well.
    pub fn make(&self) -> Result<Made, BackupError> {
        let settings = self.settings()?;
        let _lock = self.lock()?;
        // One that cannot be read says nothing that has to be kept.
        let before = self.status().unwrap_or_default();
        let result = self.try_make(&settings, before.last_whole.as_deref());
        let now = self.now();
        let status = match &result {
            Ok(made) => Status {
                last_good: Some(made.clone()),
                last_whole: if made.warning().is_none() {
                    Some(made.name.clone())
                } else {
                    before.last_whole
                },
                problem: None,
                without_place_since: None,
            },
            Err(BackupError::Stopped) => before,
            Err(error) => Status {
                last_good: before.last_good,
                last_whole: before.last_whole,
                problem: Some(Problem {
                    since: before.problem.map_or(now, |problem| problem.since),
                    tried: now,
                    what: error.to_string(),
                    kind: error.kind(),
                }),
                without_place_since: None,
            },
        };
        if let Err(error) = status.save(&self.data_dir) {
            tracing::warn!(target: "cave_home_backup", "{error}");
        }
        result
    }

    fn lock(&self) -> Result<Held, BackupError> {
        let path = self.data_dir.join(LOCK);
        let failed = |reason| BackupError::Settings {
            path: path.clone(),
            reason,
        };
        // It has just been made, or it is there. Nothing else counts, and least
        // of all a link to something.
        let file = match cave_home_files::create(&path) {
            Err(error) if error.kind() == ErrorKind::AlreadyExists => open_itself(&path),
            file => file,
        };
        let file = file.map_err(failed)?;
        Held::new(file).map_err(failed)?.ok_or(BackupError::Busy)
    }

    /// `last_whole` is the name of the last copy that lacks nothing.
    fn try_make(&self, settings: &Settings, last_whole: Option<&str>) -> Result<Made, BackupError> {
        let Ok(lock) = settings.key.parse::<Lock>() else {
            return Err(BackupError::DamagedSettings {
                path: self.data_dir.join(crate::settings::SETTINGS),
            });
        };
        let place = Place::open(&settings.folder, &settings.home, &self.data_dir)?;
        if let Err(error) = place.give() {
            // The copy is made all the same, and the command says whether the home
            // can make the next one.
            tracing::debug!(target: "cave_home_backup", "{}: {error}", settings.folder.display());
        }
        let there = place.copies()?;
        let mut made = self.now();
        while there.contains_key(&made) {
            made += SignedDuration::from_secs(1);
        }
        let scratch = Scratch::new(self.data_dir.join(SCRATCH));
        // Known to nobody, and gone when this is over: with it the copy can be
        // opened once to look at it, which the key of the hub cannot do.
        let once = RecoveryKey::make();
        let order = Order {
            about: &self.about,
            made,
            locks: &[lock, once.lock()],
            place: &settings.folder,
            scratch: &scratch.0,
        };
        let copy = place.begin()?;
        let written = self.write(&order, place.identity()?, &copy, &once);
        let (contents, bytes) = written.map_err(|error| match error {
            BackupError::Full { folder } => {
                let newest = there.values().next_back();
                let can_go = |name: &&String| Some(*name) != newest && last_whole != Some(*name);
                match there.values().find(can_go).cloned() {
                    Some(oldest) => BackupError::FullOfCopies { folder, oldest },
                    None => BackupError::Full { folder },
                }
            }
            error => error,
        })?;
        drop(scratch);
        let failed = |reason| BackupError::writing(&settings.folder, reason);
        let made = Made {
            made,
            name: copy.finish(made).map_err(failed)?,
            folder: settings.folder.clone(),
            bytes,
            left_out: contents.left_out,
            left_out_more: contents.left_out_more,
        };
        // The last copy with everything stays. If nobody knows which one that is,
        // all of them do.
        let whole = if made.warning().is_none() {
            Some(made.name.as_str())
        } else {
            last_whole.filter(|whole| there.values().any(|name| name == whole))
        };
        if whole.is_some() {
            // A copy that is one too many is no reason to call this one bad.
            if let Err(error) = self.tidy(&place, settings.keep, made.made, whole) {
                tracing::warn!(target: "cave_home_backup", "{error}");
            }
        }
        Ok(made)
    }

    /// Write the copy, and read again what the disk has of it. Returns what is in
    /// it, and its size.
    fn write(
        &self,
        order: &Order<'_>,
        copies: (u64, u64),
        copy: &Unfinished<'_>,
        once: &RecoveryKey,
    ) -> Result<(Contents, u64), BackupError> {
        let failed = |reason| BackupError::writing(order.place, reason);
        let not_stopped = |error| {
            if self.is_over.load(Ordering::Relaxed) {
                BackupError::Stopped
            } else {
                error
            }
        };
        let mut out = BufWriter::with_capacity(
            1 << 17,
            Stoppable {
                file: &copy.file,
                is_over: &self.is_over,
            },
        );
        let contents = order
            .write(&mut out, |copying| self.copy(copying, copies))
            .and_then(|contents| {
                out.flush().map_err(failed)?;
                Ok(contents)
            })
            .map_err(not_stopped)?;
        drop(out);
        let written = copy.read_again().map_err(failed)?;
        let bytes = written.metadata().map_err(failed)?.len();
        let written = Stoppable {
            file: &written,
            is_over: &self.is_over,
        };
        let found = read(
            written,
            order.place,
            once,
            &self.about.program,
            &mut Nowhere,
        );
        if found.is_ok_and(|found| found == contents) {
            Ok((contents, bytes))
        } else {
            Err(not_stopped(BackupError::NotAsWritten {
                folder: order.place.to_owned(),
            }))
        }
    }

    fn copy(&self, copying: &mut Copying<'_>, copies: (u64, u64)) -> Result<(), BackupError> {
        let unreadable = |reason| BackupError::Unreadable {
            path: PathBuf::new(),
            reason,
        };
        let folder = File::open(&self.data_dir).map_err(unreadable)?;
        let about = folder.metadata().map_err(unreadable)?;
        // Whom it belongs to may not get through the folders above it.
        let root = if is_for_somebody_else(&about) {
            PathBuf::from(format!("/proc/self/fd/{}", folder.as_raw_fd()))
        } else {
            self.data_dir.clone()
        };
        let read = || {
            for part in &self.parts {
                part.copy(copying)?;
            }
            let files = Files {
                root: &root,
                without: &self.without,
                copies,
            };
            files.copy(copying)
        };
        as_owner_of(&about, read).map_err(unreadable)?
    }

    /// Remove the copies that are too many, and return their names. The newest
    /// one and `whole` stay.
    fn tidy(
        &self,
        place: &Place,
        keep: Keep,
        now: Timestamp,
        whole: Option<&str>,
    ) -> Result<Vec<String>, BackupError> {
        let copies = place.copies()?;
        let times = copies.keys().copied().collect();
        let newest = copies.values().next_back();
        let mut gone = Vec::new();
        for time in keep.too_many(&times, now, &self.zone()) {
            let name = copies.get(&time);
            let can_go = |name: &&String| Some(*name) != newest && whole != Some(*name);
            if let Some(name) = name.filter(can_go) {
                place.remove(name)?;
                gone.push(name.clone());
            }
        }
        gone.sort();
        Ok(gone)
    }
}

/// The file at `path`, open, unless a link has that name.
pub fn open_itself(path: &Path) -> io::Result<File> {
    let flags = rustix::fs::OFlags::NOFOLLOW | rustix::fs::OFlags::NONBLOCK;
    let flags = i32::try_from(flags.bits()).map_err(io::Error::other)?;
    OpenOptions::new().read(true).custom_flags(flags).open(path)
}

/// The folder for what the parts need while they copy.
struct Scratch(PathBuf);

impl Scratch {
    /// A program that was killed may have left one.
    fn new(path: PathBuf) -> Self {
        let _ = fs::remove_dir_all(&path);
        Self(path)
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// A file that is an error as soon as the program stops.
struct Stoppable<'a> {
    file: &'a File,
    is_over: &'a AtomicBool,
}

impl Stoppable<'_> {
    fn go_on(&self) -> io::Result<()> {
        if self.is_over.load(Ordering::Relaxed) {
            return Err(io::Error::other("the program stops"));
        }
        Ok(())
    }
}

impl Write for Stoppable<'_> {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.go_on()?;
        self.file.write(bytes)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.file.flush()
    }
}

impl io::Read for Stoppable<'_> {
    fn read(&mut self, into: &mut [u8]) -> io::Result<usize> {
        self.go_on()?;
        self.file.read(into)
    }
}
