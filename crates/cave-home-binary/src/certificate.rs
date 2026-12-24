// SPDX-License-Identifier: Apache-2.0
//! `cave-home certificate`: how a phone comes to trust the home, for a person at the
//! hub. The words are those of the page (`cave_home_portal::trust`).

use crate::config::Config;
use crate::configuration::{PageSettings, Reading};
use crate::household::address_of_the_page;
use crate::network::Place;
use cave_home_portal::label::Lang;
use cave_home_portal::serving::TRUST;
use cave_home_portal::trust::{self, Step, System};
use cave_home_tls::{Authority, Pair, Trouble};
use std::fmt::Write;
use std::io::ErrorKind;
use std::net::IpAddr;
use std::path::Path;
use std::time::SystemTime;

/// The language with this tag, as people and computers write it: `de`, `de_DE.UTF-8`.
#[must_use]
pub fn language(tag: &str) -> Option<Lang> {
    let word = tag.split(['-', '_', '.', '@']).next()?;
    Lang::ALL.into_iter().find(|lang| {
        let known = lang.tag().split('-').next();
        known.is_some_and(|known| known.eq_ignore_ascii_case(word))
    })
}

/// That of this computer (locale(7)).
fn of_this_computer() -> Lang {
    let said = ["LC_ALL", "LC_MESSAGES", "LANG"].into_iter();
    let mut said = said.filter_map(|name| std::env::var(name).ok());
    let first = said.find(|value| !value.is_empty());
    first.and_then(|value| language(&value)).unwrap_or(Lang::En)
}

/// What to do for the home that is started with `cfg`.
///
/// # Errors
/// There is no authority yet, or its files cannot be read.
pub fn explain(cfg: &Config, language: Option<Lang>) -> Result<String, String> {
    let lang = language.unwrap_or_else(of_this_computer);
    let folder = Path::new(&cfg.data_dir);
    let authority = match Authority::load(folder) {
        Ok(Some(authority)) => authority,
        Ok(None) => {
            return Err(format!(
                "There is no certificate in `{}` yet: your home makes one when it starts. Start it \
                 once, or say where it is with `--data-dir`.",
                folder.display()
            ));
        }
        Err(Trouble::Unreadable(path, error)) if error.kind() == ErrorKind::PermissionDenied => {
            return Err(format!(
                "`{}` is for the user your home runs as: put `sudo` in front of this command",
                path.display()
            ));
        }
        Err(trouble) => return Err(trouble.to_string()),
    };
    let page = PageSettings::read(&mut Reading::of(folder));
    let is_known = page
        .certificate
        .as_ref()
        .is_some_and(|files| Pair::read_in_time(files, SystemTime::now()).is_ok());
    let (address, port) = address_of_the_page(&cfg.portal_addr, cfg.portal_port, &page);
    let address = address
        .parse()
        .map(|address: IpAddr| Place::of((address, port).into()));
    let address = address.map_or_else(|_| cfg.portal_addr.clone(), |place| place.to_string());
    let steps = text(&authority, &address, lang);
    if is_known {
        return Ok(format!("{}\n\n{steps}", trust::KNOWN_ALREADY.text(lang)));
    }
    Ok(steps)
}

/// The steps for a home whose page is at `address`.
fn text(authority: &Authority, address: &str, lang: Lang) -> String {
    let title = authority.title();
    let mut text = format!(
        "{}\n\n{}\n\n{}\n  http://{address}{TRUST}\n",
        trust::TITLE.text(lang),
        trust::WHY.text(lang),
        trust::OPEN.text(lang),
    );
    for system in System::ALL {
        let _ = write!(text, "\n{}:\n", system.name().text(lang));
        for (number, step) in (1..).zip(system.steps()) {
            let words = step.words().text(lang).replace("{}", &title);
            let _ = writeln!(text, "  {number}. {words}");
            let letters = match step {
                Step::Do(_) => continue,
                Step::Compare(_) => authority.fingerprint(),
                Step::CompareThumbprint(_) => authority.thumbprint(),
            };
            let _ = writeln!(text, "     {letters}");
        }
    }
    let _ = write!(text, "\n{}\n  https://{address}/\n", trust::THEN.text(lang));
    if let Some(path) = authority.path() {
        let path = path.display().to_string();
        let _ = write!(
            text,
            "\n{}",
            trust::FOR_DEVICES.text(lang).replace("{}", &path)
        );
    }
    text
}

#[cfg(test)]
mod tests {
    use super::language;
    use cave_home_portal::label::Lang;

    #[test]
    fn a_computer_says_its_language_in_many_ways() {
        for (tag, expected) in [
            ("de", Some(Lang::De)),
            ("de_AT.UTF-8", Some(Lang::De)),
            ("tr-TR", Some(Lang::Tr)),
            ("TR", Some(Lang::Tr)),
            ("en_GB@euro", Some(Lang::En)),
            ("C.UTF-8", None),
            ("", None),
            ("fr_FR", None),
        ] {
            assert_eq!(language(tag), expected, "{tag}");
        }
    }
}
