// SPDX-License-Identifier: Apache-2.0
//! `configuration.yaml`: what a household writes there is what its home is, and
//! a mistake takes nothing away that worked before.

use crate::address::own_address;
use crate::browser::Phone;
use crate::program::{Program, says};
use crate::scratch::Scratch;
use crate::support::{TestError, TestResult};
use cave_home_history::store::{self, History};
use std::fs;
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::process::Command;

const FILE: &str = "configuration.yaml";
const COPY: &str = "configuration.last-good.yaml";

/// What a home says at every start and stop, whatever is in its files.
const ALWAYS: [&str; 11] = [
    // Only on a Linux that is older than what a home is made for.
    "cave-home: this computer has Linux ",
    "Starting your home",
    "cave-home: a new sign-in for",
    "cave-home: the sign-in for",
    "cave-home: your devices can connect to",
    "cave-home: what your home knows about",
    "cave-home: the page of your home",
    "cave-home: your home stops",
    "cave-home: your devices are disconnected",
    "cave-home: home stopped cleanly",
    "cave-home: stopping",
];

/// Words of this program that no household has to know (Charter §6.3).
const TECHNICAL: [&str; 7] = [
    "adapter", "node", "schema", "parse", "yaml:", "mapping", "null",
];

/// A data folder with these files in it.
fn home_with(files: &[(&str, &str)]) -> Result<Scratch, TestError> {
    let folder = Scratch::new()?;
    fs::set_permissions(folder.path(), fs::Permissions::from_mode(0o700))?;
    for (name, text) in files {
        write(&folder, name, text)?;
    }
    Ok(folder)
}

fn write(folder: &Scratch, name: &str, text: &str) -> TestResult {
    let path = folder.path().join(name);
    fs::create_dir_all(path.parent().ok_or("no folder")?)?;
    fs::write(path, text)?;
    Ok(())
}

/// What a home with its data in `folder` says about its files, from its start
/// to its stop, without what it always says.
async fn said(folder: &Path) -> Result<Vec<String>, TestError> {
    let home = Program::run(folder, &[]).await?;
    let printed = home.stop().await?;
    let is_ours = |line: &String| !ALWAYS.iter().any(|always| line.starts_with(always));
    let lines = printed.into_iter().filter(is_ours);
    let lines = lines.map(|line| line.replacen("cave-home: ", "", 1));
    let lines: Vec<String> = lines.collect();
    for word in TECHNICAL {
        let found = lines.iter().find(|line| line.contains(word));
        assert_eq!(found, None, "{word}");
    }
    Ok(lines)
}

/// What `cave-home check-config` says about the home in `folder`, and its exit
/// code. It changes nothing.
fn check(folder: &Path) -> Result<(Vec<String>, i32), TestError> {
    let everything = || -> std::io::Result<Vec<(std::path::PathBuf, Option<String>)>> {
        let mut files = Vec::new();
        for entry in fs::read_dir(folder)? {
            let path = entry?.path();
            let text = fs::read_to_string(&path).ok();
            files.push((path, text));
        }
        files.sort();
        Ok(files)
    };
    let before = everything()?;
    let output = Command::new(env!("CARGO_BIN_EXE_cave-home"))
        .args(["check-config", "--data-dir"])
        .arg(folder)
        .output()?;
    assert_eq!(everything()?, before);
    let code = output.status.code().ok_or("it was ended by a signal")?;
    let (said, nothing) = if code == 0 {
        (output.stdout, output.stderr)
    } else {
        (output.stderr, output.stdout)
    };
    assert_eq!(String::from_utf8(nothing)?, "");
    let said = String::from_utf8(said)?;
    Ok((said.lines().map(str::to_owned).collect(), code))
}

/// The lines, with the folder in the place of `{}`.
fn lines(folder: &Path, expected: &[&str]) -> Vec<String> {
    let folder = folder.display().to_string();
    let lines = expected.iter().map(|line| line.replace("{}", &folder));
    lines.collect()
}

