// SPDX-License-Identifier: Apache-2.0
//! cave-home-sign-in — the sign-ins a home makes up at its first start.
//!
//! No sign-in comes with the program, and nobody has to think one up. For each
//! [`Purpose`] the first start makes up a password and writes it into a file
//! in the data folder, every later start reads it, and nothing ever overwrites
//! it: a file that cannot be used stops the start, and the person at the hub
//! decides.
//!
//! # The file
//!
//! It is plain text for a person who types it in somewhere else: a line
//! `name:`, a line `password:`, and remarks that begin with `#`. The name is
//! [`Purpose::USER_NAME`]. The password is groups of four characters, joined by
//! dashes that belong to it. The characters are the [`CHARACTERS`]: small
//! letters and digits without those that are mistaken for one another on paper.
//! Each is drawn evenly from 19, so a group is 17 bits. Anything else in the
//! file counts as damage.
//!
//! # A name and a password of one's own
//!
//! What stands in the file is the sign-in, whoever has written it there: a
//! person can put another name and another password in the place of those from
//! here, and the next start takes them. The name can be any. A password of one's
//! own has [`LENGTHS`] characters, whichever they are, and the start says so when
//! it has not. Blanks and dashes are not counted ([`counts`]), because not
//! everything that asks for a password looks at them.
//!
//! The numbers are those of NIST SP 800-63B-4, "Password Verifiers"
//! (<https://pages.nist.gov/800-63-4/sp800-63b.html>): 15 characters at least
//! when a password is all that somebody needs, not less than 64 at most, and no
//! rules about which ones. A person does not choose them as evenly as they are
//! drawn here, so a password from here may be shorter.
//!
//! What an editor does by itself makes no difference: other ends of lines, a mark
//! in front of the text, a capital letter at the beginning of `name:`.
//!
//! One from here that has lost a character is taken for one of somebody's own if
//! it is still long enough.
//!
//! # Who can read it
//!
//! The file is created with permissions for its owner only, under a name of
//! its own, written to the disk in full, and only then given its real name.
//! So it is at no moment open to other users or there in part, and of two
//! starts at the same moment one gives the file its name and the other finds
//! it and reads it. A file with any permission for other users is refused.
//!
//! # The password
//!
//! It comes from the operating system's random source, `/dev/random`. That
//! waits until the system has collected enough randomness after it was
//! switched on, which matters for a box that boots for the first time, and
//! never afterwards. The password is in no message, no error and no `Debug`
//! output of this crate.
//!
//! # Example
//!
//! ```no_run
//! use cave_home_sign_in::{Purpose, SignIn};
//!
//! /// The greenhouse, which asks for a sign-in of its own.
//! struct Greenhouse;
//!
//! impl Purpose for Greenhouse {
//!     const FILE_NAME: &'static str = "greenhouse-sign-in.txt";
//!     const USER_NAME: &'static str = "gardener";
//!     const GROUPS: usize = 6;
//!     const REMARK: &'static str = "The sign-in for the greenhouse.";
//!     const WHOSE: &'static str = "your greenhouse";
//!     const WHO_NEEDS_IT: &'static str = "your greenhouse then needs";
//! }
//!
//! # fn main() -> Result<(), cave_home_sign_in::SignInError> {
//! let sign_in = SignIn::<Greenhouse>::load_or_create("/var/lib/cave-home".as_ref())?;
//! println!("the sign-in for your greenhouse is in {}", sign_in.path().display());
//! # Ok(())
//! # }
//! ```

mod address;
#[cfg(feature = "tries")]
pub mod tries;

pub use address::counted_as;

use std::fmt;
use std::fs::{self, File};
use std::io::{self, ErrorKind, Read, Write};
use std::marker::PhantomData;
use std::ops::RangeInclusive;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};

/// The characters of a password. Missing are 0/o/q, 1/i/l, 2/z, 5/s, 6/b/8,
/// 9/g/q and u/v: of characters that look alike not one is used.
pub const CHARACTERS: &[u8; 19] = b"acdefhjkmnprtwxy347";

/// How many characters there are between two dashes.
const GROUP: usize = 4;

/// How many characters a password has that a person has chosen. Only those are
/// counted that [count](counts).
pub const LENGTHS: RangeInclusive<usize> = 15..=64;

/// The file is a few lines long. Something larger is not it, and is not
/// read.
const LARGEST_FILE: u64 = 4096;

/// What a sign-in is for: who signs in with it, and what its file is called
/// and says.
///
/// Every purpose is a type of its own, and so is its [`SignIn`]: one cannot be
/// taken for the other in the program, nor its file in the data folder.
pub trait Purpose {
    /// The name of the file in the data folder.
    const FILE_NAME: &'static str;

