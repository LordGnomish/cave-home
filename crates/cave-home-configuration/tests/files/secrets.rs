// SPDX-License-Identifier: Apache-2.0
//! `!secret`: where it is looked for, and that it is shown to nobody.

use crate::support::{Folder, TestResult, content, mistakes, shown};
use cave_home_configuration::{Configuration, Findings, Secrets};

/// In the folder of the file that asks first, and then further up to the
/// folder of the home.
#[test]
fn a_secret_is_the_nearest_one_with_its_name() -> TestResult {
    let folder = Folder::with(&[
        (
            "configuration.yaml",
            "x: [!secret wifi, !include rooms/bath/bath.yaml]\n",
        ),
        (
            "secrets.yaml",
            "wifi: \"rain-8-teapot\"\ndoor: 4711\nother:\n",
        ),
        ("rooms/bath/bath.yaml", "[!secret wifi, !secret door]"),
        ("rooms/secrets.yaml", "wifi: \"snow-3-kettle\"\n"),
    ])?;
    let home = folder.read()?;
    assert_eq!(
        shown(content(&home, "x")?),
        "[\"rain-8-teapot\", [\"snow-3-kettle\", 4711]]"
    );
    Ok(())
}

#[test]
fn a_secret_that_is_not_there_is_told_with_its_name() -> TestResult {
    let folder = Folder::with(&[("configuration.yaml", "x: !secret wfi\ny: 1\n")])?;
    assert_eq!(
        mistakes(&folder.read()?, "x")?,
        "configuration.yaml, line 1: there is no secret `wfi`; it belongs into the file \
         `secrets.yaml` next to this one, as `wfi: \"…\"`"
    );
    folder.write("secrets.yaml", "wifi: rain-8-teapot\nempty:\n")?;
    assert_eq!(
        mistakes(&folder.read()?, "x")?,
        "configuration.yaml, line 1: there is no secret `wfi` in `secrets.yaml`; did you mean \
         `wifi`?"
    );
    folder.write("configuration.yaml", "x: !secret empty\ny: !secret\n")?;
    let home = folder.read()?;
    assert_eq!(
        mistakes(&home, "x")?,
        "configuration.yaml, line 1: there is nothing behind the secret `empty` in `secrets.yaml`"
    );
    assert_eq!(
        mistakes(&home, "y")?,
        "configuration.yaml, line 2: `!secret` needs a name behind it, as in `!secret wifi`"
    );
    Ok(())
}

/// Whatever is wrong in the file with the secrets, the message has nothing of
/// them. Every section that needs one is told.
#[test]
fn a_mistake_among_the_secrets_is_told_without_them() -> TestResult {
    let folder = Folder::with(&[(
        "configuration.yaml",
        "x: !secret wifi\ny: !secret door\nz: 1\n",
    )])?;
    let quotes = "secrets.yaml, line 2: this line cannot be read; put what is behind the colon in \
                  quotes, as in `name: \"…\"`";
    for (secrets, expected) in [
        ("door: 1\nwifi: @rain8teapot\n", quotes),
        ("door: 1\nwifi: *rain8teapot\n", quotes),
        ("door: 1\nwifi: !rain8teapot\n", quotes),
        ("door: 1\nwifi: rain: 8: teapot\n", quotes),
        (
            "door: 1\nwifi: \"rain8teapot\n",
            "secrets.yaml, line 2: a quotation mark opens here and does not close",
        ),
        (
            "- rain8teapot\n",
            "secrets.yaml, line 1: this file has to have a line for each secret, with its name, a \
             colon and what it is, as in `wifi: \"…\"`",
        ),
    ] {
        folder.write("secrets.yaml", secrets)?;
        let home = folder.read()?;
        for section in ["x", "y"] {
            assert_eq!(mistakes(&home, section)?, expected, "{secrets}");
        }
        content(&home, "z")?;
    }
    Ok(())
}