/// A home as a family would write it: its place, two sets of rules, a zone, two
/// people and a KNX installation, in several files, with a secret.
const OURS: [(&str, &str); 6] = [
    (
        FILE,
        "\
homeassistant:
  name: Our home
  latitude: 48.21
  longitude: !secret longitude
  elevation: 171
  time_zone: Europe/Vienna
  unit_system: metric
  currency: EUR

default_config:

automation: !include rules/sun.yaml
automation morning:
  - alias: Kitchen in the morning
    triggers:
      - trigger: time
        at: \"06:50\"
    actions:
      - action: cover.open_cover
        target:
          entity_id: cover.kitchen

zone: !include_dir_list places
person:
  - name: Ay\u{15f}e
    id: 1f
    followed: true
  - name: Deniz
    id: 2f

knx:
  tunneling:
    host: !secret interface
  cover:
    - name: Kitchen
      move_long_address: 2/0/1
",
    ),
    (
        "rules/sun.yaml",
        "\
- alias: Kitchen in the evening
  triggers:
    - trigger: sun
      event: sunset
      offset: \"-00:20\"
  actions:
    - action: cover.close_cover
      target:
        entity_id: cover.kitchen
",
    ),
    (
        "places/school.yaml",
        "name: School\nlatitude: 48.2203\nlongitude: 16.3561\nradius: 120\n",
    ),
    ("places/notes.txt", "The gate is on the other side.\n"),
    (
        "secrets.yaml",
        "interface: 127.13.0.9\nlongitude: 16.3702\n",
    ),
    (
        "automations.yaml",
        "- alias: An older one\n  triggers: []\n  actions: []\n",
    ),
];

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_home_is_what_its_files_say() -> TestResult {
    let folder = home_with(&OURS)?;
    let folder = folder.path();
    for name in ["secrets.yaml", FILE] {
        fs::set_permissions(folder.join(name), fs::Permissions::from_mode(0o600))?;
    }
    let about = [
        "configuration.yaml, line 8: `currency` of your home is not used yet",
        "configuration.yaml, line 25: there are no `device_trackers` that say where Ay\u{15f}e is, \
         so your home never knows that nobody is there",
        "configuration.yaml, line 28: your home does not follow Deniz: whoever agrees to that has \
         `followed: true` here",
        "{}/automations.yaml is not read, because `automation` in configuration.yaml says which \
         rules your home follows",
    ];
    let mut expected = lines(folder, &about);
    expected.push(format!(
        "{0}/{FILE} is all right, with 2 rules. Your home reads it when it starts.",
        folder.display()
    ));
    assert_eq!(check(folder)?, (expected, 0));

    let mut expected = lines(
        folder,
        &["your home has the settings in {}/configuration.yaml"],
    );
    expected.extend(lines(folder, &about));
    expected.extend(lines(
        folder,
        &[
            "your home connects to the KNX interface at the secret interface",
            "your home follows 2 rules from {}/configuration.yaml",
        ],
    ));
    // And once more with everything it has kept.
    for _ in 0..2 {
        let said = said(folder).await?;
        // What the interface has to say comes when it comes.
        let mut said = said.into_iter();
        let ours: Vec<String> = said.by_ref().take(expected.len()).collect();
        assert_eq!(ours, expected);
        for line in said {
            assert!(line.contains("KNX"), "{line}");
            assert!(!line.contains("127.13.0.9"), "{line}");
        }
    }
    let known = says(&["devices", "--data-dir", &folder.to_string_lossy()])?;
    for id in [
        "cover.kitchen",
        "sun.sun",
        "zone.home",
        "zone.school",
        "person.ayse",
        "person.deniz",
    ] {
        assert!(known.contains(id), "{id}: {known}");
    }
    let copy = folder.join(COPY);
    assert_eq!(fs::metadata(&copy)?.permissions().mode() & 0o777, 0o600);
    let copy = fs::read_to_string(copy)?;
    for secret in ["127.13.0.9", "16.3702"] {
        assert!(!copy.contains(secret), "{copy}");
    }
    Ok(())
}

/// What is about one thing stands in one file: the kitchen and the garden have their
/// own, and the rules of the others stay in `automations.yaml`.
const IN_PACKAGES: [(&str, &str); 4] = [
    (
        FILE,
        "\
homeassistant:
  name: Our home
  latitude: 48.21
  longitude: 16.3702
  time_zone: Europe/Vienna
  packages: !include_dir_named packages

input_boolean:
  guests:
    name: Guests
",
    ),
    (
        "automations.yaml",
        "\
- alias: Good night
  triggers:
    - trigger: time
      at: \"23:00\"
  actions:
    - action: input_boolean.turn_off
      target:
        entity_id: input_boolean.guests
",
    ),
    (
        "packages/kitchen.yaml",
        "\
timer:
  tea:
    duration: \"00:04:00\"

input_boolean:
  tea_is_ready:
    name: The tea is ready

automation:
  - alias: Tea
    triggers:
      - trigger: event
        event_type: timer.finished
        event_data:
          entity_id: timer.tea
    actions:
      - action: input_boolean.turn_on
        target:
          entity_id: input_boolean.tea_is_ready
",
    ),
    (
        "packages/garden/field.yaml",
        "zone:\n  name: Field\n  latitude: 48.3\n  longitude: 16.4\n  radius: 50\n",
    ),
];

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_home_in_packages() -> TestResult {
    let folder = home_with(&IN_PACKAGES)?;
    let path = folder.path();
    let all_right = "{}/configuration.yaml is all right, with 2 rules. Your home reads it when it \
                     starts.";
    assert_eq!(check(path)?, (lines(path, &[all_right]), 0));
    let started = [
        "your home has the settings in {}/configuration.yaml",
        "your home follows 2 rules from {}/configuration.yaml",
    ];
    assert_eq!(said(path).await?, lines(path, &started));
    let known = || says(&["devices", "--data-dir", &path.to_string_lossy()]);
    let ids = [
        "input_boolean.guests",
        "input_boolean.tea_is_ready",
        "timer.tea",
        "zone.field",
    ];
    for id in ids {
        assert!(known()?.contains(id), "{id}: {}", known()?);
    }

    // A slip in a package is one of its section, and the message names the file.
    let (name, kitchen) = IN_PACKAGES[2];
    write(&folder, name, &kitchen.replace("duration", "durration"))?;
    let slip = "packages/kitchen.yaml, line 3: timer \"tea\": `durration` is not a setting of a \
                timer; did you mean `duration`?";
    let expected = [slip, "your home would go on with `timer` as it was before"];
    assert_eq!(check(path)?, (lines(path, &expected), 1));

    // Nobody can tell what is in a home with a package that cannot be read.
    write(&folder, name, &kitchen.replace("name: The", "name: \"The"))?;
    let expected = [
        "packages/kitchen.yaml, line 7: a quotation mark opens here and does not close",
        "your home would go on with the settings it had before, kept in \
         {}/configuration.last-good.yaml",
    ];
    assert_eq!(check(path)?, (lines(path, &expected), 1));
    let said = said(path).await?;
    assert!(
        said.iter().any(|line| line.contains("follows 2 rules")),
        "{said:#?}"
    );
    for id in ids {
        assert!(known()?.contains(id), "{id}: {}", known()?);
    }
    Ok(())
}

/// A package cannot say what the home is called, and that is told.
#[test]
fn a_package_does_not_speak_for_the_home() -> TestResult {
    let folder = home_with(&[
        (
            FILE,
            "homeassistant: {name: Our home, packages: {hall: !include hall.yaml}}\n",
        ),
        (
            "hall.yaml",
            "homeassistant: {name: Hall}\ncounter: {visits: {}}\n",
        ),
    ])?;
    let expected = [
        "hall.yaml, line 1: `homeassistant` does nothing in a package; what your home is called \
         and where it is stands in configuration.yaml",
        "{}/configuration.yaml is all right, with no rules. Your home reads it when it starts.",
    ];
    assert_eq!(check(folder.path())?, (lines(folder.path(), &expected), 0));
    Ok(())
}

