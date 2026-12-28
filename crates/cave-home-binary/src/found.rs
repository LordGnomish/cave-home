// SPDX-License-Identifier: Apache-2.0
//! `cave-home found`: which devices the home has found, and what to do with each.
//!
//! It reads the files that the finder keeps in the data folder
//! ([`cave_home_finder::saved`]). A home that runs brings them up to date within
//! seconds, and looks for itself whether somebody has ignored something.

use crate::adapters::where_it_is_off;
use crate::cli::Found as Wanted;
use crate::config::ConfigLayer;
use crate::log::one_line;
use cave_home_finder::{FinderError, Language, Notice, Standing, saved};
use std::fmt::Write as _;
use std::io::ErrorKind;
use std::path::Path;

/// The page about where the home looks.
const ABOUT: &str = "https://github.com/LordGnomish/cave-home/blob/main/docs/devices/finding.md";

/// What `cave-home found` says about the home with its data in `folder`, or does.
///
/// # Errors
/// What is the matter, as a sentence for the person at the hub.
pub fn answer(folder: &Path, wanted: &Wanted) -> Result<String, String> {
    let told = |error| told(&error, folder);
    match wanted {
        Wanted::List => list(folder).map_err(told),
        Wanted::Json => {
            let notices = notices(folder).map_err(told)?.unwrap_or_default();
            serde_json::to_string_pretty(&notices).map_err(|error| error.to_string())
        }
        Wanted::Ignore(id) => {
            saved::ignore(folder, id).map_err(told)?;
            Ok(format!(
                "Your home does not speak of it any more. `cave-home found --notice {}{}` takes \
                 that back.",
                typed(id),
                options_for(folder)
            ))
        }
        Wanted::Notice(id) => {
            saved::notice_again(folder, id).map_err(told)?;
            Ok("It is in the list of new devices again.".to_owned())
        }
    }
}

/// What the commands for the home in `folder` need behind them.
#[must_use]
pub fn options_for(folder: &Path) -> String {
    let usual = ConfigLayer::defaults().data_dir;
    if usual.is_some_and(|usual| Path::new(&usual) == folder) {
        String::new()
    } else {
        format!(" --data-dir {}", typed(&folder.to_string_lossy()))
    }
}

/// `word` as a person types it into a shell.
fn typed(word: &str) -> String {
    let is_plain = |c: char| c.is_ascii_alphanumeric() || "-_./:@%".contains(c);
    if !word.is_empty() && word.chars().all(is_plain) {
        word.to_owned()
    } else {
        format!("'{}'", word.replace('\'', "'\\''"))
    }
}

fn notices(folder: &Path) -> Result<Option<Vec<Notice>>, FinderError> {
    let options = options_for(folder);
    let found = saved::list(folder)?;
    Ok(found.map(|found| {
        let mut notices: Vec<Notice> = found
            .iter()
            .map(|one| Notice::of(one, Language::English, &options))
            .collect();
        notices.sort_by(|one, other| (one.kind, &one.id).cmp(&(other.kind, &other.id)));
        notices
    }))
}

fn list(folder: &Path) -> Result<String, FinderError> {
    let notices = notices(folder)?;
    let Some(place) = where_it_is_off(folder) else {
        return Ok(notices.map_or_else(
            || {
                format!(
                    "Your home has not looked around yet: it does so while it runs, and has a \
                     list after a few seconds. One that runs with `--portal-bind 127.0.0.1` \
                     looks nowhere until its settings name a network: {ABOUT}"
                )
            },
            |notices| shown(&notices, folder),
        ));
    };
    let mut said = format!(
        "Your home does not look for new devices, because of {place}: `finder` is switched off \
         there. Without that line it looks for them, once you have started it again."
    );
    if let Some(notices) = notices {
        said.push_str("\n\nWhat it had found before that:\n\n");
        said.push_str(&shown(&notices, folder));
    }
    Ok(said)
}

