// SPDX-License-Identifier: Apache-2.0
//! The sign-ins of the household: a name with a password, for the app on a
//! phone, and tokens, for a program.
//!
//! Whoever is new gets a password and a token. They are made here, so that
//! nobody uses the password of their mail account, and they are told once, in
//! [`NOTE_NAME`]. What stays is in [`FILE_NAME`]: of a password its Argon2id
//! hash, and of a token, which nobody can guess, the SHA-256 hash. Neither
//! file can be read by other users of the computer, and one that can is not
//! used.
//!
//! Argon2 takes its time on purpose, and an app sends the password with every
//! request. So a password that was right is remembered until the program ends,
//! as a hash with a key that is never written down. Passwords that are looked
//! at with Argon2 wait for one another, two at a time.

use super::{journal, secrets};
use argon2::{Argon2, PasswordHasher, PasswordVerifier};
use parking_lot::Mutex;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fmt::Write;
use std::io::{self, ErrorKind};
use std::path::{Path, PathBuf};
use thiserror::Error;
use tokio::sync::Semaphore;
use tokio::task::spawn_blocking;

/// The name of the file with the sign-ins in the data folder. No password can
/// be read from it.
pub const FILE_NAME: &str = "notifications-accounts.json";

/// The name of the file that tells a person the new ones.
pub const NOTE_NAME: &str = "notifications-sign-in.txt";

/// The longest password that is looked at.
const LONGEST: usize = 1024;

/// How many passwords are looked at with Argon2 at the same time. Each takes
/// 19 MiB of memory and a processor.
const AT_ONCE: usize = 2;

/// What somebody signs in with. It is told once and cannot be asked for
/// again, only made anew.
#[derive(Clone, PartialEq, Eq)]
pub struct SignIn {
    /// The name, `anna` say.
    pub name: String,
    pub password: String,
    /// For a program, in the place of name and password.
    pub token: String,
}

/// Shows whose it is, not what it is.
impl std::fmt::Debug for SignIn {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SignIn")
            .field("name", &self.name)
            .finish_non_exhaustive()
    }
}

/// Why the sign-ins cannot be used. The sentences are for the person at the
/// hub.
#[derive(Debug, Error)]
pub enum AccountsError {
    #[error(
        "the sign-ins for the messages of your home in `{}` cannot be read ({reason}) — make the \
         file readable for cave-home", path.display()
    )]
    Unreadable { path: PathBuf, reason: io::Error },
    #[error(
        "other users of this computer can read or change `{0}` — make it private again with \
         `chmod 600 {0}`; if somebody may have seen what is in it, delete the file, and the next \
         start makes new sign-ins", path.display()
    )]
    OpenToOthers { path: PathBuf },
    #[error(
        "the sign-ins for the messages of your home in `{}` are damaged — put a saved copy back, \
         or delete the file: the next start makes new sign-ins, which your phones then need",
        path.display()
    )]
    Damaged { path: PathBuf },
    #[error(
        "the sign-ins for the messages of your home cannot be saved in `{}` ({reason}) — make \
         room on the disk, and make the folder writable for cave-home", path.display()
    )]
    NotSaved { path: PathBuf, reason: io::Error },
    #[error("this computer could not make up a password ({0})")]
    NoSecret(String),
    #[error("nobody with the name `{0}` can sign in")]
    Nobody(String),
}

/// What is in the file.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct Kept {
    accounts: BTreeMap<String, Account>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct Account {
    /// As Argon2id writes it: `$argon2id$v=19$…`.
    password: String,
    /// The SHA-256 of each token.
    tokens: Vec<String>,
}

/// Everybody who can sign in.
pub struct Accounts {
    path: PathBuf,
    note: PathBuf,
    /// Those `notifications.yaml` names. Others in the file cannot sign in.
    names: BTreeSet<String>,
    kept: Mutex<Kept>,
    /// The passwords that were right, hashed with `key`.
    right: Mutex<HashMap<String, [u8; 32]>>,
    key: [u8; 32],
    /// How often the sign-in of a name was made anew.
    changes: Mutex<HashMap<String, u64>>,
    turns: Semaphore,
}