/// A calendar in the folder, and one on a server that does not answer, whose
/// address nobody says.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_home_with_calendars() -> TestResult {
    // Nobody listens there any more.
    let port = TcpListener::bind(("127.0.0.1", 0))?.local_addr()?.port();
    let secret = format!("bins: \"http://127.0.0.1:{port}/private-12345.ics\"\n");
    let folder = home_with(&[
        (
            FILE,
            "\
calendar:
  - name: Family
    file: family.ics
  - name: Bins
    url: !secret bins
automation:
  - alias: Bins
    triggers:
      - trigger: calendar
        entity_id: calendar.bins
        offset: \"-05:00:00\"
    actions:
      - event: evening
",
        ),
        ("secrets.yaml", &secret),
        (
            "family.ics",
            "BEGIN:VCALENDAR\nBEGIN:VEVENT\nSUMMARY:Birthday\nDTSTART:20270105\n\
             RRULE:FREQ=YEARLY\nEND:VEVENT\nEND:VCALENDAR\n",
        ),
    ])?;
    let folder = folder.path();
    let (told, code) = check(folder)?;
    assert_eq!(code, 0, "{told:?}");
    let first = said(folder).await?.join("\n");
    let expected = "the calendar `Bins` cannot be read at the moment: it cannot be reached";
    assert!(first.contains(expected), "{first}");
    let known = says(&["devices", "--data-dir", &folder.to_string_lossy()])?;
    for id in ["calendar.family", "calendar.bins"] {
        assert!(known.contains(id), "{id}: {known}");
    }
    let copy = fs::read_to_string(folder.join(COPY))?;
    for text in [first, known, copy, told.concat()] {
        assert!(!text.contains("private-12345"), "{text}");
    }
    // With a mistake in the section nobody knows whether they are to go.
    let kept = folder.join("calendars-kept/bins.ics");
    fs::create_dir_all(folder.join("calendars-kept"))?;
    fs::write(&kept, "BEGIN:VCALENDAR\nEND:VCALENDAR\n")?;
    fs::write(folder.join(FILE), "calendar: 5\n")?;
    fs::remove_file(folder.join(COPY))?;
    let _ = said(folder).await?;
    assert!(kept.exists());
    // Without the section nothing of them stays in the home.
    fs::write(folder.join(FILE), "{}\n")?;
    let _ = said(folder).await?;
    let known = says(&["devices", "--data-dir", &folder.to_string_lossy()])?;
    assert!(!known.contains("calendar."), "{known}");
    assert!(!kept.exists());
    Ok(())
}

/// It is above every page, and the one for signing in is a page as well.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_page_has_the_name_that_the_household_has_given_its_home() -> TestResult {
    let settings = "homeassistant: {name: Haus am See & Co}\n";
    let folder = home_with(&[(FILE, settings)])?;
    let home = Program::run(folder.path(), &[]).await?;
    let mut phone = Phone::new(home.page()?);
    let entrance = phone.open("/sign-in").await?.body;
    phone.sign_in(&home.for_people()?).await?;
    for page in [entrance, phone.home().await?] {
        assert!(page.contains("Haus am See &amp; Co"), "{page}");
        assert!(!page.contains("Our home"), "{page}");
    }
    home.stop().await?;
    Ok(())
}

/// Nothing is there that was not there before this file existed.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_home_without_the_file_is_as_it_was() -> TestResult {
    let folder = home_with(&[])?;
    let expected = lines(
        folder.path(),
        &["your home follows no rules yet: it looks for them in {}/automations.yaml"],
    );
    assert_eq!(said(folder.path()).await?, expected);
    assert!(!folder.path().join(COPY).exists());
    let without = "there is no file {}/configuration.yaml: your home starts without one";
    let expected = lines(folder.path(), &[&format!("{without}, with no rules.")]);
    assert_eq!(check(folder.path())?, (expected, 0));
    // One command is enough for everything that a start reads.
    let rule =
        "- {alias: Tea, triggers: [{trigger: time, at: \"16:00\"}], actions: [{delay: 1}]}\n";
    write(&folder, "automations.yaml", rule)?;
    let expected = lines(folder.path(), &[&format!("{without}, with 1 rule.")]);
    assert_eq!(check(folder.path())?, (expected, 0));
    write(&folder, "automations.yaml", &rule.replace("alias", "alais"))?;
    let (said, code) = check(folder.path())?;
    let expected = [
        "automations.yaml, line 1, rule 1: `alais` is not a field of a rule; did you mean \
         `alias`?",
        "your home would follow none of these rules",
    ];
    assert_eq!((said, code), (expected.map(str::to_owned).to_vec(), 1));

    let nowhere = folder.path().join("nowhere");
    assert_eq!(
        refused(&["check-config", "--data-dir", &nowhere.to_string_lossy()])?,
        format!(
            "There is no home in `{}` yet. Start it once, or say where it is with `--data-dir`.\n",
            nowhere.display()
        )
    );
    Ok(())
}

/// Everything that is wrong is a line with its place, and everything else is as
/// it would be without that. Whoever has moved from Home Assistant finds out
/// what is still to come.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_mistake_is_one_of_its_section_and_what_is_not_there_yet_is_said() -> TestResult {
    let text = "\
homeassistant:
  latitude: 48,21
  longitude: 16.37
  time_zone: Europe/Wien
  country: AT
  colour: blue
zones:
  - name: School
person: !include people.yaml
frontend:
  themes: !include_dir_merge_named themes
