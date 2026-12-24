// SPDX-License-Identifier: Apache-2.0
//! `somfy:`: what is behind a box from Somfy, with the token of its developer
//! mode. Home Assistant asks for both in a dialogue (`overkiz`), so the fields
//! are of this home. What a person writes stands in `docs/devices/somfy.md`.

use super::{Adapter, NotNow, With};
use crate::configuration::{HomeSettings, Reading, Section};
use crate::log::log_line;
use cave_home_configuration::{Block, Expected, Findings, Node, Value};
use cave_home_cover::DeviceClass;
use cave_home_cover::somfy::{
    self, PORT, SomfyConfig, SomfyError, SomfyStatus, Token, Wish, is_a_host,
};
use std::collections::BTreeMap;
use std::path::Path;
use std::time::Duration;
use tokio::time::{sleep, timeout};

pub struct Somfy;

impl Adapter for Somfy {
    const NAME: &'static str = "your Somfy box";
    type Settings = SomfyConfig;
    type Running = somfy::Somfy;

    fn read(reading: &mut Reading, _: &HomeSettings) -> Option<SomfyConfig> {
        let folder = reading.folder().to_owned();
        reading.section("somfy", |section| settings(section, &folder))
    }

    async fn start(settings: &SomfyConfig, with: &With) -> Result<Self::Running, NotNow> {
        let started = Self::Running::start(settings, &with.home);
        let somfy = started.map_err(|error| match error {
            // Somebody can put the file right while the home runs.
            SomfyError::Stored { .. } => NotNow::Later(Some(error.to_string())),
            error => NotNow::Never(error.to_string()),
        })?;
        // Not at each try before that.
        let line = format!("your home connects to your Somfy box at {}", settings.host);
        log_line(&with.hiding.without_secrets(&line));
        first_word(|| somfy.status() != SomfyStatus::Connecting).await;
        Ok(somfy)
    }

    async fn stop(running: Self::Running) {
        running.stop().await;
    }
}

/// How long the start waits for the first word of a device, so that the rules
/// find it in the home. One that is away does not hold up the others for longer.
const FIRST_WORD: Duration = Duration::from_secs(3);

/// Waits until a device `has_spoken`, or was tried in vain, and not longer than
/// [`FIRST_WORD`].
pub async fn first_word(has_spoken: impl Fn() -> bool + Send + Sync) {
    let waiting = async {
        while !has_spoken() {
            sleep(Duration::from_millis(20)).await;
        }
    };
    let _ = timeout(FIRST_WORD, waiting).await;
}

fn settings(section: &Section<'_>, folder: &Path) -> Option<SomfyConfig> {
    let found = section.found;
    let block = section.one()?.block("your Somfy box", found)?;
    let host = block.needed("host", |node| {
        let expected = Expected::Said("the address of your Somfy box, such as `192.0.2.30`");
        host_in(node).ok_or(expected)
    });
    let port = port_in(&block);
    let what = "`token` needs the token from the TaHoma app, one long word";
    let token = secret_in(&block, "token", found, what, Token::new);
    let wishes = block
        .field("devices")
        .map(|field| wishes(&field.value, found));
    block.finish();
    Some(SomfyConfig {
        port: port.unwrap_or(PORT),
        wishes: wishes.unwrap_or_default(),
        ..SomfyConfig::new(host?, token?, folder)
    })
}

/// The address of a device in the house.
pub fn host_in(node: &Node) -> Option<String> {
    let host = node.to_text().ok()?.trim();
    is_a_host(host).then(|| host.to_owned())
}

/// The secret in the field `name`. If it cannot be one, that is told with
/// `what`, and not with what stands there: it may be most of the secret.
pub fn secret_in<T>(
    block: &Block<'_>,
    name: &'static str,
    found: &Findings,
    what: &str,
    read: fn(&str) -> Option<T>,
) -> Option<T> {
    let (place, secret) = block.needed(name, |node| {
        Ok((node.place.clone(), node.to_text().ok().and_then(read)))
    })?;
    if secret.is_none() {
        found.problem(&place, what);
    }
    secret
}

/// The port of a device, if it is not the usual one.
pub fn port_in(block: &Block<'_>) -> Option<u16> {
    let port = block.take("port", |node| node.to_whole(1..=65_535));
    port.and_then(|port| u16::try_from(port).ok())
}

