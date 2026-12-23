// SPDX-License-Identifier: Apache-2.0
//! A file that grows by one line for everything that happens, and is written
//! anew when most of it is history.
//!
//! One thread writes, in the order in which it is told to, and several lines
//! together when they come faster than the disk takes them. The lines are on
//! the disk when [`Written::wait`] returns. When the disk takes none, a full
//! one say, the log says so once, and the file is written whole as soon as it
//! can be: nothing that is still known is missing from it then.
//!
//! The files belong to the user the hub runs as, and nobody else can read
//! them.

#[cfg(test)]
mod tests {
    use super::*;
    use parking_lot::Mutex;

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    /// A folder for one test, with a journal in it and what it is to hold.
    struct Scratch {
        folder: PathBuf,
        known: Arc<Mutex<Vec<String>>>,
    }

    impl Scratch {
        fn new(name: &str) -> io::Result<Self> {
            let folder = std::env::temp_dir().join(format!(
                "cave-home-notify-journal-{}-{name}",
                std::process::id()
            ));
            let _ = fs::remove_dir_all(&folder);
            fs::create_dir_all(&folder)?;
            Ok(Self {
                folder,
                known: Arc::default(),
            })
        }

        fn path(&self) -> PathBuf {
            self.folder.join("lines")
        }

        fn begin(&self) -> io::Result<Journal> {
            let known = self.known.clone();
            Journal::begin(
                self.path(),
                "the lines",
                Arc::new(move || known.lock().clone()),
            )
        }

        fn add(&self, journal: &Journal, line: &str) {
            self.known.lock().push(line.to_owned());
            journal.add(line.to_owned());
        }
    }

    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.folder);
        }
    }

    #[test]
    fn the_lines_are_there_in_their_order() -> TestResult {
        let scratch = Scratch::new("order")?;
        let journal = scratch.begin()?;
        for line in ["a", "b", "c"] {
            scratch.add(&journal, line);
        }
        drop(journal);
        assert_eq!(read(&scratch.path())?, ["a", "b", "c"]);
        assert!(!is_open_to_others(&scratch.path())?);
        assert!(read(&scratch.folder.join("none"))?.is_empty());
        Ok(())
    }

    #[test]
    fn the_history_is_left_out_when_there_is_much_of_it() -> TestResult {
        let scratch = Scratch::new("history")?;
        let journal = scratch.begin()?;
        let line = "x".repeat(1000);
        for _ in 0..1000 {
            journal.add(line.clone());
            // One after the other, as they come in a home.
            journal.written().0.blocking_recv()?;
        }
        *scratch.known.lock() = vec!["all there is".to_owned()];
        for _ in 0..300 {
            journal.add(line.clone());
            journal.written().0.blocking_recv()?;
        }
        drop(journal);
        let lines = read(&scratch.path())?;
        assert_eq!(lines[0], "all there is");
        assert!(lines.len() < 270, "{}", lines.len());
        Ok(())
    }

    /// The disk comes back, a stick that was pulled out say.
    #[test]
    fn what_could_not_be_written_is_written_later() -> TestResult {
        let scratch = Scratch::new("later")?;
        let journal = scratch.begin()?;
        let away = scratch.folder.with_extension("away");
        let _ = fs::remove_dir_all(&away);
        let known = &scratch.known;
        scratch.add(&journal, "a");
        journal.written().0.blocking_recv()?;
        // The next line makes the file so long that it is written anew, which
        // needs the folder.
        fs::rename(&scratch.folder, &away)?;
        known.lock().push("b".to_owned());
        journal.add("x".repeat(300 * 1024));
        journal.written().0.blocking_recv()?;
        fs::rename(&away, &scratch.folder)?;
        scratch.add(&journal, "c");
        journal.written().0.blocking_recv()?;
        assert_eq!(read(&scratch.path())?, ["a", "b", "c"]);
        Ok(())
    }
}
