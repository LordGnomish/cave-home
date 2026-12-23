// SPDX-License-Identifier: Apache-2.0
//! The services with which something is set.

use cave_home_energy::testing::{TestError, TestHome, TestResult};
use cave_home_energy::{Allowed, NotDone, Settable, Settings, Wish};
use cave_home_hub::BoxFuture;
use parking_lot::Mutex;
use serde_json::json;
use std::sync::Arc;
use time::macros::datetime;

/// Notes what it is asked for, and takes no 13.
#[derive(Default)]
struct Notes(Mutex<Vec<Wish>>);

impl Settable for Notes {
    fn set(&self, wish: Wish) -> BoxFuture<'_, Result<(), NotDone>> {
        self.0.lock().push(wish.clone());
        Box::pin(async move {
            if wish == Wish::Number(13.0) {
                Err(NotDone::NotTaken)
            } else {
                Ok(())
            }
        })
    }
}

fn house() -> Result<(TestHome, Settings, Arc<Notes>), TestError> {
    let home = TestHome::at(datetime!(2021-06-01 12:00 UTC), "UTC")?;
    let settings = Settings::register(home.home.services().clone(), "test");
    let notes = Arc::new(Notes::default());
    let places = settings.places();
    let options = vec!["sun".to_owned(), "fast".to_owned()];
    places.put("number.limit", Allowed::Between(0.0, 100.0), notes.clone());
    let percent = Allowed::Whole(0.0, 100.0);
    places.put("number.percent", percent, notes.clone());
    places.put("select.mode", Allowed::OneOf(options), notes.clone());
    Ok((home, settings, notes))
}

#[tokio::test]
async fn a_number_and_a_word_are_set() -> TestResult {
    let (home, settings, notes) = house()?;
    let limit = json!({ "entity_id": "number.limit", "value": 80 });
    home.call("test.set_value", limit).await?;
    // As it can stand in a file, together with one that is not there.
    let limit = json!({ "entity_id": "Number.Limit, number.gone", "value": "62.5" });
    home.call("test.set_value", limit).await?;
    let mode = json!({ "entity_id": ["select.mode"], "option": "sun" });
    home.call("test.select_option", mode).await?;
    let sun = Wish::Option("sun".to_owned());
    assert_eq!(
        *notes.0.lock(),
        [Wish::Number(80.0), Wish::Number(62.5), sun]
    );
    settings.places().remove("number.limit");
    let limit = json!({ "entity_id": "number.limit", "value": 10 });
    home.call("test.set_value", limit).await?;
    assert_eq!(notes.0.lock().len(), 3);
    drop(settings);
    assert!(!home.home.services().has_service("test", "set_value"));
    assert!(!home.home.services().has_service("test", "select_option"));
    home.stop().await
}

#[tokio::test]
async fn what_cannot_be_is_told_before_anybody_is_asked() -> TestResult {
    let (home, _settings, notes) = house()?;
    for (service, data, why) in [
        (
            "test.set_value",
            json!({ "entity_id": "number.limit", "value": 101 }),
            "number.limit takes 0 to 100, and not 101",
        ),
        (
            "test.set_value",
            json!({ "entity_id": "number.percent", "value": 62.5 }),
            "number.percent takes a number without a fraction, and not 62.5",
        ),
        (
            "test.set_value",
            json!({ "entity_id": "number.limit", "value": "much" }),
            "takes a number for `value`",
        ),
        (
            "test.set_value",
            json!({ "entity_id": "number.limit", "value": "NaN" }),
            "takes a number for `value`",
        ),
        (
            "test.set_value",
            json!({ "entity_id": "select.mode", "value": 1 }),
            "select.mode cannot be set this way",
        ),
        (
            "test.set_value",
            json!({ "entity_id": "number.limit" }),
            "needs `value`",
        ),
        (
            "test.set_value",
            json!({ "value": 1 }),
            "needs an `entity_id`",
        ),
        (
            "test.set_value",
            json!({ "entity_id": 5, "value": 1 }),
            "cannot be for 5, which is no entity id",
        ),
        (
            "test.set_value",
            json!({ "entity_id": "number.limit", "value": 1, "unit": "%" }),
            "does not take `unit`",
        ),
        (
            "test.select_option",
            json!({ "entity_id": "select.mode", "option": "slow" }),
            "select.mode has no `slow`; there is `sun`, `fast`",
        ),
        (
            "test.select_option",
            json!({ "entity_id": "select.mode", "option": false }),
            "takes a word for `option`",
        ),
    ] {
        let told = home.refused(service, data).await?;
        assert!(told.contains(why), "{told}");
    }
    assert_eq!(*notes.0.lock(), []);
    let unlucky = json!({ "entity_id": "number.limit", "value": 13 });
    let told = home.refused("test.set_value", unlucky).await?;
    assert!(
        told.contains("number.limit: it did not take this value"),
        "{told}"
    );
    home.stop().await
}