fn shown(notices: &[Notice], folder: &Path) -> String {
    let (new, others): (Vec<_>, Vec<_>) = notices
        .iter()
        .partition(|one| one.standing == Standing::New && one.can_be_taken_in);
    let mut said = if new.is_empty() {
        "There is nothing new at home.".to_owned()
    } else {
        "New at home:\n".to_owned()
    };
    let names: Vec<String> = new.iter().map(|one| typed(&one.id)).collect();
    let width = names.iter().map(|name| name.chars().count()).max();
    let width = width.unwrap_or_default();
    // Writing to a text does not fail.
    for (one, name) in new.iter().zip(&names) {
        let short = one_line(&one.in_short(), 100);
        let _ = write!(said, "\n  {name:width$}   {short} — {}", one.todo);
    }
    if let Some(name) = names.first() {
        let options = options_for(folder);
        let _ = write!(
            said,
            "\n\nWhat you do not want goes out of this list by its first word: `cave-home found \
             --ignore {name}{options}`"
        );
    }
    let count = |is_it: &dyn Fn(&&&Notice) -> bool| others.iter().filter(is_it).count();
    let at_home = count(&|one| one.standing == Standing::AtHome);
    let ignored = count(&|one| one.standing == Standing::Ignored);
    let seen = others.len() - at_home - ignored;
    if !others.is_empty() {
        let _ = write!(
            said,
            "\n\nBesides: {at_home} in your home already, {seen} that your hub only sees, \
             {ignored} that you did not want. `cave-home found --json` has all of them."
        );
    }
    said
}

