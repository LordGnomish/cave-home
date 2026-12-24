// SPDX-License-Identifier: Apache-2.0
//! Which phones there are to choose from: `cave-home unifi phones`.
//!
//! A home follows nobody whom its settings do not name, so a person has to find out
//! how a phone is written there. The `UniFi` console knows what is on the Wi-Fi.
//! What it answers is for whoever has asked: it is in no file and in no log.

use crate::adapters;
use crate::configuration::{Reading, is_there};
use cave_home_configuration::FILE_NAME;
use cave_home_unifi::home::{Device, UnifiConfig, on_the_wifi};
use serde_json::Value;
use std::fmt::Write;
use std::path::Path;

/// Where it says what to write for a console.
const PAGE: &str = "https://github.com/LordGnomish/cave-home/blob/main/docs/devices/unifi.md";

/// What is on the Wi-Fi of the console that stands in the settings in `folder`, as
/// lines for these settings.
///
/// # Errors
/// What is the matter, and what to do about it.
pub async fn list(folder: &Path) -> Result<String, String> {
    is_there(folder)?;
    let console = adapters::unifi_console(&Reading::of(folder))?;
    let console = console.ok_or_else(|| {
        format!(
            "there is no `unifi:` in {FILE_NAME} yet: write the address of your UniFi console \
             there first, and the name and the password for your home, as in {PAGE}"
        )
    })?;
    let address = console.address.clone();
    let config = UnifiConfig {
        data_dir: folder.to_owned(),
        ..console
    };
    Ok(told(&on_the_wifi(config).await?, &address))
}

fn told(found: &[Device], address: &str) -> String {
    let place = format!("on the Wi-Fi of your UniFi console at {address} at this moment");
    if found.is_empty() {
        return format!("There is nothing {place}, but perhaps guests.");
    }
    let mut said = format!(
        "This is {place}, without the guests.\nYour home follows nobody of them by itself. Ask \
         everybody first, and write\nthose who have agreed below `unifi:` in {FILE_NAME}:\n\n  \
         phones:"
    );
    for Device { name, address } in found {
        // In quotes a name can have any sign in it.
        let name = Value::from(name.as_str());
        // Writing to a text does not fail.
        let _ = write!(said, "\n    - name: {name}\n      mac: {address}");
    }
    said
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::configuration::testing::home_with;

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    /// What it shows is right as it stands there, whatever somebody calls a phone.
    #[test]
    fn the_lines_can_be_copied_into_the_settings() -> TestResult {
        let mut phones = Vec::new();
        for (name, address) in [
            ("Ada's phone: \"the new one\" #2", "00:00:5e:00:53:01"),
            ("- off", "00:00:5e:00:53:02"),
        ] {
            phones.push(Device {
                name: name.to_owned(),
                address: address.parse()?,
            });
        }
        let said = told(&phones, "192.0.2.1");
        let (_, lines) = said.split_once("\n\n").ok_or("no lines")?;
        let text = format!("unifi:\n  host: 192.0.2.1\n  api_key: 1\n{lines}\n");
        let console = adapters::unifi_console(&home_with(&text)?)?.ok_or("no console")?;
        assert_eq!(console.network.ok_or("no phones")?.follow, phones);
        Ok(())
    }

    #[test]
    fn the_page_is_there() {
        let path = PAGE.split_once("/blob/main/").map_or("", |(_, path)| path);
        let repository = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        assert!(repository.join(path).is_file(), "{PAGE}");
    }

    #[test]
    fn without_a_phone_there_is_nothing_to_copy() {
        let said = told(&[], "192.0.2.1");
        assert!(said.starts_with("There is nothing on the Wi-Fi"), "{said}");
        assert!(!said.contains("phones:"), "{said}");
    }
}