automaton: []
default_config:
script: []
scene:
notify: []
hue:
sun:
";
    let folder = home_with(&[(FILE, text), ("themes/dark.yaml", "dark: {}\n")])?;
    let mistakes = [
        "configuration.yaml, line 2: `latitude` needs a number from -90 to 90, with a point and \
         not with a comma",
        "configuration.yaml, line 4: `time_zone` needs the name of a time zone, such as \
         `Europe/Istanbul`, not `Europe/Wien`",
        "configuration.yaml, line 5: `country` of your home is not used yet",
        "configuration.yaml, line 6: `colour` is not a field of your home",
        "configuration.yaml, line 7: there is no section `zones`; did you mean `zone`?",
        "configuration.yaml, line 9: there is no file `people.yaml`",
        "configuration.yaml, line 10: your home does nothing with `frontend` yet",
        "configuration.yaml, line 12: there is no section `automaton`; did you mean `automation`?",
        "configuration.yaml, line 16: what your home writes to the phones stands in a file of its \
         own, `notifications.yaml`, and not in `notify`",
        "configuration.yaml, line 17: a Hue bridge needs nothing here: `cave-home hue pair` \
         makes it a part of your home",
    ];
    let mut expected = lines(folder.path(), &mistakes);
    expected.extend(lines(
        folder.path(),
        &[
            "your home would start without `zones`, `person` and `automaton`, and without what is \
             wrong in `homeassistant`",
        ],
    ));
    assert_eq!(check(folder.path())?, (expected, 1));

    let mut expected = lines(
        folder.path(),
        &["your home has the settings in {}/configuration.yaml"],
    );
    expected.extend(lines(folder.path(), &mistakes));
    expected.extend(lines(
        folder.path(),
        &[
            "your home starts without `zones`, `person` and `automaton`, and without what is wrong \
             in `homeassistant` — correct it, check it with `sudo cave-home check-config --data-dir {}`, and start \
             your home again",
            // The one who looks after the sun says that.
            "your home does not know where it is — give it its latitude and longitude, or it \
             cannot tell when the sun sets, and not by a position who is at home",
            "your home follows no rules yet: it looks for them in {}/automations.yaml",
        ],
    ));
    assert_eq!(said(folder.path()).await?, expected);
    Ok(())
}

/// As with the rules: whoever makes a slip does not sit in the dark. The home
/// goes on with what it had, until the slip is corrected.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_section_with_a_mistake_is_as_it_was_before() -> TestResult {
    let good = "\
homeassistant: {latitude: 48.21, longitude: 16.37}
zone: [{name: School, latitude: 48.22, longitude: 16.36}]
automation: [{alias: Tea, triggers: [{trigger: sun, event: sunrise}], actions: [{delay: 1}]}]
";
    let folder = home_with(&[(FILE, good)])?;
    let path = folder.path();
    let first = said(path).await?;
    assert_eq!(
        first.last().map(String::as_str),
        Some(&*format!(
            "your home follows 1 rule from {}/configuration.yaml",
            path.display()
        ))
    );
    let knows_the_school = || -> Result<bool, TestError> {
        let known = says(&["devices", "--data-dir", &path.to_string_lossy()])?;
        Ok(known.contains("zone.school"))
    };
    assert!(knows_the_school()?);

    // A slip in each of them, and later one that hides where they begin.
    let slips = good
        .replace("latitude: 48.21", "latitude: north")
        .replace("name: School", "nmae: School")
        .replace("sunrise", "sunrize");
    let and_what_to_do = "correct it, check it with `sudo cave-home check-config --data-dir {}`, \
                          and start your home again";
    fs::write(path.join(FILE), slips)?;
    let told = said(path).await?;
    let expected = lines(
        path,
        &[
            "your home has the settings in {}/configuration.yaml",
            "configuration.yaml, line 1: `latitude` needs a number from -90 to 90, with a point \
             and not with a comma",
            "configuration.yaml, line 2: `nmae` is not a field of a zone; did you mean `name`?",
            &format!(
                "your home goes on with `homeassistant` and `zone` as they were before — \
                 {and_what_to_do}"
            ),
            "configuration.yaml, line 3, rule \"Tea\": `event` cannot be `sunrize`; did you mean \
             `sunrise`?",
            &format!(
                "your home follows the 1 rule it had before, kept in \
                 {{}}/configuration.last-good.yaml, until {{}}/configuration.yaml is all right — \
                 {and_what_to_do}"
            ),
        ],
    );
    assert_eq!(told, expected);
    assert!(knows_the_school()?);

    fs::write(path.join(FILE), format!("{good}wled: \"\n"))?;
    let told = said(path).await?;
    let expected = lines(
        path,
        &[
            "configuration.yaml, line 4: a quotation mark opens here and does not close",
            &format!(
                "your home goes on with the settings it had before, kept in \
                 {{}}/configuration.last-good.yaml — {and_what_to_do}"
            ),
            "your home follows 1 rule from {}/configuration.last-good.yaml",
        ],
    );
    assert_eq!(told, expected);
    assert!(knows_the_school()?);

    // Corrected, and a section is gone because somebody has taken it out.
    fs::write(path.join(FILE), good.replace("zone:", "#"))?;
    said(path).await?;
    assert!(!knows_the_school()?);
    let copy = fs::read_to_string(path.join(COPY))?;
    assert!(copy.contains("Tea") && !copy.contains("School"), "{copy}");
    // Without the file it stays as it is: somebody may bring that back.
    fs::remove_file(path.join(FILE))?;
    said(path).await?;
    assert_eq!(fs::read_to_string(path.join(COPY))?, copy);
    Ok(())
}

