// SPDX-License-Identifier: Apache-2.0
//! The sign-in for the household's devices: a name and a password, in one
//! file in the data folder.
//!
//! No device connects without it. The first start creates the file, every
//! later start reads it, and nothing ever overwrites it: a file that cannot
//! be used stops the start, and the person at the hub decides.
//!
//! # The file
//!
//! [`FILE_NAME`] is plain text for a person who types it into the web page
//! of a lamp: a line `name:`, a line `password:`, and remarks that begin
//! with `#`. The name is always [`USER_NAME`]. A password is six groups of
//! four characters, joined by dashes that belong to it. The characters are
//! the [`CHARACTERS`]: small letters and digits without those that are
//! mistaken for one another on paper. 24 of them, each drawn evenly from 19,
//! are 101.9 bits. Anything else in the file, a password that lost its last
//! character for one, counts as damage.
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
//! output of this module.

use std::fmt;
use std::fs::{self, DirBuilder, File, OpenOptions};
use std::io::{self, ErrorKind, Read, Write};
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};

/// The name of the file in the data folder.
pub const FILE_NAME: &str = "device-sign-in.txt";

/// The name every device signs in with.
pub const USER_NAME: &str = "home";

/// The characters of a password. Missing are 0/o/q, 1/i/l, 2/z, 5/s, 6/b/8,
/// 9/g/q and u/v: of characters that look alike not one is used.
const CHARACTERS: &[u8; 19] = b"acdefhjkmnprtwxy347";

/// How many characters a password has, and how many there are between two
/// dashes.
const LENGTH: usize = 24;
const GROUP: usize = 4;

/// The file is a few lines long. Something larger is not it, and is not
/// read.
const LARGEST_FILE: u64 = 4096;

/// The name and the password the household's devices sign in with.
pub struct SignIn {
    path: PathBuf,
    password: String,
    is_new: bool,
}

/// Shows where the sign-in is, not what it is.
impl fmt::Debug for SignIn {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SignIn")
            .field("path", &self.path)
            .field("is_new", &self.is_new)
            .finish_non_exhaustive()
    }
}

/// Why there is no sign-in to start with. What the file holds is in none of
/// these.
#[derive(Debug)]
pub enum SignInError {
    /// The data folder cannot be created, or no file can be created in it.
    Folder { folder: PathBuf, reason: io::Error },
    /// The file is there and cannot be read.
    Unreadable { path: PathBuf, reason: io::Error },
    /// The file has permissions for other users.
    OpenToOthers { path: PathBuf },
    /// The file does not hold a sign-in, or not a whole one.
    Damaged { path: PathBuf },
    /// The operating system gave no random numbers.
    NoRandomness(io::Error),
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
            Self::Unreadable { path, reason } => write!(
                f,
                "the sign-in for your devices in `{}` cannot be read ({reason}) — make the file \
                 readable for cave-home",
                path.display()
            ),
            Self::OpenToOthers { path } => write!(
                f,
                "other users of this computer can read or change the sign-in for your devices in \
                 `{0}` — make it private again with `chmod 600 {0}`; if somebody may have seen \
                 it, delete the file, and the next start makes a new sign-in",
                path.display()
            ),
            Self::Damaged { path } => write!(
                f,
                "the sign-in for your devices in `{}` is damaged — put a saved copy back, or \
                 delete the file: the next start makes a new sign-in, which your devices then \
                 need",
                path.display()
            ),
            Self::NoRandomness(reason) => write!(
                f,
                "this computer could not make up a password for your devices ({reason})"
            ),
        }
    }
}

impl std::error::Error for SignInError {}

impl SignIn {
    /// The sign-in in `data_dir`: the one that is there, or a new one if
    /// there is none. The folder is created if it is missing, for its owner
    /// only.
    ///
    /// # Errors
    /// A [`SignInError`] when the file cannot be used or created. The file
    /// has not been changed then.
    pub fn load_or_create(data_dir: &Path) -> Result<Self, SignInError> {
        let path = data_dir.join(FILE_NAME);
        if let Some(password) = read(&path)? {
            return Ok(Self {
                path,
                password,
                is_new: false,
            });
        }
        let password = new_password().map_err(SignInError::NoRandomness)?;
        let suffix = random_characters(16).map_err(SignInError::NoRandomness)?;
        let is_new =
            create(data_dir, &path, &password, &suffix).map_err(|reason| SignInError::Folder {
                folder: data_dir.to_owned(),
                reason,
            })?;
        if is_new {
            return Ok(Self {
                path,
                password,
                is_new,
            });
        }
        // Another start was faster. Its sign-in is the one.
        let Some(password) = read(&path)? else {
            let reason = io::Error::from(ErrorKind::NotFound);
            return Err(SignInError::Unreadable { path, reason });
        };
        Ok(Self {
            path,
            password,
            is_new,
        })
    }