impl Accounts {
    /// The sign-ins of `names` in the folder at `folder`, with new ones for
    /// those that have none.
    pub fn open(folder: &Path, names: BTreeSet<String>) -> Result<Self, AccountsError> {
        let path = folder.join(FILE_NAME);
        let accounts = Self {
            note: folder.join(NOTE_NAME),
            kept: Mutex::new(read(&path)?),
            path,
            names,
            right: Mutex::default(),
            key: secrets::bytes().map_err(no_secret)?,
            changes: Mutex::default(),
            turns: Semaphore::new(AT_ONCE),
        };
        let kept = accounts.kept.lock().accounts.clone();
        let new: Vec<&String> = accounts
            .names
            .iter()
            .filter(|name| !kept.contains_key(*name))
            .collect();
        if !new.is_empty() {
            accounts.make(&new)?;
            tracing::warn!(
                target: "cave_home_notify",
                "there are new sign-ins for the messages of your home, and `{}` says which — type \
                 them into the phones, and delete the file then",
                accounts.note.display()
            );
        }
        Ok(accounts)
    }

    /// Give `name` a new password and a new token. The ones before are worth
    /// nothing from now on, also for a phone that is connected.
    ///
    /// It takes a moment, on purpose, and keeps its thread for it.
    ///
    /// # Errors
    /// There is nobody with this name, or the file cannot be written. Nothing
    /// has changed then.
    pub fn renew(&self, name: &str) -> Result<SignIn, AccountsError> {
        let Some(name) = self.names.get(name) else {
            return Err(AccountsError::Nobody(name.to_owned()));
        };
        let mut new = self.make(&[name])?;
        new.pop().ok_or_else(|| AccountsError::Nobody(name.clone()))
    }

    /// Make new sign-ins for `names`, tell them in the note, and keep them.
    fn make(&self, names: &[&String]) -> Result<Vec<SignIn>, AccountsError> {
        let mut new = Vec::new();
        let mut made = Vec::new();
        for name in names {
            let sign_in = SignIn {
                name: (*name).clone(),
                password: secrets::password().map_err(no_secret)?,
                token: secrets::token().map_err(no_secret)?,
            };
            let account = Account {
                password: hash(&sign_in.password)?,
                tokens: vec![sha256(sign_in.token.as_bytes())],
            };
            made.push((sign_in.name.clone(), account));
            new.push(sign_in);
        }
        let mut place = self.kept.lock();
        let mut kept = place.clone();
        kept.accounts.extend(made);
        // The note first: a password that is kept and told nowhere is lost.
        self.tell(&new).map_err(|reason| AccountsError::NotSaved {
            path: self.note.clone(),
            reason,
        })?;
        let text = serde_json::to_string_pretty(&kept).map_err(io::Error::other);
        text.and_then(|text| journal::replace(&self.path, &text))
            .map_err(|reason| AccountsError::NotSaved {
                path: self.path.clone(),
                reason,
            })?;
        *place = kept;
        for name in names {
            self.right.lock().remove(*name);
            *self.changes.lock().entry((*name).clone()).or_default() += 1;
        }
        drop(place);
        Ok(new)
    }

    /// Add `new` to the note.
    fn tell(&self, new: &[SignIn]) -> io::Result<()> {
        let mut note = match std::fs::read_to_string(&self.note) {
            Ok(note) => note,
            Err(error) if error.kind() == ErrorKind::NotFound => {
                "# The sign-ins for the messages of your home.\n\
                 #\n\
                 # In the ntfy app on a phone, open the settings, add a user with the address\n\
                 # of your hub, and type the name and the password, dashes included. Then add\n\
                 # a subscription to the topic that has the same name. A program can send the\n\
                 # token instead.\n\
                 #\n\
                 # Nobody can look these up later. Delete this file when the phones are set\n\
                 # up. If a name is here twice, the last one counts.\n"
                    .to_owned()
            }
            Err(error) => return Err(error),
        };
        for SignIn {
            name,
            password,
            token,
        } in new
        {
            let _ = write!(
                note,
                "\nname: {name}\npassword: {password}\ntoken: {token}\n"
            );
        }
        journal::replace(&self.note, &note)
    }