/// An older home has taken something that this one does not. There is one line
/// about it, and the file to correct is that of the household.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_copy_that_cannot_be_used_is_told_in_one_line() -> TestResult {
    let rules = |mood: &str| {
        format!(
            "automation: [{{alias: Tea, triggers: [{{trigger: time, at: \"16:00\"}}], actions: \
             [{{delay: 1}}], mood: {mood}}}]\n"
        )
    };
    let folder = home_with(&[(FILE, &rules("dark")), (COPY, &rules("bright"))])?;
    let path = folder.path();
    let and_what_to_do = "correct it, check it with `sudo cave-home check-config --data-dir {}`, \
                          and start your home again";
    let until = format!(
        "your home follows no rules until {{}}/configuration.yaml is all right — {and_what_to_do}"
    );
    let wrong = "line 1, rule \"Tea\": `mood` is not a field of a rule";
    let expected = lines(
        path,
        &[
            "your home has the settings in {}/configuration.yaml",
            &format!("configuration.yaml, {wrong}"),
            &format!(
                "your home cannot go back to the rules it had before: \
                 configuration.last-good.yaml, {wrong}"
            ),
            &until,
        ],
    );
    assert_eq!(said(path).await?, expected);

    // What is of no use is not kept.
    assert!(!fs::read_to_string(path.join(COPY))?.contains("Tea"));

    write(&folder, COPY, &rules("bright"))?;
    write(&folder, FILE, "wled: \"\n")?;
    let expected = lines(
        path,
        &[
            "configuration.yaml, line 1: a quotation mark opens here and does not close",
            &format!(
                "your home goes on with the settings it had before, kept in \
                 {{}}/configuration.last-good.yaml — {and_what_to_do}"
            ),
            &format!("configuration.last-good.yaml, {wrong}"),
            &until,
        ],
    );
    assert_eq!(said(path).await?, expected);
    Ok(())
}

/// Without anything from before, a file that nobody can read is like none.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_file_that_cannot_be_read_stops_no_home() -> TestResult {
    let folder = home_with(&[
        (FILE, "homeassistant:\n\tname: x\n"),
        ("automations.yaml", "[]\n"),
    ])?;
    let expected = lines(
        folder.path(),
        &[
            "configuration.yaml, line 2: a tab stands at the beginning of the line; indent with \
             spaces",
            "your home starts without {}/configuration.yaml — correct it, check it with `sudo \
             cave-home check-config --data-dir {}`, and start your home again",
            "your home follows no rules: there are none in {}/automations.yaml",
        ],
    );
    assert_eq!(said(folder.path()).await?, expected);
    let expected = lines(
        folder.path(),
        &[
            "configuration.yaml, line 2: a tab stands at the beginning of the line; indent with \
             spaces",
            "your home would start without {}/configuration.yaml",
        ],
    );
    assert_eq!(check(folder.path())?, (expected, 1));
    Ok(())
}

/// Another reader has the secret in its text, and shows what it does not
/// understand.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_secret_is_in_no_line_and_in_no_copy() -> TestResult {
    let folder = home_with(&[
        (
            FILE,
            "\
knx:
  tunneling: {host: !secret interface, port: !secret interface}
automation:
  - alias: !secret alias
    triggers: [{trigger: state, entity_id: !secret alias}]
    actions: [{action: !secret alias}]
zone: [{name: A, latitude: !secret alias, longitude: 1}]
",
        ),
        (
            "secrets.yaml",
            "interface: snow-3-kettle\nalias: \"rain 8 teapot\"\n",
        ),
    ])?;
    let (checked, code) = check(folder.path())?;
    let mut everything = checked.join("\n");
    assert_eq!(code, 1, "{everything}");
    assert!(everything.contains("line 2: `port` needs"), "{everything}");
    assert!(everything.contains("the secret alias"), "{everything}");
    everything += &said(folder.path()).await?.join("\n");
    for file in fs::read_dir(folder.path())? {
        let path = file?.path();
        if path.file_name() != Some("secrets.yaml".as_ref()) {
            everything += &fs::read_to_string(path).unwrap_or_default();
        }
    }
    for secret in ["kettle", "teapot"] {
        assert!(!everything.contains(secret), "{everything}");
    }
    Ok(())
}

/// The section with the slip does not name the secret any more, and what counts is
/// the one from before.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_secret_from_before_is_in_no_line_either() -> TestResult {
    let good = "knx: {tunneling: {host: !secret interface}, light: []}\n";
    let secrets = ("secrets.yaml", "interface: 127.13.0.77\n");
    let folder = home_with(&[(FILE, good), secrets])?;
    let line = "your home connects to the KNX interface at the secret interface".to_owned();
    assert!(said(folder.path()).await?.contains(&line));
    write(&folder, FILE, "knx: {tunneling: {hots: a}, light: []}\n")?;
    let told = said(folder.path()).await?;
    assert!(told.contains(&line), "{told:#?}");
    assert!(!told.join("\n").contains("127.13.0.77"), "{told:#?}");
    Ok(())
}

/// A device that does not answer is told with its address by whoever has tried to
/// reach it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_secret_is_in_no_line_of_a_part_of_the_home() -> TestResult {
    let nobody = TcpListener::bind((own_address(), 0))?.local_addr()?;
    let folder = home_with(&[
        (
            FILE,
            &format!(
                "knx: {{tunneling_tcp: {{host: !secret interface, port: {}}}, light: []}}\n",
                nobody.port()
            ),
        ),
        ("secrets.yaml", &format!("interface: {}\n", nobody.ip())),
    ])?;
    let mut home = Program::run(folder.path(), &[]).await?;
    let line = home.wait_for("there is no connection to").await?;
    let expected =
        "cave-home: there is no connection to the KNX interface at the secret interface: ";
    assert!(line.starts_with(expected), "{line}");
    assert!(!line.contains(&nobody.ip().to_string()), "{line}");
    home.stop().await?;
    Ok(())
}

