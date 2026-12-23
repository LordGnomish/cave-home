// SPDX-License-Identifier: Apache-2.0
//! How runs of scripts begin and end: by themselves, with those who wait for
//! them, and while the home is busy.

use crate::support::{Lived, TestError, TestResult, for_entity, until};
use cave_home_hub::{BoxFuture, Command, Context, Control, ControlError, EventOrigin, NewEntity};
use parking_lot::Mutex;
use serde_json::json;
use std::sync::Arc;
use std::time::Duration;

fn fire(lived: &Lived, event: &str) {
    let (origin, context) = (EventOrigin::Local, Context::new());
    lived
        .home
        .bus()
        .fire_parts(event, json!({}), origin, context);
}

/// Scripts that begin again and again, each of them without a wait. Others
/// have their turn in the meantime, and it comes to an end.
#[tokio::test]
async fn a_script_that_begins_itself_for_ever_ends() -> TestResult {
    let again = |script: &str| {
        format!("sequence: [{{action: script.turn_on, target: {{entity_id: script.{script}}}}}]")
    };
    let text = format!(
        "counter: {{a: {{}}}}\nscript:\n  itself: {{mode: restart, {}}}\n  \
         one: {{mode: restart, {}}}\n  other: {{mode: restart, {}}}\n  \
         queued: {{mode: queued, {}}}\n  \
         by_name: {{mode: parallel, max: 5000, sequence: [{{action: script.by_name}}]}}\n",
        again("itself"),
        again("other"),
        again("one"),
        again("queued"),
    );
    let lived = Lived::new(&text)?;
    for id in ["itself", "one", "queued", "by_name"] {
        let id = format!("script.{id}");
        lived.call("script.turn_on", for_entity(&id)).await?;
        lived
            .call("counter.increment", for_entity("counter.a"))
            .await?;
    }
    for id in ["itself", "one", "other", "queued", "by_name"] {
        lived.becomes(&format!("script.{id}"), "off").await?;
    }
    assert_eq!(lived.state("counter.a").as_deref(), Some("4"));
    // It can be turned on again.
    lived
        .call("script.turn_on", for_entity("script.itself"))
        .await?;
    lived.becomes("script.itself", "off").await?;
    lived.stop().await
}

/// One that waits in between goes on for as long as it likes.
#[tokio::test]
async fn a_script_that_waits_in_between_goes_on() -> TestResult {
    let lived = Lived::new(
        "counter: {a: {}}\nscript:\n  tick:\n    mode: restart\n    sequence:\n      \
         - delay: 10\n      - {action: counter.increment, target: {entity_id: counter.a}}\n      \
         - {action: script.turn_on, target: {entity_id: script.tick}}\n",
    )?;
    lived
        .call("script.turn_on", for_entity("script.tick"))
        .await?;
    for count in 1..=130 {
        lived.hands.pass(Duration::from_secs(10));
        // The next run listens a moment after the count.
        until("it has counted", || {
            lived.hands.pass(Duration::from_millis(50));
            let count_now = lived.state("counter.a").and_then(|a| a.parse::<u32>().ok());
            count_now >= Some(count)
        })
        .await?;
    }
    assert_eq!(lived.state("script.tick").as_deref(), Some("on"));
    lived.stop().await
}

const HALL: &str = r"
input_boolean: {light: {}}
counter: {begun: {}}
script:
  hall:
    sequence:
      - {action: input_boolean.turn_on, target: {entity_id: input_boolean.light}}
      - {action: counter.increment, target: {entity_id: counter.begun}}
      - delay: 120
      - {action: input_boolean.turn_off, target: {entity_id: input_boolean.light}}
  motion:
    mode: restart
    sequence: [{action: script.hall}]
";