    /// The name everybody signs in with, unless a person has written another one
    /// into the file.
    const USER_NAME: &'static str;

    /// How many groups of four characters the password has. One is 17 bits.
    const GROUPS: usize;

    /// What the file says above the name and the password, for the person who
    /// opens it.
    const REMARK: &'static str;

    /// Whose sign-in it is, in the messages: `your devices` in "the sign-in
    /// for your devices".
    const WHOSE: &'static str;

    /// Who has to be given a new one: `your devices then need` in "a new
    /// sign-in, which your devices then need".
    const WHO_NEEDS_IT: &'static str;
}

/// The name and the password for the purpose `P`.
pub struct SignIn<P> {
    path: PathBuf,
    entry: Entry,
    is_new: bool,
    purpose: PhantomData<fn() -> P>,
}

/// What stands in the file.
struct Entry {
    name: String,
    password: String,
}

/// Shows where the sign-in is, not what it is.
impl<P> fmt::Debug for SignIn<P> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SignIn")
            .field("path", &self.path)
            .field("is_new", &self.is_new)
            .finish_non_exhaustive()
    }
}

/// Why there is no sign-in to start with. What the file holds is in none of
/// these. `whose` is [`Purpose::WHOSE`].
#[derive(Debug)]
pub enum SignInError {
    /// The data folder cannot be created, or no file can be created in it.
    Folder { folder: PathBuf, reason: io::Error },
    /// The file is there and cannot be read.
    Unreadable {
        whose: &'static str,
        path: PathBuf,
        reason: io::Error,
    },
    /// The file has permissions for other users.
    OpenToOthers { whose: &'static str, path: PathBuf },
    /// The file does not hold a sign-in, or not a whole one.
    Damaged {
        whose: &'static str,
        /// [`Purpose::WHO_NEEDS_IT`]
        who_needs_it: &'static str,
        path: PathBuf,
    },
    /// The password in the file is none from here, and for one of a person's own
    /// it has not enough characters, or too many ([`LENGTHS`]).
    WrongLength {
        whose: &'static str,
        /// [`Purpose::WHO_NEEDS_IT`]
        who_needs_it: &'static str,
        path: PathBuf,
    },
    /// The operating system gave no random numbers.
    NoRandomness {
        whose: &'static str,
        reason: io::Error,
    },
}

impl fmt::Display for SignInError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Folder { folder, reason } => write!(
                f,
                "the data folder `{}` cannot be written ({reason}) — make it writable for \
                 cave-home, or choose another one with `--data-dir`",
                folder.display()
            ),
            Self::Unreadable {
                whose,
                path,
                reason,
            } => write!(
                f,
                "the sign-in for {whose} in `{}` cannot be read ({reason}) — make the file \
                 readable for cave-home",
                path.display()
            ),
            Self::OpenToOthers { whose, path } => write!(
                f,
                "other users of this computer can read or change the sign-in for {whose} in \
                 `{0}` — make it private again with `chmod 600 {0}`; if somebody may have seen \
                 it, delete the file, and the next start makes a new sign-in",
                path.display()
            ),
            Self::Damaged {
                whose,
                who_needs_it,
                path,
            } => write!(
                f,
                "the sign-in for {whose} in `{}` is damaged: it needs one line `name: …` and one \
                 line `password: …`, and a `#` in front of everything else — correct that, put a \
                 saved copy back, or delete the file: the next start makes a new sign-in, which \
                 {who_needs_it}",
                path.display()
            ),
            Self::WrongLength {
                whose,
                who_needs_it,
                path,
            } => write!(
                f,
                "the password for {whose} in `{}` is too short or too long: one of your own has \
                 {} to {} characters, and blanks and dashes do not count — write another one into \
                 the file, or delete it: the next start makes a new sign-in, which {who_needs_it}",
                path.display(),
                LENGTHS.start(),
                LENGTHS.end()
            ),
            Self::NoRandomness { whose, reason } => write!(
                f,
                "this computer could not make up a password for {whose} ({reason})"
            ),
        }
    }
}

impl std::error::Error for SignInError {}

impl<P: Purpose> SignIn<P> {
    /// The sign-in that is in `data_dir` already, `None` if there is none.
    /// Nothing is created.
    ///
    /// # Errors
    /// A [`SignInError`] when the file cannot be used.
    pub fn look(data_dir: &Path) -> Result<Option<Self>, SignInError> {
        let path = data_dir.join(P::FILE_NAME);
        let entry = read::<P>(&path)?;
        Ok(entry.map(|entry| Self {
            path,
            entry,
            is_new: false,
            purpose: PhantomData,
        }))
    }

