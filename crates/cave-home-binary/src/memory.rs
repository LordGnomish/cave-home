// SPDX-License-Identifier: Apache-2.0
//! What a page can ask the history of the home, and what a person at the hub can
//! have done with it.

#[cfg(test)]
mod tests {
    use super::*;
    use cave_home_history::store::{Change, Settings, Value};
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicU32, Ordering};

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
}