/// A person writes down that a secret is wrong, and not what it is.
#[test]
fn a_secret_is_in_no_message_and_in_no_debug_output() -> TestResult {
    let folder = Folder::with(&[
        (
            "configuration.yaml",
            "x:\n  port: !secret port\n  list: !secret list\n  spare: !env_var CARGO_PKG_NAME\n  \
             door: !secret door\n",
        ),
        (
            "secrets.yaml",
            "port: rain-8-teapot\nlist: [snow-3-kettle]\ndoor: {code: hail-5-lamp}\n",
        ),
    ])?;
    let home = folder.read()?;
    let node = content(&home, "x")?;
    let found = Findings::default();
    let block = node.block("a thing", &found).ok_or("no block")?;
    let port = block.take("port", |node| node.to_whole(1..=65_535));
    assert_eq!(port, None);
    assert_eq!(block.take("list", |node| node.to_whole(1..=65_535)), None);
    // Of a secret with fields every one is secret.
    let door = block.field("door").ok_or("no door")?;
    let door = door.value.block("a door", &found).ok_or("no block")?;
    assert_eq!(door.take("code", |node| node.to_whole(1..=9_999)), None);
    let (problems, _) = found.finish();
    assert_eq!(
        crate::support::told(&problems),
        "configuration.yaml, line 2: `port` needs a whole number from 1 to 65535, not what is in \
         the secret `port`\n\
         configuration.yaml, line 3: `list` needs a whole number from 1 to 65535, not what is in \
         the secret `list`\n\
         configuration.yaml, line 5: `code` needs a whole number from 1 to 9999, not what is in \
         the secret `door`"
    );
    let everything = format!(
        "{home:?} {node:?} {problems:?} {folder:?}",
        folder = folder.path()
    );
    for secret in ["teapot", "kettle", "lamp"] {
        assert!(!everything.contains(secret), "{everything}");
    }
    // In a text for another reader only if it asks for them.
    let named = node.written(Secrets::Named).text;
    assert!(named.contains("port: !secret port"), "{named}");
    assert!(named.contains("list: !secret list"), "{named}");
    assert!(named.contains("spare: !env_var CARGO_PKG_NAME"), "{named}");
    assert!(
        !named.contains("teapot") && !named.contains("kettle"),
        "{named}"
    );
    let open = node.written(Secrets::Open).text;
    assert!(open.contains("port: rain-8-teapot"), "{open}");
    assert!(open.contains("- snow-3-kettle"), "{open}");
    Ok(())
}

/// For what somebody else says about a section: a reader of its own, or a
/// device in the log.
#[test]
fn secrets_are_taken_out_of_the_words_of_others() -> TestResult {
    let long = "teapot".repeat(20);
    let secrets = format!("wifi: rain-8-teapot\ncode: 471\nlong: {long}\nlines: \"a b\\nc d\"\n");
    let folder = Folder::with(&[
        (
            "configuration.yaml",
            "x: [!secret wifi, !secret code, !secret long, !secret lines]\n",
        ),
        ("secrets.yaml", &secrets),
    ])?;
    let home: Configuration = folder.read()?;
    let cut: String = long.chars().take(60).collect();
    for (words, expected) in [
        ("no host `rain-8-teapot`", "no host `the secret wifi`"),
        (
            "rain-8-teapotrain-8-teapot",
            "the secret wifithe secret wifi",
        ),
        // Other numbers that begin like it stay as they are.
        ("code 471, line 4710", "code the secret code, line 4710"),
        ("a b c d", "the secret lines"),
        // And so does a word that only begins like a long one.
        ("rain-8-teatime at 5", "rain-8-teatime at 5"),
        ("nothing of them", "nothing of them"),
        ("", ""),
    ] {
        assert_eq!(home.without_secrets(words), expected, "{words}");
    }
    // Somebody who shows a part of a long text has shown enough.
    assert_eq!(
        home.without_secrets(&format!("`{cut}…` is no host")),
        "`the secret long…` is no host"
    );
    Ok(())
}

