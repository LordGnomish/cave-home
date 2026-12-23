// SPDX-License-Identifier: Apache-2.0
//! The criterion of the milestone, as it happens in a home of ours: a lamp and
//! a switch at the wall, a phone, and a rule somebody writes.

use crate::browser::{Phone, tiles};
use crate::program::{Program, says};
use crate::scratch::Scratch;
use crate::support::TestResult;
use crate::tasmota::{reading_lamp, wall_switch};
use std::fs;
use tokio::net::TcpListener;

const LAMP: &str = "light.reading_lamp";

/// The file with the rules, and what somebody writes in it.
const RULES: &str = "automations.yaml";
const RULE: &str = r#"
- alias: "The switch at the wall switches the reading lamp"
  triggers:
    - trigger: state
      entity_id: switch.wall_switch
      from: "off"
      to: "on"
  actions:
    - action: light.toggle
      target:
        entity_id: light.reading_lamp
"#;

/// A command for a lamp with one output.
fn power(value: &str) -> (String, String) {
    ("POWER1".to_owned(), value.to_owned())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_lamp_pairs_the_page_shows_it_and_a_rule_toggles_it() -> TestResult {
    // A fresh box: not even the folder for its data is there.
    let scratch = Scratch::new()?;
    let folder = scratch.path().join("home");
    let data_dir = folder.to_string_lossy();
    let home = Program::run(&folder, &[]).await?;

    // Somebody opens the page on a phone, and signs in with what is in the
    // file the program names.
    let people = home.for_people()?;
    let mut phone = Phone::new(home.page()?);
    phone.sign_in(&people).await?;
    // There is no device yet. The page says the same about the first one as
    // the program.
    let page = phone.home().await?;
    assert_eq!(tiles(&page), []);
    let access = home.for_devices()?;
    let place = access.broker.to_string();
    for fact in [&*place, &*access.sign_in.name, "device-sign-in.txt"] {
        assert!(page.contains(&format!(">{fact}<")), "{fact}: {page}");
    }

    // A lamp and a switch at the wall are plugged in, and appear on the page.
    let mut page = phone.leave_open().await?;
    let mut lamp = reading_lamp().plug_in(&access).await?;
    let wall = wall_switch().plug_in(&access).await?;
    phone.sees(&mut page, "Wall switch", "Off").await?;
    let tile = phone.sees(&mut page, "Reading lamp", "Off").await?;
    let turn_on = ["Turn on", LAMP, "turn_on"].map(str::to_owned);
    assert_eq!(tile.button, Some(turn_on.into()));
    // Nobody has asked the lamp for anything yet.
    assert_eq!(lamp.commands_so_far(), []);

    // A press on its button: the lamp is told, and says on every open page
    // what it has done.
    phone.press("Reading lamp").await?;
    assert_eq!(lamp.command().await?, power("1"));
    page.hears_that_it_is(LAMP, "On").await?;

    // Ctrl-C ends everything.
    let mut said = home.stop().await?;
    let start_and_stop = said.len();
    page.wait_for_the_end().await?;
    let lamp = lamp.wait_for_the_end().await?;
    let wall = wall.wait_for_the_end().await?;
    assert!(lamp.is_on);

    // The home says what its devices are called in a rule, and somebody
    // writes one.
    let names = says(&["devices", "--data-dir", &data_dir])?;
    for (id, name) in [
        (LAMP, "Reading lamp"),
        ("switch.wall_switch", "Wall switch"),
    ] {
        let line = names.lines().find(|line| line.contains(id));
        assert!(
            line.is_some_and(|line| line.contains(name)),
            "{id}: {names}"
        );
        assert!(RULE.contains(id), "{id}");
    }
    fs::write(folder.join(RULES), RULE)?;
    says(&["check-automations", "--data-dir", &data_dir])?;

    // The next start. Nobody signs in again, and everything has its name,
    // whether it is back or not.
    let home = Program::run(&folder, &[]).await?;
    let everything = &home.printed;
    assert!(
        everything
            .iter()
            .any(|line| line.contains("follows 1 rule from")),
        "{everything:#?}"
    );
    let access = home.for_devices()?;
    phone.address = home.page()?;
    let known = tiles(&phone.home().await?);
    let known: Vec<&str> = known.iter().map(|tile| &*tile.name).collect();
    assert_eq!(known, ["Reading lamp", "Wall switch"]);

    // The devices come back with what was entered in them before.
    let mut page = phone.leave_open().await?;
    let mut lamp = lamp.plug_in(&access).await?;
    let wall = wall.plug_in(&access).await?;
    phone.sees(&mut page, "Wall switch", "Off").await?;
    let tile = phone.sees(&mut page, "Reading lamp", "On").await?;
    let turn_off = ["Turn off", LAMP, "turn_off"].map(str::to_owned);
    assert_eq!(tile.button, Some(turn_off.into()));

    // Whenever the switch at the wall goes on, the rule toggles the lamp.
    for (told, status) in [("0", "Off"), ("1", "On"), ("0", "Off")] {
        wall.press()?;
        assert_eq!(lamp.command().await?, power(told));
        page.hears_that_it_is(LAMP, status).await?;
        // Off again is nothing the rule is about.
        wall.press()?;
        phone.sees(&mut page, "Wall switch", "Off").await?;
    }
    assert_eq!(lamp.commands_so_far(), []);

    let own = home.own;
    let said_later = home.stop().await?;
    // Nothing of all this is worth a line: there are as many as in the first
    // run, and those are the start and the stop.
    assert_eq!(said_later.len(), start_and_stop, "{said_later:#?}");
    said.extend(said_later);
    page.wait_for_the_end().await?;
    lamp.wait_for_the_end().await?;
    wall.wait_for_the_end().await?;
    // Its ports are free, and it has forgotten nothing.
    for address in [own, access.broker, phone.address] {
        TcpListener::bind(address).await?;
    }
    assert_eq!(says(&["devices", "--data-dir", &data_dir])?, names);
    // The passwords stand in their files and nowhere else.
    for secret in [&people.password, &access.sign_in.password] {
        assert!(!said.iter().any(|line| line.contains(secret)), "{said:#?}");
    }
    Ok(())
}

/// Somebody has written the rule before there is a home: then it works in the
/// first evening, without another start.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_rule_that_was_there_first_works_as_soon_as_its_devices_come() -> TestResult {
    let folder = Scratch::new()?;
    fs::write(folder.path().join(RULES), RULE)?;
    let home = Program::run(folder.path(), &[]).await?;
    // The home follows it, and says what is still to come.
    for id in ["switch.wall_switch", LAMP] {
        home.said(&format!("your home does not know `{id}` yet"))?;
    }
    home.said("your home follows 1 rule from")?;

    let access = home.for_devices()?;
    let mut lamp = reading_lamp().plug_in(&access).await?;
    let wall = wall_switch().plug_in(&access).await?;
    let mut phone = Phone::new(home.page()?);
    phone.sign_in(&home.for_people()?).await?;
    let mut page = phone.leave_open().await?;
    phone.sees(&mut page, "Reading lamp", "Off").await?;
    phone.sees(&mut page, "Wall switch", "Off").await?;
    wall.press()?;
    assert_eq!(lamp.command().await?, power("1"));
    page.hears_that_it_is(LAMP, "On").await?;
    home.stop().await?;
    Ok(())
}