/// The reader of rules knows no other file, and gets one text. What it finds has
/// its place in the file where it stands.
#[test]
fn rules_can_come_from_many_files() -> TestResult {
    let tea =
        "alias: Tea\ntriggers:\n  - trigger: time\n    at: \"16:00\"\nactions: [{delay: 1}]\n";
    let folder = home_with(&[
        (FILE, "automation: !include rules.yaml\n"),
        (
            "rules.yaml",
            "- !include rules/tea.yaml\n- !include rules/bath.yaml\n",
        ),
        ("rules/tea.yaml", tea),
        ("rules/bath.yaml", &tea.replace("Tea", "Bath")),
    ])?;
    let path = folder.path();
    let right = "{}/configuration.yaml is all right, with 2 rules. Your home reads it when it \
                 starts.";
    assert_eq!(check(path)?, (lines(path, &[right]), 0));
    let none = "your home would follow none of these rules";
    // Also when each of the two could count.
    write(&folder, "none.yaml", "[]\n")?;
    let both = "automation: !include none.yaml\nautomation: []\n";
    write(&folder, FILE, both)?;
    let twice = "configuration.yaml, line 2: `automation` stands here a second time; the first one \
                 is in line 1";
    assert_eq!(check(path)?, (lines(path, &[twice, none]), 1));
    write(&folder, FILE, "automation: !include rules.yaml\n")?;
    for (change, expected) in [
        (("16:00", "26:00"), "rules/tea.yaml, line 4, rule \"Tea\": "),
        // The home that is asked knows no place.
        (
            ("time\n    at: \"16:00\"", "sun\n    event: sunset"),
            "rules/tea.yaml, line 1: ",
        ),
    ] {
        write(&folder, "rules/tea.yaml", &tea.replace(change.0, change.1))?;
        let (said, code) = check(path)?;
        assert_eq!((said.len(), code), (2, 1), "{said:#?}");
        assert!(said[0].starts_with(expected), "{said:#?}");
        assert!(said[1].starts_with(none), "{said:#?}");
    }
    Ok(())
}

/// The check of the rules does not say that the home reads a file which it does
/// not.
#[test]
fn a_file_with_rules_that_nobody_reads_is_told_by_its_check() -> TestResult {
    let rules = "- alias: Tea\n  triggers: [{trigger: time, at: \"16:00\"}]\n  actions: [{delay: \
                 1}]\n";
    let folder = home_with(&[
        (FILE, "automation: !include others.yaml\n"),
        ("others.yaml", rules),
        ("automations.yaml", rules),
    ])?;
    let path = folder.path().display();
    let place = folder.path().to_string_lossy();
    let is_read = "Your home reads the file when it starts.";
    let own = says(&["check-automations", "--data-dir", &place])?;
    assert_eq!(
        own,
        format!(
            "{path}/automations.yaml is all right: 1 rule. Your home does not read the file: \
             `automation` in configuration.yaml says which rules it follows.\n"
        )
    );
    let others = folder.path().join("others.yaml");
    let others = says(&[
        "check-automations",
        "--data-dir",
        &place,
        &others.to_string_lossy(),
    ])?;
    assert_eq!(
        others,
        format!("{path}/others.yaml is all right: 1 rule. {is_read}\n")
    );
    write(&folder, FILE, "automation: !include automations.yaml\n")?;
    let own = says(&["check-automations", "--data-dir", &place])?;
    assert_eq!(
        own,
        format!("{path}/automations.yaml is all right: 1 rule. {is_read}\n")
    );
    Ok(())
}

/// Whoever can change a file has the home do something, and whoever can read
/// the secrets knows them.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_file_that_is_open_to_others_is_a_line() -> TestResult {
    let folder = home_with(&[
        (
            FILE,
            "automation: !include rules.yaml\nzone: !secret zones\n",
        ),
        ("rules.yaml", "[]\n"),
        ("secrets.yaml", "zones: []\n"),
    ])?;
    let path = folder.path();
    let set =
        |name: &str, mode| fs::set_permissions(path.join(name), fs::Permissions::from_mode(mode));
    fs::set_permissions(path, fs::Permissions::from_mode(0o755))?;
    set(FILE, 0o644)?;
    set("rules.yaml", 0o666)?;
    set("secrets.yaml", 0o644)?;
    let expected = lines(
        path,
        &[
            "your home has the settings in {}/configuration.yaml",
            "rules.yaml can be changed by other users of this computer, and your home does what \
             stands in it — `sudo chmod go-w {} {}/rules.yaml` ends that",
            "secrets.yaml can be read by other users of this computer — `sudo chmod go-rwx \
             {}/secrets.yaml` ends that; somebody may know what is in it",
            "your home follows no rules: there are none in {}/rules.yaml",
        ],
    );
    assert_eq!(said(path).await?, expected);

    // The rules without the other file as well.
    let folder = home_with(&[("automations.yaml", "[]\n")])?;
    let path = folder.path();
    fs::set_permissions(path, fs::Permissions::from_mode(0o775))?;
    let expected = lines(
        path,
        &[
            "automations.yaml can be changed by other users of this computer, and your home does \
             what stands in it — `sudo chmod go-w {} {}/automations.yaml` ends that",
            "your home follows no rules: there are none in {}/automations.yaml",
        ],
    );
    assert_eq!(said(path).await?, expected);
    Ok(())
}

/// What `cave-home <arguments>` prints on its error output when it fails.
fn refused(arguments: &[&str]) -> Result<String, TestError> {
    let output = Command::new(env!("CARGO_BIN_EXE_cave-home"))
        .args(arguments)
        .output()?;
    assert!(!output.status.success(), "{arguments:?}");
    assert_eq!(String::from_utf8(output.stdout)?, "");
    Ok(String::from_utf8(output.stderr)?)
}

