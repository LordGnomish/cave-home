// SPDX-License-Identifier: Apache-2.0
//! The file in which a household describes its roofs.

use cave_home_energy::testing::TestResult;
use cave_home_solar_forecast::home::{MAX_BYTES, Roofs, USUAL_EFFICIENCY};
use cave_home_solar_forecast::{PvArray, Site};

const HOUSE: &str = "
# Our house
latitude: 52.5
longitude: 13.4
roofs:
  - name: South
    modules_power: 6200
    declination: 30
    azimuth: 180
  - modules_power: 2_000
    declination: 90
    azimuth: 270
    efficiency: 0.8
clouds:
  today: sensor.clouds_today
  tomorrow: sensor.clouds_tomorrow
production:
  - sensor.roof_total_energy
  - sensor.balcony_total_energy
";

fn house() -> String {
    HOUSE.replace("2_000", "2000")
}

#[test]
fn a_house_with_two_roofs() -> TestResult {
    let roofs = Roofs::from_text(&house())?;
    assert_eq!(roofs.site, Site::new(52.5, 13.4)?);
    let south = PvArray::new(6.2, 30.0, 180.0, USUAL_EFFICIENCY)?;
    let west = PvArray::new(2.0, 90.0, 270.0, 0.8)?;
    assert_eq!(roofs.roofs, [south, west]);
    assert_eq!(roofs.clouds_today.as_deref(), Some("sensor.clouds_today"));
    let tomorrow = Some("sensor.clouds_tomorrow");
    assert_eq!(roofs.clouds_tomorrow.as_deref(), tomorrow);
    assert_eq!(roofs.production.len(), 2);

    let small = "{latitude: 1, longitude: 2, production: sensor.a, \
                 roofs: [{modules_power: 50, declination: 0, azimuth: 0}]}";
    let roofs = Roofs::from_text(small)?;
    assert_eq!(roofs.production, ["sensor.a"]);
    assert_eq!(roofs.clouds_today, None);
    Ok(())
}

/// A household may write a lot about its roofs.
#[test]
fn a_long_file_is_read() -> TestResult {
    let mut text = house();
    text.push_str(&"# more\n".repeat(9000));
    text.truncate(60_000);
    assert_eq!(Roofs::from_text(&text)?, Roofs::from_text(&house())?);
    text.push_str(&"#".repeat(MAX_BYTES - text.len()));
    assert!(Roofs::from_text(&text).is_ok());
    text.push('#');
    assert!(Roofs::from_text(&text).is_err());
    // As many blocks as there can be.
    let deep = format!("{}1{}", "[".repeat(8), "]".repeat(8));
    let told = Roofs::from_text(&deep).err().map(|problem| problem.what);
    assert!(told.is_some_and(|told| told.contains("are expected here")));
    Ok(())
}

/// Every one of these names the line, and what to do there.
#[test]
fn what_is_wrong_is_told_with_its_line() {
    let long = "#".repeat(MAX_BYTES + 1);
    let deep = format!("{}1{}", "[".repeat(20), "]".repeat(20));
    let in_house = |from: &str, to: &str| house().replacen(from, to, 1);
    let cases = [
        (String::new(), "line 1: there is nothing in the file"),
        (long, "line 1: the file is too long"),
        (deep, "line 1: too many blocks"),
        ("latitude: [1".to_owned(), "this is no YAML from here on"),
        (
            "- 1".to_owned(),
            "line 1: `roofs`, `clouds`, `production`, `latitude`, `longitude`",
        ),
        ("a: 1\n---\nb: 1".to_owned(), "a second text begins here"),
        ("a: &x 1\nb: *x".to_owned(), "line 2: write this out"),
        ("[a]: 1".to_owned(), "line 1: a name is expected here"),
        (
            in_house("latitude: 52.5\n", ""),
            "line 3: `latitude` is missing",
        ),
        (
            in_house("latitude: 52.5", "latitude: 95"),
            "line 3: latitude must be between the poles",
        ),
        (
            in_house("longitude: 13.4", "longitude: 200"),
            "line 4: longitude must be",
        ),
        (
            in_house("modules_power: 6200", "modules_power: 6.2"),
            "line 7: `modules_power` is in watts",
        ),
        (
            in_house("latitude: 52.5", "latitude: north"),
            "line 3: `latitude` is a number",
        ),
        (
            in_house("latitude: 52.5", "latitude: 52.5\nlatitude: 53"),
            "line 4: `latitude` is there twice",
        ),
        (
            in_house("declination: 30", "tilt: 30"),
            "line 8: `tilt` is not known here; there is `name`, `modules_power`, `declination`",
        ),
        (
            in_house("declination: 30", "declination: 95"),
            "line 8: `declination` is from 0 for flat to 90 for upright",
        ),
        (
            in_house("azimuth: 180", "azimuth: 400"),
            "line 9: `azimuth` is a direction from 0 to 360, 180 for south",
        ),
        (
            in_house("efficiency: 0.8", "efficiency: 80"),
            "line 13: `efficiency` is from 0 to 1, 0.86 say",
        ),
        (
            in_house("modules_power: 6200", "modules_power: -6200"),
            "line 7: `modules_power` is more than 0",
        ),
        (
            in_house("modules_power: 6200", "modules_power: .nan"),
            "line 7: `modules_power` is a number",
        ),
        (
            in_house("    azimuth: 180\n", ""),
            "line 6: `azimuth` is missing",
        ),
        (
            in_house("sensor.clouds_today", "52"),
            "line 15: a sensor is expected here",
        ),
        (
            in_house("sensor.balcony_total_energy", "sensor.roof_total_energy"),
            "`sensor.roof_total_energy` is there twice, and would be counted twice",
        ),
        (
            "latitude: 1\nlongitude: 1\nroofs: []".to_owned(),
            "line 3: a list of roofs is expected here",
        ),
        (
            "latitude: 1\nlongitude: 1".to_owned(),
            "line 1: `roofs` is missing",
        ),
    ];
    for (text, told) in cases {
        let problem = Roofs::from_text(&text).err();
        let problem = problem.map(|problem| problem.to_string());
        let problem = problem.unwrap_or_default();
        assert!(problem.contains(told), "{problem:?} is not {told:?}");
    }
}

/// The home knows already where it is.
#[test]
fn the_roofs_of_a_home_that_knows_its_place() -> TestResult {
    let site = Site::new(41.0, 29.0)?;
    let text = "roofs:\n  - modules_power: 6200\n    declination: 30\n    azimuth: 180\n";
    let roofs = Roofs::from_text_at(text, site)?;
    assert_eq!(roofs.site, site);
    assert_eq!(roofs.roofs.len(), 1);
    let twice = Roofs::from_text_at(&house(), site).err();
    let twice = twice.map(|problem| problem.to_string()).unwrap_or_default();
    assert!(
        twice.starts_with("line 3: `latitude` is not known here"),
        "{twice}"
    );
    Ok(())
}
