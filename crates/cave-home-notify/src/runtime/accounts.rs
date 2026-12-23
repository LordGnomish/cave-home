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