/// Another program has the port when the home starts. The home goes on without
/// the messages, and has them as soon as the port is free.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn messages_begin_when_their_port_is_free() -> TestResult {
    let taken = TcpListener::bind((own_address(), 0))?;
    let address = taken.local_addr()?;
    let folder = home_with(&[(
        "notifications.yaml",
        &format!(
            "address: http://192.0.2.7:{}\npeople: [{{name: Ada}}]\n",
            address.port()
        ),
    )])?;
    // The page of the home and the messages are on one address.
    let on = address.ip().to_string();
    let mut home = Program::run(folder.path(), &["--portal-bind", &on]).await?;
    let port = address.port();
    let line = home.said("the messages to your phones")?;
    assert!(
        line.contains(&format!(
            "your home starts without the messages to your phones, and tries it again: network \
             port {port} cannot be used"
        )),
        "{line}"
    );
    drop(taken);
    let line = home.wait_for("your home writes to the phones").await?;
    let sign_in = folder.path().join("notifications-sign-in.txt");
    let expected = format!(
        "cave-home: your home writes to the phones of your family: the app finds it at port \
         {port}, and what to enter there is in {}",
        sign_in.display()
    );
    assert_eq!(line, expected);
    let mut app = TcpStream::connect(address)?;
    app.write_all(b"GET /v1/health HTTP/1.1\r\nHost: hub\r\nConnection: close\r\n\r\n")?;
    let mut answer = String::new();
    app.read_to_string(&mut answer)?;
    assert!(answer.starts_with("HTTP/1.1 200"), "{answer}");
    home.stop().await?;
    assert!(TcpStream::connect(address).is_err());

    // A mistake in that file is told like one in the other.
    write(&folder, "notifications.yaml", "people: [{nmae: Ada}]\n")?;
    let (said, code) = check(folder.path())?;
    let said = said.join("\n");
    assert_eq!(code, 1);
    assert!(said.contains("notifications.yaml, line 1: "), "{said}");
    Ok(())
}

/// Whoever reads the history of a home does not find out where somebody was.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_home_remembers_what_happens_and_not_where_people_are() -> TestResult {
    let place = "homeassistant: {latitude: 48.21, longitude: 16.37}\n\
                 person: [{name: Ada, followed: true}]\n";
    let folder = home_with(&[(FILE, place)])?;
    said(folder.path()).await?;
    // Not without somebody who wants it.
    assert!(!folder.path().join("history").exists());
    let recorder = "recorder: {purge_keep_days: 3, exclude: {entities: [zone.home]}, db_url: x}\n";
    write(&folder, FILE, &format!("{place}{recorder}"))?;
    let expected = [
        "your home has the settings in {}/configuration.yaml",
        "configuration.yaml, line 2: there are no `device_trackers` that say where Ada is, so your \
         home never knows that nobody is there",
        "configuration.yaml, line 3: `db_url` of what your home remembers is not used yet",
        "your home remembers what happens, in {}/history",
        "your home follows no rules yet: it looks for them in {}/automations.yaml",
    ];
    assert_eq!(said(folder.path()).await?, lines(folder.path(), &expected));
    let history = History::open(folder.path(), &store::Settings::default())?;
    let known = history.entities().into_iter();
    let known: Vec<String> = known.map(|one| one.entity_id.to_string()).collect();
    assert_eq!(known, ["sun.sun"]);
    Ok(())
}

/// The KNX section is read by somebody else, who knows only a text. Its lines
/// lead back to the files.
#[test]
fn a_mistake_in_a_knx_installation_has_its_place() -> TestResult {
    let folder = home_with(&[
        (
            FILE,
            "knx:\n  tunneling: {host: 192.0.2.20, prot: 1}\n  light: !include knx/lights.yaml\n  \
             fan: []\n",
        ),
        (
            "knx/lights.yaml",
            "\n- name: Stairs\n  address: 1/0/9\n\n- name: Attic\n  adress: 1/0/10\n",
        ),
    ])?;
    let expected = [
        "configuration.yaml, line 2: `prot` is not a field of the way to your KNX interface; did \
         you mean `port`?",
        "knx/lights.yaml, line 5: light \"Attic\": a light needs `address`",
        "knx/lights.yaml, line 6: light \"Attic\": `adress` is not a field of a light; did you \
         mean `address`?",
        "your home would start without `knx`",
    ];
    let (said, code) = check(folder.path())?;
    assert_eq!((said, code), (expected.map(str::to_owned).to_vec(), 1));

    for (way, expected) in [
        (
            "",
            "configuration.yaml, line 2: your KNX installation needs the address of your KNX \
             interface, as in `tunneling: {host: 192.0.2.20}`",
        ),
        (
            "tunneling: {host: a}, routing: {}, ",
            "configuration.yaml, line 2: there is one way to your KNX installation: `tunneling`, \
             `tunneling_tcp` or `routing`",
        ),
        (
            "tunneling_tcp: {port: 1}, ",
            "configuration.yaml, line 2: the way to your KNX interface needs `host`",
        ),
        (
            "routing: {local_ip: hub}, ",
            "configuration.yaml, line 2: `local_ip` needs an address such as `192.0.2.7`, not \
             `hub`",
        ),
    ] {
        write(&folder, FILE, &format!("knx:\n  {{{way}switch: []}}\n"))?;
        let (said, _) = check(folder.path())?;
        assert_eq!(said[0], expected);
    }
    write(
        &folder,
        FILE,
        "knx:\n  {routing: , individual_address: 1.1.250}\n",
    )?;
    assert_eq!(check(folder.path())?.1, 0);
    Ok(())
}