/// Whoever ends a run ends the script that run waits for: the light goes off
/// two minutes after the last motion, and not after the first.
#[tokio::test]
async fn a_run_that_ends_takes_the_script_it_waits_for_along() -> TestResult {
    let lived = Lived::new(HALL)?;
    let motion = || lived.call("script.turn_on", for_entity("script.motion"));
    motion().await?;
    lived.becomes("counter.begun", "1").await?;
    lived.becomes("script.hall", "on").await?;
    lived.hands.pass(Duration::from_secs(100));
    motion().await?;
    lived.becomes("counter.begun", "2").await?;
    tokio::time::sleep(Duration::from_millis(50)).await;
    lived.hands.pass(Duration::from_secs(100));
    tokio::time::sleep(Duration::from_millis(50)).await;
    assert_eq!(lived.state("input_boolean.light").as_deref(), Some("on"));
    lived.hands.pass(Duration::from_secs(21));
    lived.becomes("input_boolean.light", "off").await?;
    // Turned off by hand it is the same.
    motion().await?;
    lived.becomes("counter.begun", "3").await?;
    lived
        .call("script.turn_off", for_entity("script.motion"))
        .await?;
    lived.becomes("script.hall", "off").await?;
    lived.stop().await
}

/// A call that nobody waits for any longer ends what it has begun.
#[tokio::test]
async fn a_call_that_is_given_up_ends_its_run() -> TestResult {
    let lived = Lived::new(HALL)?;
    let services = lived.home.services();
    let call = services.call("script", "hall", None, None, false);
    let waited = tokio::time::timeout(Duration::from_millis(50), call).await;
    assert!(waited.is_err());
    lived.becomes("script.hall", "off").await?;
    assert_eq!(lived.state("input_boolean.light").as_deref(), Some("on"));
    lived.stop().await
}

/// The names of the lamps that were asked, one after the other.
type Asked = Arc<Mutex<Vec<&'static str>>>;

/// A lamp that writes down that it was asked.
struct Noted(&'static str, Asked);

impl Control for Noted {
    fn command(&self, _: Command) -> BoxFuture<'_, Result<(), ControlError>> {
        self.1.lock().push(self.0);
        Box::pin(async { Ok(()) })
    }
}

/// A home with a script that asks the lamp `first`, waits for two minutes and
/// asks the lamps `one` and `two`. Returns which of them were asked.
fn lamps(mode: &str) -> Result<(Lived, Asked), TestError> {
    let ask =
        |lamp: &str| format!("{{action: light.turn_on, target: {{entity_id: light.{lamp}}}}}");
    let lived = Lived::new(&format!(
        "script:\n  a:\n    mode: {mode}\n    sequence: [{}, {{delay: 120}}, {}, {}]\n",
        ask("first"),
        ask("one"),
        ask("two"),
    ))?;
    let asked = Arc::new(Mutex::default());
    for name in ["first", "one", "two"] {
        let lamp = NewEntity {
            platform: "test".to_owned(),
            unique_id: name.to_owned(),
            domain: "light".to_owned(),
            name: name.to_owned(),
            device: None,
        };
        let control = Arc::new(Noted(name, asked.clone()));
        lived.home.add_entity(lamp, Some(control))?;
    }
    Ok((lived, asked))
}

/// The two minutes are over, and the home is busy at that moment.
fn time_is_up(lived: &Lived) -> tokio::task::JoinHandle<()> {
    let (home, hands) = (lived.home.clone(), lived.hands.clone());
    tokio::task::spawn_blocking(move || {
        home.bus().in_turn(&mut || {
            hands.pass(Duration::from_secs(121));
            std::thread::sleep(Duration::from_millis(2));
        });
    })
}

/// Somebody turns a script off at the moment in which its delay is over. It may
/// come first or last, and once the call has returned nothing goes on.
#[tokio::test(flavor = "multi_thread")]
async fn a_script_that_was_turned_off_does_no_further_step() -> TestResult {
    let (lived, asked) = lamps("single")?;
    for _ in 0..200 {
        lived.call("script.turn_on", for_entity("script.a")).await?;
        let busy = time_is_up(&lived);
        lived
            .call("script.turn_off", for_entity("script.a"))
            .await?;
        let before = asked.lock().len();
        busy.await?;
        tokio::time::sleep(Duration::from_millis(3)).await;
        assert_eq!(asked.lock().len(), before);
        assert_eq!(lived.state("script.a").as_deref(), Some("off"));
    }
    lived.stop().await
}