    /// Whether `password` is that of `name`. A name that does not exist takes
    /// as long as a password that is wrong.
    pub async fn is_password(&self, name: &str, password: &str) -> bool {
        if password.len() > LONGEST {
            return false;
        }
        let known = self.keyed(name, password);
        if self.right.lock().get(name) == Some(&known) {
            return true;
        }
        let Ok(_turn) = self.turns.acquire().await else {
            return false;
        };
        let hash_of = |name| {
            self.kept
                .lock()
                .accounts
                .get(name)
                .map(|it| it.password.clone())
        };
        let expected = self.names.get(name).and_then(hash_of);
        let given = password.to_owned();
        let compared = expected.clone();
        let is_right = spawn_blocking(move || {
            let Some(expected) = compared else {
                let _ = hash(&given);
                return false;
            };
            Argon2::default()
                .verify_password(given.as_bytes(), expected.as_str())
                .is_ok()
        });
        let is_right = is_right.await.unwrap_or(false);
        // The password may have been made anew meanwhile.
        let kept = self.kept.lock();
        let is_right =
            is_right && kept.accounts.get(name).map(|it| &it.password) == expected.as_ref();
        if is_right {
            self.right.lock().insert(name.to_owned(), known);
        }
        drop(kept);
        is_right
    }

    /// Whose `token` this is.
    pub fn of_token(&self, token: &str) -> Option<String> {
        let hash = sha256(token.as_bytes());
        let kept = self.kept.lock();
        let has_it = |account: &&String| {
            let account = kept.accounts.get(*account);
            account.is_some_and(|account| account.tokens.contains(&hash))
        };
        self.names.iter().find(has_it).cloned()
    }

    /// How often the sign-in of `name` was made anew: who has signed in before
    /// the last time is out.
    pub fn changes(&self, name: &str) -> u64 {
        self.changes.lock().get(name).copied().unwrap_or(0)
    }

    fn keyed(&self, name: &str, password: &str) -> [u8; 32] {
        let mut hash = Sha256::new();
        hash.update(self.key);
        hash.update(name.len().to_le_bytes());
        hash.update(name);
        hash.update(password);
        hash.finalize().into()
    }
}

fn no_secret(error: impl std::fmt::Display) -> AccountsError {
    AccountsError::NoSecret(error.to_string())
}

fn hash(password: &str) -> Result<String, AccountsError> {
    let salt = secrets::bytes::<16>().map_err(no_secret)?;
    let hash = Argon2::default().hash_password_with_salt(password.as_bytes(), &salt);
    hash.map(|hash| hash.to_string()).map_err(no_secret)
}

/// The SHA-256 of `bytes`, in hexadecimal digits.
pub fn sha256(bytes: &[u8]) -> String {
    let mut text = String::with_capacity(64);
    for byte in Sha256::digest(bytes) {
        let _ = write!(text, "{byte:02x}");
    }
    text
}