/// The rules are gone because the file has another name now, and the home still
/// has them.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn rules_in_a_file_of_their_own_keep_their_own_copy() -> TestResult {
    let rules = "- alias: Tea\n  triggers: [{trigger: sun, event: sunrise}]\n  actions: [{delay: \
                 1}]\n";
    let folder = home_with(&[
        (
            FILE,
            "homeassistant: {latitude: 48.21, longitude: 16.37}\nautomation: !include rules.yaml\n",
        ),
        ("rules.yaml", rules),
    ])?;
    let path = folder.path();
    let follows = |lines: &[String]| lines.last().cloned().ok_or("it said nothing");
    let first = said(path).await?;
    assert!(
        follows(&first)?.ends_with(
            "follows 1 rule from {}/rules.yaml"
                .replace("{}", &path.display().to_string())
                .as_str()
        ),
        "{first:#?}"
    );
    // The place comes from the settings.
    let rules_file = path.join("rules.yaml").display().to_string();
    let folder_name = path.to_string_lossy();
    let said_of_them = says(&["check-automations", "--data-dir", &folder_name, &rules_file])?;
    assert!(
        said_of_them.contains("is all right: 1 rule"),
        "{said_of_them}"
    );
    let told = refused(&["check-automations", "--data-dir", "/nowhere", &rules_file])?;
    assert!(told.contains("where your home is"), "{told}");

    fs::rename(path.join("rules.yaml"), path.join("tea.yaml"))?;
    let after = said(path).await?;
    let expected = format!(
        "your home follows the 1 rule it had before, kept in {0}/automations.last-good.yaml, until \
         {0}/configuration.yaml is all right — correct it, check it with `sudo cave-home \
         check-config --data-dir {0}`, and start your home again",
        path.display()
    );
    assert_eq!(follows(&after)?, expected);
    assert!(
        after.contains(&"configuration.yaml, line 2: there is no file `rules.yaml`".to_owned()),
        "{after:#?}"
    );
    Ok(())
}

/// The copy of the sections says in which file the rules are, wherever the next
/// slip is, and the rules have a copy of their own.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_slip_does_not_hide_where_the_rules_are() -> TestResult {
    let rules = "- alias: Tea\n  triggers: [{trigger: time, at: \"16:00\"}]\n  actions: [{delay: \
                 1}]\n";
    let settings = "sun:\nautomation: !include rules.yaml\n";
    let folder = home_with(&[(FILE, settings), ("rules.yaml", rules)])?;
    let path = folder.path();
    let place = path.display();
    said(path).await?;
    let before = format!(
        "your home follows the 1 rule it had before, kept in {place}/automations.last-good.yaml, \
         until"
    );
    for (file, text, expected) in [
        (
            "rules.yaml",
            rules.replace("alias", "alais"),
            format!("{before} {place}/rules.yaml is all right"),
        ),
        // They stand in the other file now.
        (
            FILE,
            settings.replace("!include rules.yaml", "[{alais: Tea}]"),
            format!("{before} {place}/{FILE} is all right"),
        ),
        // Nobody can tell where a section begins.
        (
            FILE,
            format!("{settings}wled: \"\n"),
            format!("your home follows 1 rule from {place}/rules.yaml"),
        ),
    ] {
        let right = fs::read_to_string(path.join(file))?;
        write(&folder, file, &text)?;
        let said = said(path).await?;
        let last = said.last().ok_or("it said nothing")?;
        assert!(last.starts_with(&expected), "{said:#?}");
        // There is nothing to say about the rules from before.
        assert!(
            !said.iter().any(|line| line.contains("cannot go back")),
            "{said:#?}"
        );
        let copy = fs::read_to_string(path.join(COPY))?;
        assert!(
            copy.ends_with("\nsun:\nautomation: !include rules.yaml\n"),
            "{copy}"
        );
        write(&folder, file, &right)?;
    }
    Ok(())
}

/// The rules move from the sections into a file, and there is a slip in it. Those
/// from before stay until it is corrected, however often the home starts.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn rules_that_move_into_a_file_with_a_slip_stay_as_they_were() -> TestResult {
    let tea = "{alias: Tea, triggers: [{trigger: time, at: \"16:00\"}], actions: [{delay: 1}]}";
    let folder = home_with(&[(FILE, &format!("automation: [{tea}]\n"))])?;
    let path = folder.path();
    said(path).await?;
    write(&folder, FILE, "automation: !include rules.yaml\n")?;
    write(
        &folder,
        "rules.yaml",
        &format!("- {}\n", tea.replace("alias", "alais")),
    )?;
    let expected = format!(
        "your home follows the 1 rule it had before, kept in {0}/{COPY}, until {0}/rules.yaml is \
         all right",
        path.display()
    );
    for _ in 0..3 {
        let said = said(path).await?;
        let last = said.last().ok_or("it said nothing")?;
        assert!(last.starts_with(&expected), "{said:#?}");
    }
    Ok(())
}

/// Somebody has taken all rules out, and later they write one with a slip. Those
/// from long ago do not come back.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn rules_that_were_taken_out_stay_out() -> TestResult {
    let tea = "[{alias: Tea, triggers: [{trigger: time, at: \"16:00\"}], actions: [{delay: 1}]}]\n";
    let folder = home_with(&[("automations.yaml", tea)])?;
    let path = folder.path();
    let last = |lines: Vec<String>| lines.last().cloned().ok_or("it said nothing");
    let first = last(said(path).await?)?;
    assert!(
        first.starts_with("your home follows 1 rule from"),
        "{first}"
    );
    write(&folder, FILE, "automation: []\n")?;
    let without = last(said(path).await?)?;
    assert!(
        without.starts_with("your home follows no rules: "),
        "{without}"
    );
    write(
        &folder,
        FILE,
        &format!("automation: {}", tea.replace("alias", "alais")),
    )?;
    let with_a_slip = last(said(path).await?)?;
    assert!(
        with_a_slip.starts_with("your home follows no rules until"),
        "{with_a_slip}"
    );
    Ok(())
}

/// With somebody at the bridge this is tested in cave-home-hue. Here it is about
/// what they read when it does not work.
#[test]
fn a_hue_bridge_that_is_not_there_is_told_with_what_to_do() -> TestResult {
    let folder = home_with(&[])?;
    let place = folder.path().to_string_lossy();
    let nobody = own_address().to_string();
    let told = refused(&["hue", "pair", &nobody, "--data-dir", &place])?;
    assert_eq!(
        told,
        "Your Hue bridge does not answer. Check that it has power and is connected to your home \
         network, and that the address is right.\n"
    );
    assert_eq!(fs::read_dir(folder.path())?.count(), 0);
    Ok(())
}