    /// The sign-in in `data_dir`: the one that is there, or a new one if
    /// there is none. The folder is created if it is missing, for its owner
    /// only.
    ///
    /// # Errors
    /// A [`SignInError`] when the file cannot be used or created. The file
    /// has not been changed then.
    pub fn load_or_create(data_dir: &Path) -> Result<Self, SignInError> {
        let no_randomness = |reason| SignInError::NoRandomness {
            whose: P::WHOSE,
            reason,
        };
        let sign_in = |path, entry, is_new| Self {
            path,
            entry,
            is_new,
            purpose: PhantomData,
        };
        if let Some(there) = Self::look(data_dir)? {
            return Ok(there);
        }
        let path = data_dir.join(P::FILE_NAME);
        let entry = Entry {
            name: P::USER_NAME.to_owned(),
            password: new_password(P::GROUPS).map_err(no_randomness)?,
        };
        let suffix = random_characters(16).map_err(no_randomness)?;
        let is_new = create::<P>(data_dir, &path, &entry, &suffix).map_err(|reason| {
            SignInError::Folder {
                folder: data_dir.to_owned(),
                reason,
            }
        })?;
        if is_new {
            return Ok(sign_in(path, entry, true));
        }
        // Another start was faster. Its sign-in is the one.
        let Some(entry) = read::<P>(&path)? else {
            return Err(SignInError::Unreadable {
                whose: P::WHOSE,
                path,
                reason: ErrorKind::NotFound.into(),
            });
        };
        Ok(sign_in(path, entry, false))
    }
}

impl<P> SignIn<P> {
    /// The file the sign-in is in.
    #[must_use]
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// The name everybody signs in with.
    #[must_use]
    pub fn name(&self) -> &str {
        &self.entry.name
    }

    /// The password, dashes included. It is not to be printed.
    #[must_use]
    pub fn password(&self) -> &str {
        &self.entry.password
    }

    /// Whether this start has created the sign-in.
    #[must_use]
    pub const fn is_new(&self) -> bool {
        self.is_new
    }
}

/// The sign-in in the file at `path`, `None` if there is no such file.
fn read<P: Purpose>(path: &Path) -> Result<Option<Entry>, SignInError> {
    let unreadable = |reason| SignInError::Unreadable {
        whose: P::WHOSE,
        path: path.to_owned(),
        reason,
    };
    let damaged = || SignInError::Damaged {
        whose: P::WHOSE,
        who_needs_it: P::WHO_NEEDS_IT,
        path: path.to_owned(),
    };
    // Looked at before it is opened: opening something that is no file, a
    // named pipe say, might wait for ever.
    match fs::metadata(path) {
        Ok(found) if !found.is_file() => return Err(damaged()),
        Ok(_) => {}
        // Without its folder there is no file either. The folder is seen to
        // when the file is created.
        Err(error) if matches!(error.kind(), ErrorKind::NotFound | ErrorKind::NotADirectory) => {
            return Ok(None);
        }
        Err(error) => return Err(unreadable(error)),
    }
    let file = File::open(path).map_err(unreadable)?;
    let found = file.metadata().map_err(unreadable)?;
    if found.permissions().mode() & 0o077 != 0 {
        return Err(SignInError::OpenToOthers {
            whose: P::WHOSE,
            path: path.to_owned(),
        });
    }
    if found.len() > LARGEST_FILE {
        return Err(damaged());
    }
    let mut content = Vec::new();
    file.take(LARGEST_FILE)
        .read_to_end(&mut content)
        .map_err(unreadable)?;
    let entry = entry_in(&content).ok_or_else(damaged)?;
    if !is_from_here(&entry.password, P::GROUPS) && !is_long_enough(&entry.password) {
        return Err(SignInError::WrongLength {
            whose: P::WHOSE,
            who_needs_it: P::WHO_NEEDS_IT,
            path: path.to_owned(),
        });
    }
    Ok(Some(entry))
}

/// The name and the password in the content of a file, `None` if it has not
/// one of each and nothing else, or something in them that nobody can type.
/// Blank lines, remarks and blanks around the values are allowed: the file has
/// been through an editor.
fn entry_in(content: &[u8]) -> Option<Entry> {
    let mut name = None;
    let mut password = None;
    let text = std::str::from_utf8(content).ok()?;
    // Some editors write this mark in front of every text.
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let (key, value) = line.split_once(':')?;
        let place = match &*key.trim_end().to_ascii_lowercase() {
            "name" => &mut name,
            "password" => &mut password,
            _ => return None,
        };
        let value = value.trim();
        if value.contains(char::is_control) || place.replace(value).is_some() {
            return None;
        }
    }
    Some(Entry {
        name: name.filter(|name| !name.is_empty())?.to_owned(),
        password: password?.to_owned(),
    })
}