fn told(error: &FinderError, folder: &Path) -> String {
    let is_closed = match error {
        FinderError::Unreadable { reason, .. } => reason.kind() == ErrorKind::PermissionDenied,
        // Whoever can read the list and not write it is not the user of the home.
        FinderError::NotSaved { reason, .. } => reason.contains("ermission denied"),
        _ => false,
    };
    if is_closed {
        return format!(
            "the list of devices in `{}` is for the user your home runs as: put `sudo` in front \
             of this command",
            folder.display()
        );
    }
    match error {
        FinderError::NotThere => {
            "there is no device with this name in the list: `cave-home found` shows them".to_owned()
        }
        error => error.message(Language::English),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use cave_home_finder::Step;
    use std::sync::atomic::{AtomicU32, Ordering};

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    /// The files of the finder in a folder of its own, removed with it.
    struct Home(std::path::PathBuf);

    impl Home {
        fn new(found: &str) -> std::io::Result<Self> {
            /// Tells the folders of one test process apart.
            static NUMBER: AtomicU32 = AtomicU32::new(0);
            let number = NUMBER.fetch_add(1, Ordering::Relaxed);
            let name = format!("cave-home-found-{}-{number}", std::process::id());
            let folder = std::env::temp_dir().join(name);
            std::fs::create_dir_all(&folder)?;
            if !found.is_empty() {
                let content = format!(r#"{{"version": 1, "found": [{found}]}}"#);
                std::fs::write(folder.join("found-devices.json"), content)?;
            }
            Ok(Self(folder))
        }
    }

    impl Drop for Home {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn device(kind: &str, number: u8, name: &str, standing: &str) -> String {
        format!(
            r#"{{"id": "{kind}:{number}", "kind": "{kind}", "name": "{name}", "model": null,
            "unique_id": "{number}", "place": {{"network": ["192.0.2.{number}:80"]}},
            "standing": "{standing}", "ids": ["service:{number}"]}}"#
        )
    }

    #[test]
    fn each_new_device_has_a_line_and_the_others_are_counted() -> TestResult {
        let all = [
            device("knx_gateway", 30, "Office", "new"),
            device("hue_bridge", 21, "Hall", "new"),
            device("wled", 22, "Shelf", "at_home"),
            device("printer", 23, "Laser", "new"),
        ];
        let home = Home::new(&all.join(","))?;
        let options = options_for(&home.0);
        let said = answer(&home.0, &Wanted::List)?;
        let expected = format!(
            "New at home:\n\n  hue_bridge:21    Hue bridge \"Hall\" at 192.0.2.21 — to take it in, \
             type `sudo cave-home hue pair 192.0.2.21{options}` on your hub\n  knx_gateway:30   KNX \
             system \"Office\" at 192.0.2.30 — to take it in, write `knx: {{tunneling: {{host: \
             192.0.2.30}}}}` into configuration.yaml on your hub, and start your hub again\n\nWhat \
             you do not want goes out of this list by its first word: `cave-home found --ignore \
             hue_bridge:21{options}`\n\nBesides: 1 in your home already, 1 that your hub only sees, \
             0 that you did not want. `cave-home found --json` has all of them."
        );
        assert_eq!(said, expected);
        Ok(())
    }

    #[test]
    fn what_somebody_ignores_is_gone_until_they_take_it_back() -> TestResult {
        let home = Home::new(&device("hue_bridge", 21, "Hall", "new"))?;
        let id = "hue_bridge:21".to_owned();
        answer(&home.0, &Wanted::Ignore(id.clone()))?;
        let said = answer(&home.0, &Wanted::List)?;
        assert!(said.starts_with("There is nothing new at home."), "{said}");
        assert!(said.contains("1 that you did not want"), "{said}");
        answer(&home.0, &Wanted::Notice(id.clone()))?;
        assert!(answer(&home.0, &Wanted::List)?.contains("Hall"));
        for wanted in [Wanted::Notice(id), Wanted::Ignore("x".to_owned())] {
            let said = answer(&home.0, &wanted).err().unwrap_or_default();
            assert!(said.contains("no device with this name"), "{said}");
        }
        Ok(())
    }

    #[test]
    fn a_home_that_has_not_looked_yet_says_so() -> TestResult {
        let home = Home::new("")?;
        assert!(answer(&home.0, &Wanted::List)?.contains("has not looked around yet"));
        assert_eq!(answer(&home.0, &Wanted::Json)?, "[]");
        Ok(())
    }

    #[test]
    fn a_home_that_is_not_to_look_says_which_line_says_so() -> TestResult {
        let home = Home::new("")?;
        let settings = |text: &str| std::fs::write(home.0.join("configuration.yaml"), text);
        settings("knx:\nfinder: false\n")?;
        let said = answer(&home.0, &Wanted::List)?;
        assert_eq!(
            said,
            "Your home does not look for new devices, because of configuration.yaml, line 2: \
             `finder` is switched off there. Without that line it looks for them, once you have \
             started it again."
        );
        for text in ["finder: true\n", "finder:\n", "finder: maybe\n", "", "a: ["] {
            settings(text)?;
            let said = answer(&home.0, &Wanted::List)?;
            assert!(
                said.starts_with("Your home has not looked around yet"),
                "{said}"
            );
        }
        Ok(())
    }

    #[test]
    fn what_a_home_found_before_it_stopped_looking_is_still_shown() -> TestResult {
        let home = Home::new(&device("hue_bridge", 21, "Hall", "new"))?;
        std::fs::write(home.0.join("configuration.yaml"), "finder: false\n")?;
        let said = answer(&home.0, &Wanted::List)?;
        assert!(said.starts_with("Your home does not look"), "{said}");
        assert!(
            said.contains("\n\nWhat it had found before that:\n\n"),
            "{said}"
        );
        assert!(
            said.contains("New at home:") && said.contains("Hall"),
            "{said}"
        );
        let json = answer(&home.0, &Wanted::Json)?;
        assert!(json.starts_with('['), "programs read this: {json}");
        Ok(())
    }

    /// Its page only opens on this computer, and nobody has named a network.
    #[test]
    fn a_home_without_a_list_says_when_there_will_be_none() -> TestResult {
        let home = Home::new("")?;
        let said = answer(&home.0, &Wanted::List)?;
        assert!(said.contains("--portal-bind"), "{said}");
        assert!(said.contains("docs/devices/finding.md"), "{said}");
        Ok(())
    }

    /// Whoever writes the line as it is has a file without a mistake.
    #[test]
    fn the_line_for_the_settings_is_all_right() -> TestResult {
        let all = [
            device("knx_gateway", 30, "Office", "new"),
            device("esp_home", 31, "Boiler", "new"),
            device("esp_home", 32, "Garage", "new"),
            device("solar_inverter", 33, "Roof", "new"),
            device("solar_inverter", 34, "Barn", "new"),
        ];
        let home = Home::new(&all.join(","))?;
        let notices = notices(&home.0)?.unwrap_or_default();
        let lines: Vec<String> = notices
            .into_iter()
            .filter_map(|notice| match notice.step {
                Step::Line(line) => Some(line + "\n"),
                _ => None,
            })
            .collect();
        assert_eq!(lines.len(), 5);
        let settings = home.0.join("configuration.yaml");
        std::fs::write(&settings, lines.concat())?;
        for path in [&home.0, &settings] {
            let mode = std::os::unix::fs::PermissionsExt::from_mode(0o700);
            std::fs::set_permissions(path, mode)?;
        }
        let checked = crate::configuration::check(&home.0)?;
        assert!(checked.contains("is all right"), "{checked}");
        Ok(())
    }

    /// A shell takes some characters for something else.
    #[test]
    fn a_name_is_as_somebody_types_it() {
        assert_eq!(typed("printer:Laser 9"), "'printer:Laser 9'");
        assert_eq!(typed("a'b"), "'a'\\''b'");
        assert_eq!(typed("hue_bridge:02005e"), "hue_bridge:02005e");
    }
}