/// What the household says of its devices, by their names in the app.
fn wishes(node: &Node, found: &Findings) -> BTreeMap<String, Wish> {
    let fields = match &node.value {
        Value::Fields(fields) => fields.as_slice(),
        Value::Nothing => &[],
        _ => {
            let what = "`devices` needs the names in the TaHoma app, each with a colon and what \
                        your home should know";
            found.problem(&node.place, what);
            &[]
        }
    };
    let mut wishes = BTreeMap::new();
    for field in fields {
        let Some(block) = field.value.block("a device of your Somfy box", found) else {
            continue;
        };
        let name = block.take("name", |node| {
            let name = node.to_text()?.trim();
            (!name.is_empty())
                .then(|| name.to_owned())
                .ok_or(Expected::Text)
        });
        let words = DeviceClass::ALL.map(DeviceClass::word);
        let class = block.take("device_class", |node| node.to_word(&words));
        let one_button = block.take("one_button", Node::to_bool);
        block.finish();
        let class = class.and_then(DeviceClass::from_word);
        let wish = Wish {
            name,
            class,
            one_button: one_button.unwrap_or_default(),
        };
        wishes.insert(field.name.trim().to_owned(), wish);
    }
    wishes
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::configuration::testing::{home_with, told};

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    fn read(text: &str) -> std::io::Result<(Option<SomfyConfig>, Vec<String>)> {
        let mut reading = home_with(text)?;
        let settings = Somfy::read(&mut reading, &HomeSettings::default());
        Ok((settings, told(reading)))
    }

    #[test]
    fn a_box_has_an_address_and_a_token() -> TestResult {
        let (settings, told) = read(
            "somfy:\n  host: gateway-1234.local\n  port: 443\n  token: 0123456789\n  devices:\n    \
             Store banne: {name: Terrace, device_class: Awning}\n    Moteur 3:\n    Gate: {one_button: true}\n",
        )?;
        assert_eq!(told, [""; 0]);
        let settings = settings.ok_or("no box")?;
        assert_eq!(settings.host, "gateway-1234.local");
        assert_eq!(settings.port, 443);
        assert_eq!(Some(settings.token), Token::new("0123456789"));
        let terrace = Wish {
            name: Some("Terrace".to_owned()),
            class: Some(DeviceClass::Awning),
            one_button: false,
        };
        let gate = Wish {
            one_button: true,
            ..Wish::default()
        };
        let expected = [
            ("Gate".to_owned(), gate),
            ("Moteur 3".to_owned(), Wish::default()),
            ("Store banne".to_owned(), terrace),
        ];
        assert_eq!(settings.wishes, expected.into());
        let (settings, _) = read("somfy: {host: 192.0.2.30, token: 0123456789}\n")?;
        assert_eq!(settings.ok_or("no box")?.port, PORT);
        Ok(())
    }

    /// One sentence with the line, and never the token.
    #[test]
    fn a_mistake_is_a_sentence_without_the_token() -> TestResult {
        for (text, expected) in [
            (
                "somfy:\n  host: https://192.0.2.30\n  token: 0123456789\n",
                "line 2: `host` needs the address of your Somfy box, such as `192.0.2.30`, not \
                 `https://192.0.2.30`",
            ),
            (
                "somfy:\n  host: 192.0.2.30\n",
                "line 2: your Somfy box needs `token`",
            ),
            (
                "somfy:\n  host: 192.0.2.30\n  token: 01234 56789\n",
                "line 3: `token` needs the token from the TaHoma app, one long word",
            ),
            (
                "somfy:\n  host: 192.0.2.30\n  token:\n",
                "line 3: `token` needs the token from the TaHoma app, one long word",
            ),
            (
                "somfy:\n  host: 192.0.2.30\n  token: 0123456789\n  devices:\n    A:\n      \
                 device_class: awnin\n",
                "line 6: `device_class` cannot be `awnin`; did you mean `awning`?",
            ),
            (
                "somfy:\n  host: 192.0.2.30\n  token: 0123456789\n  devices: [A]\n",
                "line 4: `devices` needs the names in the TaHoma app, each with a colon and what \
                 your home should know",
            ),
            (
                "somfy:\n  host: 192.0.2.30\n  token: 0123456789\n  tokens: 0123456789\n",
                "line 4: `tokens` is not a field of your Somfy box; did you mean `token`?",
            ),
        ] {
            let (settings, told) = read(text)?;
            assert_eq!(settings, None, "{text}");
            assert_eq!(told, [expected], "{text}");
        }
        Ok(())
    }
}
