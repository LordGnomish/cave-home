// SPDX-License-Identifier: Apache-2.0
//! A disk that is held by the test.

use cave_home_mqtt::storage::Disk;
use std::io::{self, Read};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

/// What becomes of the bytes a power cut has caught on their way.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Torn {
    /// Those that had been written are there, and no more.
    Short,
    /// The file has its new length, with zeros where nothing has been written.
    Zeros,
    /// The same with something else that was on the card.
    Other,
}

#[derive(Default)]
pub struct Contents {
    pub file: Option<Vec<u8>>,
    pub new: Option<Vec<u8>>,
    pub aside: Option<Vec<u8>>,
    /// How many steps are left until the power fails: one for each byte, and one
    /// for each other thing that is done.
    pub steps: Option<(usize, Torn)>,
    /// The disk takes nothing.
    pub is_broken: bool,
    /// So many bytes fit on it.
    pub capacity: Option<usize>,
    /// It tells how much room is left.
    pub says_its_room: bool,
    /// The file cannot be read either.
    pub is_unreadable: bool,
    /// So many times reading the file ends with an error after some bytes.
    pub misread: usize,
    /// So many times a new file takes its place, and the disk says that something
    /// has gone wrong.
    pub misreports: usize,
    /// How often a new file was begun.
    pub begun: usize,
    /// How often something was brought to the disk, and how many bytes.
    pub writes: usize,
    pub bytes: usize,
}

/// A memory card. A clone is the same card.
#[derive(Clone, Default)]
pub struct Card(pub Arc<Mutex<Contents>>);

impl Card {
    pub fn with(file: Vec<u8>) -> Self {
        let card = Self::default();
        card.contents().file = Some(file);
        card
    }

    pub fn contents(&self) -> MutexGuard<'_, Contents> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub fn file(&self) -> Vec<u8> {
        self.contents().file.clone().unwrap_or_default()
    }

    pub fn break_down(&self, is_broken: bool) {
        self.contents().is_broken = is_broken;
    }

    /// The power fails after `steps`.
    pub fn power_fails_after(&self, steps: usize, torn: Torn) {
        self.contents().steps = Some((steps, torn));
    }

    /// The same card once the power is back. A new file that has not taken the
    /// place of the old one stays where it is.
    pub fn after_power_cut(&self) -> Self {
        let before = self.contents();
        let card = Self::default();
        card.contents().file.clone_from(&before.file);
        card.contents().new.clone_from(&before.new);
        drop(before);
        card
    }
}

/// A place on the card that cannot be read.
struct Bad;

impl Read for Bad {
    fn read(&mut self, _: &mut [u8]) -> io::Result<usize> {
        Err(io::Error::other("the card does not answer"))
    }
}

impl Contents {
    /// How much room there is, apart from `other` bytes that are in none of the
    /// files at the moment.
    fn room(&self, other: usize) -> Option<usize> {
        let files = [&self.file, &self.new, &self.aside].into_iter().flatten();
        let taken: usize = files.map(Vec::len).sum();
        Some(self.capacity?.saturating_sub(taken + other))
    }

    /// Take one step, if there is still power.
    fn step(&mut self) -> io::Result<()> {
        if self.is_broken {
            return Err(io::Error::from(io::ErrorKind::StorageFull));
        }
        match &mut self.steps {
            Some((0, _)) => Err(io::Error::other("there is no power")),
            Some((left, _)) => {
                *left -= 1;
                Ok(())
            }
            None => Ok(()),
        }
    }

    /// Write `bytes` behind `file`, as far as there is power.
    fn write(&mut self, mut file: Vec<u8>, bytes: &[u8]) -> (Vec<u8>, io::Result<()>) {
        if self.is_broken {
            // A disk that is full takes some of it.
            file.extend_from_slice(&bytes[..bytes.len() / 2]);
            return (file, Err(io::Error::from(io::ErrorKind::StorageFull)));
        }
        if self.room(file.len()).is_some_and(|room| bytes.len() > room) {
            return (file, Err(io::Error::from(io::ErrorKind::StorageFull)));
        }
        self.bytes += bytes.len();
        let Some((left, torn)) = self.steps else {
            file.extend_from_slice(bytes);
            return (file, Ok(()));
        };
        let written = left.min(bytes.len());
        self.steps = Some((left - written, torn));
        file.extend_from_slice(&bytes[..written]);
        if written == bytes.len() {
            return (file, Ok(()));
        }
        let rest = bytes.len() - written;
        match torn {
            Torn::Short => {}
            Torn::Zeros => file.resize(file.len() + rest, 0),
            Torn::Other => file.extend((0..rest).map(|n| u8::try_from(n * 31 % 251).unwrap_or(7))),
        }
        (file, Err(io::Error::other("there is no power")))
    }
}

impl Disk for Card {
    fn room(&self) -> Option<u64> {
        let contents = self.contents();
        let room = contents.room(0).filter(|_| contents.says_its_room);
        drop(contents);
        room.and_then(|room| u64::try_from(room).ok())
    }

    fn name(&self) -> String {
        "card/messages".to_owned()
    }

    fn read(&mut self) -> io::Result<Option<Box<dyn Read + '_>>> {
        let mut contents = self.contents();
        if contents.is_unreadable {
            return Err(io::Error::other("the card does not answer"));
        }
        let file = contents.file.clone();
        let is_misread = contents.misread > 0;
        contents.misread = contents.misread.saturating_sub(1);
        drop(contents);
        Ok(file.map(|mut file| {
            if is_misread {
                file.truncate(2000);
                return Box::new(io::Cursor::new(file).chain(Bad)) as Box<dyn Read>;
            }
            Box::new(io::Cursor::new(file))
        }))
    }

    fn keep(&mut self) -> io::Result<String> {
        let mut contents = self.contents();
        contents.step()?;
        let file = contents.file.clone();
        contents.aside = file;
        drop(contents);
        Ok("card/messages.unreadable".to_owned())
    }

    fn append(&mut self, bytes: &[u8]) -> io::Result<()> {
        let mut contents = self.contents();
        let file = contents.file.take();
        let file = file.ok_or_else(|| io::Error::from(io::ErrorKind::NotFound))?;
        let (file, result) = contents.write(file, bytes);
        contents.file = Some(file);
        result?;
        contents.writes += 1;
        // It is all there, and nobody has heard of it yet.
        contents.step()
    }

    fn begin(&mut self) -> io::Result<()> {
        let mut contents = self.contents();
        contents.step()?;
        contents.new = Some(Vec::new());
        contents.begun += 1;
        drop(contents);
        Ok(())
    }

    fn add(&mut self, bytes: &[u8]) -> io::Result<()> {
        let mut contents = self.contents();
        let new = contents.new.take();
        let new = new.ok_or_else(|| io::Error::from(io::ErrorKind::NotFound))?;
        let (new, result) = contents.write(new, bytes);
        // One that is of no use does not take the room.
        if result.is_ok() || contents.capacity.is_none() {
            contents.new = Some(new);
        }
        result
    }

    fn replace(&mut self) -> io::Result<()> {
        let mut contents = self.contents();
        contents.step()?;
        contents.file = contents.new.take();
        contents.writes += 1;
        if contents.misreports > 0 {
            contents.misreports -= 1;
            return Err(io::Error::other("the card does not answer"));
        }
        contents.step()
    }

    fn set_aside(&mut self) -> io::Result<String> {
        let mut contents = self.contents();
        contents.step()?;
        contents.aside = contents.file.take();
        drop(contents);
        Ok("card/messages.unreadable".to_owned())
    }
}