fn read(path: &Path) -> Result<Kept, AccountsError> {
    let unreadable = |reason| AccountsError::Unreadable {
        path: path.to_owned(),
        reason,
    };
    match journal::is_open_to_others(path) {
        Ok(false) => {}
        Ok(true) => {
            return Err(AccountsError::OpenToOthers {
                path: path.to_owned(),
            });
        }
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(Kept::default()),
        Err(error) => return Err(unreadable(error)),
    }
    let text = std::fs::read(path).map_err(unreadable)?;
    serde_json::from_slice(&text).map_err(|_| AccountsError::Damaged {
        path: path.to_owned(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    struct Scratch(PathBuf);

    impl Scratch {
        fn new(name: &str) -> io::Result<Self> {
            let folder = std::env::temp_dir().join(format!(
                "cave-home-notify-accounts-{}-{name}",
                std::process::id()
            ));
            let _ = std::fs::remove_dir_all(&folder);
            std::fs::create_dir_all(&folder)?;
            Ok(Self(folder))
        }

        fn open(&self, names: &[&str]) -> Result<Accounts, AccountsError> {
            let names = names.iter().map(|&name| name.to_owned()).collect();
            Accounts::open(&self.0, names)
        }

        /// The last value of `field` in the note.
        fn noted(&self, field: &str) -> Result<String, Box<dyn std::error::Error>> {
            let note = std::fs::read_to_string(self.0.join(NOTE_NAME))?;
            let start = format!("{field}: ");
            let found = note
                .lines()
                .rev()
                .find_map(|line| line.strip_prefix(&start));
            Ok(found.ok_or("not in the note")?.to_owned())
        }
    }

    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[tokio::test]
    async fn the_note_says_what_signs_in_also_after_a_restart() -> TestResult {
        let scratch = Scratch::new("restart")?;
        drop(scratch.open(&["anna"])?);
        let (password, token) = (scratch.noted("password")?, scratch.noted("token")?);
        std::fs::remove_file(scratch.0.join(NOTE_NAME))?;
        let accounts = scratch.open(&["anna"])?;
        assert!(accounts.is_password("anna", &password).await);
        // The second time without Argon2.
        assert!(accounts.is_password("anna", &password).await);
        assert!(!accounts.is_password("anna", "wrong").await);
        assert!(!accounts.is_password("ben", &password).await);
        assert_eq!(accounts.of_token(&token).as_deref(), Some("anna"));
        assert_eq!(accounts.of_token("tk_wrong"), None);
        // Nobody is new, so there is nothing to tell.
        assert!(!scratch.0.join(NOTE_NAME).exists());
        Ok(())
    }

    #[test]
    fn the_file_says_no_secret_and_is_private() -> TestResult {
        let scratch = Scratch::new("private")?;
        drop(scratch.open(&["anna"])?);
        let path = scratch.0.join(FILE_NAME);
        let kept = std::fs::read_to_string(&path)?;
        assert!(!kept.contains(&scratch.noted("password")?));
        assert!(!kept.contains(&scratch.noted("token")?));
        assert!(kept.contains("$argon2id$"));
        for name in [FILE_NAME, NOTE_NAME] {
            assert!(!journal::is_open_to_others(&scratch.0.join(name))?);
        }
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o640))?;
        let refused = scratch.open(&["anna"]);
        assert!(matches!(refused, Err(AccountsError::OpenToOthers { .. })));
        Ok(())
    }

    #[test]
    fn a_damaged_file_is_left_as_it_is() -> TestResult {
        let scratch = Scratch::new("damaged")?;
        let path = scratch.0.join(FILE_NAME);
        journal::replace(&path, "{\"accounts\":")?;
        let refused = scratch.open(&["anna"]);
        assert!(matches!(refused, Err(AccountsError::Damaged { .. })));
        assert_eq!(std::fs::read_to_string(&path)?, "{\"accounts\":");
        Ok(())
    }

    #[tokio::test]
    async fn a_new_sign_in_ends_the_one_before() -> TestResult {
        let scratch = Scratch::new("renew")?;
        let accounts = scratch.open(&["anna", "ben"])?;
        let before = accounts.renew("anna")?;
        assert!(accounts.is_password("anna", &before.password).await);
        let changes = (accounts.changes("anna"), accounts.changes("ben"));
        let now = accounts.renew("anna")?;
        assert!(!accounts.is_password("anna", &before.password).await);
        assert_eq!(accounts.of_token(&before.token), None);
        assert!(accounts.is_password("anna", &now.password).await);
        assert_eq!(scratch.noted("password")?, now.password);
        assert_eq!(accounts.changes("anna"), changes.0 + 1);
        assert_eq!(accounts.changes("ben"), changes.1);
        assert!(matches!(
            accounts.renew("eve"),
            Err(AccountsError::Nobody(_))
        ));
        assert!(!format!("{now:?}").contains(&now.password));
        Ok(())
    }

    #[tokio::test]
    async fn who_is_not_named_any_more_cannot_sign_in() -> TestResult {
        let scratch = Scratch::new("named")?;
        drop(scratch.open(&["anna"])?);
        let (password, token) = (scratch.noted("password")?, scratch.noted("token")?);
        let accounts = scratch.open(&["ben"])?;
        assert!(!accounts.is_password("anna", &password).await);
        assert_eq!(accounts.of_token(&token), None);
        // And back again, the sign-in is the old one.
        drop(accounts);
        let accounts = scratch.open(&["anna", "ben"])?;
        assert!(accounts.is_password("anna", &password).await);
        Ok(())
    }
}