/// The home asks for a secret by its name when it starts the next time, and a
/// part of one has none. Home Assistant does not take over a secret either.
#[test]
fn a_secret_is_not_taken_apart() -> TestResult {
    let folder = Folder::with(&[
        (
            "configuration.yaml",
            "a:\n  <<: !secret common\n  port: 1\nb: {<<: [{port: 1}, !secret common]}\n\
             c: !include_dir_merge_list lists\nd: !include_dir_merge_named fields\n",
        ),
        (
            "secrets.yaml",
            "common: {host: rain-8-teapot}\nlist: [snow-3-kettle]\n",
        ),
        ("lists/a.yaml", "!secret list"),
        ("fields/a.yaml", "!secret common"),
    ])?;
    let home = folder.read()?;
    let nothing =
        "`<<` takes over the fields of another block, as in `<<: *name`, and here is none";
    for (section, expected) in [
        ("a", &*format!("configuration.yaml, line 2: {nothing}")),
        ("b", &*format!("configuration.yaml, line 4: {nothing}")),
        (
            "c",
            "lists/a.yaml, line 1: this file has to be a list, and everything in it starts with a \
             dash, because `!include_dir_merge_list` puts lists together",
        ),
        (
            "d",
            "fields/a.yaml, line 1: this file has to have fields with a name and a colon, because \
             `!include_dir_merge_named` puts those together",
        ),
    ] {
        assert_eq!(mistakes(&home, section)?, expected, "{section}");
    }
    Ok(())
}

/// In braces without quotes a text is a field, with nothing behind it.
#[test]
fn a_secret_that_is_a_field_by_a_slip_is_not_shown() -> TestResult {
    let folder = Folder::with(&[
        ("configuration.yaml", "x: !secret wifi\n"),
        ("secrets.yaml", "wifi: {rain-8-teapot}\n"),
    ])?;
    let home = folder.read()?;
    let found = Findings::default();
    let block = content(&home, "x")?.block("a thing", &found);
    let block = block.ok_or("no block")?;
    assert_eq!(block.take("port", |node| node.to_whole(1..=65_535)), None);
    block.finish();
    let (problems, _) = found.finish();
    assert_eq!(
        crate::support::told(&problems),
        "configuration.yaml, line 1: what is in the secret `wifi` has a field that a thing does \
         not have"
    );
    assert_eq!(
        home.without_secrets("no `rain-8-teapot` here"),
        "no `the secret wifi` here"
    );
    Ok(())
}

/// A file outside of the folder of the home is not the household's.
#[test]
fn a_file_elsewhere_gets_no_secret() -> TestResult {
    let outside = Folder::with(&[
        ("strip.yaml", "!secret wifi"),
        ("secrets.yaml", "wifi: snow-3-kettle\n"),
    ])?;
    let strip = outside.path().join("strip.yaml");
    let folder = Folder::with(&[
        (
            "configuration.yaml",
            &format!("x: !include {}\n", strip.display()),
        ),
        ("secrets.yaml", "wifi: rain-8-teapot\n"),
    ])?;
    assert_eq!(
        mistakes(&folder.read()?, "x")?,
        format!(
            "{}, line 1: a secret can only be asked for by a file in the folder of your home",
            strip.display()
        )
    );
    Ok(())
}

/// Which of the two is right, nobody knows.
#[test]
fn a_secret_that_is_there_twice_is_told_without_its_name() -> TestResult {
    let folder = Folder::with(&[
        ("configuration.yaml", "x: !secret wifi\n"),
        ("secrets.yaml", "wifi: rain-8-teapot\nwifi: snow-3-kettle\n"),
    ])?;
    assert_eq!(
        mistakes(&folder.read()?, "x")?,
        "secrets.yaml, line 2: the name in this line stands here a second time; the first one is \
         in line 1"
    );
    Ok(())
}