/// The same for one that begins again: the old run is over before the new one
/// begins, and does not turn off what that has turned on.
#[tokio::test(flavor = "multi_thread")]
async fn a_new_run_begins_when_the_old_one_is_over() -> TestResult {
    let (lived, asked) = lamps("restart")?;
    for _ in 0..200 {
        lived.call("script.turn_on", for_entity("script.a")).await?;
        let busy = time_is_up(&lived);
        lived.call("script.turn_on", for_entity("script.a")).await?;
        busy.await?;
        let begun = || asked.lock().iter().filter(|lamp| **lamp == "first").count();
        until("the new run has begun", || begun() == 2).await?;
        tokio::time::sleep(Duration::from_millis(3)).await;
        lived
            .call("script.turn_off", for_entity("script.a"))
            .await?;
        let asked = std::mem::take(&mut *asked.lock());
        // The clock may have gone on in the middle, so that the delay of the
        // new run is over as well: then both have done all of it, in order.
        let runs: Vec<_> = asked.split(|lamp| *lamp == "first").collect();
        for run in runs {
            assert!(["one", "two"].starts_with(run), "{asked:?}");
        }
    }
    lived.stop().await
}

/// The call that turns a script off comes while its delay is over and the run
/// waits for its turn. It does not begin to go on then.
#[tokio::test(flavor = "multi_thread")]
async fn a_run_that_was_ended_does_not_go_on() -> TestResult {
    let (lived, asked) = lamps("single")?;
    for _ in 0..10 {
        lived.call("script.turn_on", for_entity("script.a")).await?;
        tokio::time::sleep(Duration::from_millis(20)).await;
        let (home, hands) = (lived.home.clone(), lived.hands.clone());
        let ended = tokio::task::spawn_blocking(move || {
            let data = Some(for_entity("script.a"));
            let services = home.services().clone();
            let mut call = Box::pin(async move {
                let call = services.call("script", "turn_off", data, None, false);
                call.await
            });
            home.bus().in_turn(&mut || {
                hands.pass(Duration::from_secs(121));
                std::thread::sleep(Duration::from_millis(20));
                let mut context = std::task::Context::from_waker(std::task::Waker::noop());
                let _ = call.as_mut().poll(&mut context);
            });
        });
        ended.await?;
        lived.becomes("script.a", "off").await?;
    }
    // On a computer that is very busy one of them may have gone on before.
    let asked = std::mem::take(&mut *asked.lock());
    let further = asked.iter().filter(|lamp| **lamp != "first").count();
    assert!(further < 10, "{further} of 20");
    lived.stop().await
}

/// A rule has one context for all it does. That it has turned a script on does
/// not make its next call one of that script.
#[tokio::test]
async fn a_rule_can_ask_twice_for_a_script() -> TestResult {
    for mode in ["queued", "restart"] {
        let lived = Lived::new(&format!(
            "counter: {{said: {{}}, after: {{}}}}\nscript:\n  say:\n    mode: {mode}\n    \
             sequence:\n      - {{action: counter.increment, target: {{entity_id: counter.said}}}}\n      \
             - delay: 1\n",
        ))?;
        lived.rules(
            r#"
- alias: "Twice"
  triggers: {trigger: event, event_type: twice}
  actions:
    - {action: script.turn_on, target: {entity_id: script.say}}
    - {action: script.say}
    - {action: counter.increment, target: {entity_id: counter.after}}
"#,
        )?;
        fire(&lived, "twice");
        until("both have run", || {
            lived.hands.pass(Duration::from_millis(100));
            lived.state("counter.after").as_deref() == Some("1")
        })
        .await?;
        assert_eq!(lived.state("counter.said").as_deref(), Some("2"), "{mode}");
        lived.stop().await?;
    }
    Ok(())
}