    /// The file the sign-in is in.
    #[must_use]
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// The password, dashes included. It is not to be printed.
    #[must_use]
    pub fn password(&self) -> &str {
        &self.password
    }

    /// Whether this start has created the sign-in.
    #[must_use]
    pub const fn is_new(&self) -> bool {
        self.is_new
    }
}

/// The password in the file at `path`, `None` if there is no such file.
fn read(path: &Path) -> Result<Option<String>, SignInError> {
    let unreadable = |reason| SignInError::Unreadable {
        path: path.to_owned(),
        reason,
    };
    let damaged = || SignInError::Damaged {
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
    let permissions = file.metadata().map_err(unreadable)?.permissions();
    if permissions.mode() & 0o077 != 0 {
        return Err(SignInError::OpenToOthers {
            path: path.to_owned(),
        });
    }
    let mut content = Vec::new();
    file.take(LARGEST_FILE)
        .read_to_end(&mut content)
        .map_err(unreadable)?;
    password_in(&content).map(Some).ok_or_else(damaged)
}

/// The password in the content of a file, `None` if it is not a whole
/// sign-in and nothing else. Blank lines, remarks and blanks around the
/// values are allowed: the file may have been through an editor.
fn password_in(content: &[u8]) -> Option<String> {
    let mut name = None;
    let mut password = None;
    for line in std::str::from_utf8(content).ok()?.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let (key, value) = line.split_once(':')?;
        let place = match key.trim_end() {
            "name" => &mut name,
            "password" => &mut password,
            _ => return None,
        };
        if place.replace(value.trim()).is_some() {
            return None;
        }
    }
    let password = password.filter(|password| is_password(password))?;
    (name == Some(USER_NAME)).then(|| password.to_owned())
}

/// Whether `text` has the form of the passwords made here.
fn is_password(text: &str) -> bool {
    let groups: Vec<&str> = text.split('-').collect();
    groups.len() == LENGTH / GROUP
        && groups.iter().all(|group| {
            group.len() == GROUP && group.bytes().all(|byte| CHARACTERS.contains(&byte))
        })
}

/// Create the file at `path` in `data_dir`. Returns `false`, with nothing
/// changed, when there is one already.
///
/// `suffix` tells the name the file has while it is written from that of
/// another start.
fn create(data_dir: &Path, path: &Path, password: &str, suffix: &str) -> io::Result<bool> {
    DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(data_dir)?;
    let unfinished = data_dir.join(format!(".device-sign-in-{suffix}"));
    let linked = write_private(&unfinished, password)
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

/// Write a sign-in to a new file that only its owner may read from the
/// moment it exists, and wait until it is on the disk.
fn write_private(path: &Path, password: &str) -> io::Result<()> {
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(path)?;
    let text = format!(
        "# The sign-in for the devices in your home.\n\
         #\n\
         # Type this name and this password, dashes included, into every device that\n\
         # connects to your home. Small letters and digits only.\n\
         #\n\
         # Keep this file private. Your home reads it at every start and never\n\
         # changes it. If you delete it, the next start makes a new sign-in, and\n\
         # every device needs the new one.\n\
         \n\
         name: {USER_NAME}\n\
         password: {password}\n"
    );
    file.write_all(text.as_bytes())?;
    file.sync_all()
}

/// A new password.
fn new_password() -> io::Result<String> {
    let characters = random_characters(LENGTH)?;
    let mut password = String::with_capacity(LENGTH + LENGTH / GROUP);
    for (number, character) in characters.chars().enumerate() {
        if number > 0 && number % GROUP == 0 {
            password.push('-');
        }
        password.push(character);
    }
    Ok(password)
}

/// `count` of the [`CHARACTERS`], each as likely as any other, from the
/// operating system's random source.
fn random_characters(count: usize) -> io::Result<String> {
    /// The largest multiple of 19 a byte reaches: 13 times 19. A byte at or
    /// above it is left out, or the first characters would come up more
    /// often than the last.
    const EVEN: u8 = 247;
    let mut source = File::open("/dev/random")?;
    let mut characters = String::with_capacity(count);
    let mut bytes = [0_u8; 32];
    while characters.len() < count {
        source.read_exact(&mut bytes)?;
        let drawn = bytes
            .iter()
            .filter(|byte| **byte < EVEN)
            .map(|byte| char::from(CHARACTERS[usize::from(*byte) % CHARACTERS.len()]));
        characters.extend(drawn.take(count - characters.len()));
    }
    Ok(characters)
}