/// Half of what a home says has one of these words in it. And a port that comes
/// from the environment is in the line about the page.
#[test]
fn words_that_give_nothing_away_stay_where_they_are() -> TestResult {
    let folder = Folder::with(&[
        (
            "configuration.yaml",
            "x: [!secret name, !env_var CARGO_PKG_NAME, !env_var CARGO_PKG_RUST_VERSION]\n",
        ),
        (
            "secrets.yaml",
            "name: home\nfloor: 1\nunit: °C\ncode: 47 11\n",
        ),
    ])?;
    let home = folder.read()?;
    let port = std::env::var("CARGO_PKG_RUST_VERSION")?;
    assert!((3..8).contains(&port.len()), "{port}");
    for (words, expected) in [
        (
            "your home has 1 rule and 21 °C",
            "your home has 1 rule and 21 °C",
        ),
        ("the code is 47 11", "the code is the secret code"),
        (
            "cave-home-configuration has begun",
            "the environment variable CARGO_PKG_NAME has begun",
        ),
        (&port, &port),
    ] {
        assert_eq!(home.without_secrets(words), expected);
    }
    Ok(())
}

/// An address is read from what people copy, and written in a form of its own.
#[test]
fn an_address_has_its_name_in_every_form() -> TestResult {
    let folder = Folder::with(&[
        (
            "configuration.yaml",
            "x: [!secret a, !secret b, !secret c, !secret d, !secret e, !secret f, !secret g, !secret h, !secret i, !secret j]\n",
        ),
        (
            "secrets.yaml",
            "a: Gateway.example\nb: http://192.0.2.7/\nc: ' https://Roof.example:8080/ '\n\
             d: Attic:3671\ne: '[2001:DB8:0::1]:502'\nf: http://\ng: localhost:80\nh: 'fd00::1:7'\ni: http://hub:80/\nj: http://bridge/\n",
        ),
    ])?;
    let home = folder.read()?;
    for (words, expected) in [
        ("at Gateway.example", "at the secret a"),
        ("at gateway.example:80", "at the secret a:80"),
        ("at 192.0.2.7:80", "at the secret b:80"),
        ("at roof.example:8080", "at the secret c"),
        ("at roof.example alone", "at the secret c alone"),
        ("at Roof.example", "at the secret c"),
        ("at attic:3671", "at the secret d"),
        ("at attic", "at the secret d"),
        ("at the attics", "at the attics"),
        // The home says these itself.
        ("your hub at hub:80", "your hub at the secret i"),
        ("your bridge", "your bridge"),
        ("at [2001:db8:0::1]:502", "at the secret e"),
        ("at 2001:db8:0::1", "at the secret e"),
        ("at 2001:db8::1", "at the secret e"),
        ("at fd00::1:7", "at the secret h"),
        ("at fd00::1:9", "at fd00::1:9"),
        ("at http://example.net", "at http://example.net"),
        ("at localhost:81", "at localhost:81"),
    ] {
        assert_eq!(home.without_secrets(words), expected, "{words}");
    }
    Ok(())
}

/// What a home had before can have other secrets.
#[test]
fn the_secrets_of_two_files_can_be_hidden_together() -> TestResult {
    let folder = Folder::with(&[
        ("configuration.yaml", "x: 1\n"),
        ("before.yaml", "x: !secret wifi\n"),
        ("secrets.yaml", "wifi: rain-8-teapot\n"),
    ])?;
    let now = folder.read()?;
    let words = "no host `rain-8-teapot`";
    assert_eq!(now.without_secrets(words), words);
    let before = Configuration::read_as(folder.path(), "before.yaml");
    let before = before.map_err(|_| "it is wrong")?.ok_or("no file")?;
    let both = now.with_secrets_of(&before);
    assert_eq!(both.without_secrets(words), "no host `the secret wifi`");
    assert_eq!(both.sections.len(), 1);
    Ok(())
}