/// Whether a character of a password counts for its length.
///
/// Blanks and dashes do not: they are there for whoever reads it, a phone puts
/// them where it likes, and the page for signing in does not look at them.
#[must_use]
pub fn counts(character: char) -> bool {
    let is_dash = matches!(character, '-' | '\u{2010}'..='\u{2015}' | '\u{2212}');
    !is_dash && !character.is_whitespace()
}

/// Whether a person can have chosen `password`.
fn is_long_enough(password: &str) -> bool {
    LENGTHS.contains(&password.chars().filter(|one| counts(*one)).count())
}

/// Whether `text` has the form of the passwords made here, with this many
/// groups.
fn is_from_here(text: &str, groups: usize) -> bool {
    let found: Vec<&str> = text.split('-').collect();
    found.len() == groups
        && found.iter().all(|group| {
            group.len() == GROUP && group.bytes().all(|byte| CHARACTERS.contains(&byte))
        })
}

/// Create the file at `path` in `data_dir`. Returns `false`, with nothing
/// changed, when there is one already.
///
/// `suffix` tells the name the file has while it is written from that of
/// another start.
fn create<P: Purpose>(
    data_dir: &Path,
    path: &Path,
    entry: &Entry,
    suffix: &str,
) -> io::Result<bool> {
    cave_home_files::create_folder(data_dir)?;
    let name = P::FILE_NAME.trim_end_matches(".txt");
    let unfinished = data_dir.join(format!(".{name}-{suffix}"));
    let linked = write_private(&unfinished, &content::<P>(entry))
        // Unlike a rename this does not replace a file that is there.
        .and_then(|()| fs::hard_link(&unfinished, path));
    let removed = fs::remove_file(&unfinished);
    match linked {
        Ok(()) => {
            removed?;
            // The name of the file is on the disk as well.
            File::open(data_dir)?.sync_all()?;
            Ok(true)
        }
        Err(error) if error.kind() == ErrorKind::AlreadyExists => Ok(false),
        Err(error) => Err(error),
    }
}

/// What the file of `P` says.
fn content<P: Purpose>(Entry { name, password }: &Entry) -> String {
    let mut remarks = String::new();
    for line in P::REMARK.lines() {
        remarks.push('#');
        if !line.is_empty() {
            remarks.push(' ');
            remarks.push_str(line);
        }
        remarks.push('\n');
    }
    format!("{remarks}\nname: {name}\npassword: {password}\n")
}

/// Write `content` to a new file that only its owner may read from the moment
/// it exists, and wait until it is on the disk.
fn write_private(path: &Path, content: &str) -> io::Result<()> {
    let mut file = cave_home_files::create(path)?;
    file.write_all(content.as_bytes())?;
    file.sync_all()
}

/// A new password with this many groups of four characters, for a sign-in that is kept
/// somewhere else than in a file of its own.
///
/// # Errors
/// The operating system gave no random numbers.
pub fn password(groups: usize) -> io::Result<String> {
    new_password(groups)
}

/// A new password with this many groups.
fn new_password(groups: usize) -> io::Result<String> {
    let characters = random_characters(groups * GROUP)?;
    let mut password = String::with_capacity(groups * (GROUP + 1));
    for (number, character) in characters.chars().enumerate() {
        if number > 0 && number % GROUP == 0 {
            password.push('-');
        }
        password.push(character);
    }
    Ok(password)
}

/// `count` of the [`CHARACTERS`], each as likely as any other.
fn random_characters(count: usize) -> io::Result<String> {
    /// The largest multiple of 19 a byte reaches: 13 times 19. A byte at or
    /// above it is left out, or the first characters would come up more
    /// often than the last.
    const EVEN: u8 = 247;
    let mut characters = String::with_capacity(count);
    while characters.len() < count {
        let bytes = random::<32>()?;
        let drawn = bytes
            .iter()
            .filter(|byte| **byte < EVEN)
            .map(|byte| char::from(CHARACTERS[usize::from(*byte) % CHARACTERS.len()]));
        characters.extend(drawn.take(count - characters.len()));
    }
    Ok(characters)
}

/// `N` bytes from the operating system's random source, for whatever in the
/// home nobody may be able to guess.
///
/// # Errors
/// The source could not be read.
pub fn random<const N: usize>() -> io::Result<[u8; N]> {
    let mut bytes = [0; N];
    File::open("/dev/random")?.read_exact(&mut bytes)?;
    Ok(bytes)
}
