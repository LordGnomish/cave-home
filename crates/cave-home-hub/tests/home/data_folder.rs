// SPDX-License-Identifier: Apache-2.0
//! One home at a time has a data folder for itself.

use crate::support::{Scratch, TestError, TestResult};
use cave_home_hub::{DataFolder, FILE_NAME, Home, HomeConfig, HomeError};
use std::fs;

/// Nobody gets the folder of `scratch`: somebody has it.
fn expect_taken(scratch: &Scratch) -> TestResult {
    let start = Home::start(scratch.config()).err();
    let take = DataFolder::take(scratch.path()).err();
    for refused in [start, take] {
        let error = refused.ok_or("the folder was free")?;
        assert!(
            matches!(&error, HomeError::InUse { folder } if folder == scratch.path()),
            "{error}"
        );
    }
    Ok(())
}

/// The names of the rooms of `home`.
fn rooms(home: &Home) -> Vec<String> {
    let rooms = home.areas().list();
    rooms.into_iter().map(|room| room.name).collect()
}

#[tokio::test]
async fn a_second_home_with_the_same_folder_does_not_start() -> TestResult {
    let scratch = Scratch::new()?;
    let first = scratch.home()?;
    first.areas().create("Kitchen")?;
    // What the first one writes at this moment, say.
    let unfinished = scratch.path().join(format!(".{FILE_NAME}.unfinished"));
    fs::write(&unfinished, "{")?;
    expect_taken(&scratch)?;
    // The second one has not touched it.
    assert_eq!(fs::read_to_string(&unfinished)?, "{");

    // It has done the first one no harm.
    first.areas().create("Hall")?;
    first.stop().await?;
    assert_eq!(rooms(&scratch.home()?), ["Hall", "Kitchen"]);
    Ok(())
}

#[tokio::test]
async fn the_folder_is_free_as_soon_as_the_home_has_stopped() -> TestResult {
    let scratch = Scratch::new()?;
    let first = scratch.home()?;
    let kitchen = first.areas().create("Kitchen")?;
    first.stop().await?;
    // The first one can still be read, and does not come back.
    let second = scratch.home()?;
    second.areas().rename(&kitchen.id, "Pantry")?;
    first.stop().await?;
    expect_taken(&scratch)?;
    second.stop().await?;
    assert_eq!(rooms(&first), ["Kitchen"]);
    assert_eq!(rooms(&scratch.home()?), ["Pantry"]);
    Ok(())
}

#[test]
fn a_home_that_nobody_holds_does_not_keep_the_folder() -> TestResult {
    let scratch = Scratch::new()?;
    for _ in 0..2 {
        drop(scratch.home()?);
        // One that has never been started.
        drop(Home::prepare(scratch.config())?);
        // One that could not be.
        let file = scratch.path().join(FILE_NAME);
        fs::write(&file, "names and rooms")?;
        assert!(Home::prepare(scratch.config()).is_err());
        fs::remove_file(&file)?;
    }
    Ok(())
}

/// The program has more files in there, and takes the folder before it reads
/// the first one.
#[tokio::test]
async fn a_program_can_take_the_folder_for_its_home() -> TestResult {
    let scratch = Scratch::new()?;
    let data_dir = scratch.path().join("home");
    let config = HomeConfig {
        data_dir: data_dir.clone(),
    };
    let folder = DataFolder::take(data_dir.as_path())?;
    assert_eq!(folder.path(), data_dir);
    // It is there from then on.
    assert!(data_dir.is_dir());

    let home = Home::prepare_in(&folder, config.clone())?.start();
    assert_eq!(home.file_path(), data_dir.join(FILE_NAME));
    home.areas().create("Kitchen")?;
    home.stop().await?;
    // The home is done, and the program is not.
    let refused = |result: Result<Home, HomeError>| -> TestResult {
        let error = result.err().ok_or("the folder was free")?;
        assert!(matches!(error, HomeError::InUse { .. }), "{error}");
        Ok(())
    };
    refused(Home::start(config.clone()))?;
    // It may start another one after the first.
    let again = Home::prepare_in(&folder, config.clone())?.start();
    assert_eq!(rooms(&again), ["Kitchen"]);
    drop(folder);
    refused(Home::start(config.clone()))?;
    again.stop().await?;
    assert_eq!(rooms(&Home::start(config)?), ["Kitchen"]);
    Ok(())
}

/// Whatever the program has taken, a home is in the folder of its settings and
/// has that for itself.
#[test]
fn a_home_takes_its_own_folder_if_the_program_has_another() -> TestResult {
    let (mine, other) = (Scratch::new()?, Scratch::new()?);
    let folder = DataFolder::take(other.path())?;
    let home = Home::prepare_in(&folder, mine.config())?.start();
    assert_eq!(home.file_path(), mine.path().join(FILE_NAME));
    expect_taken(&mine)?;
    expect_taken(&other)?;
    Ok(())
}

/// It is for the person at the hub (Charter §6.3).
#[test]
fn whoever_starts_a_second_home_is_told_what_to_do() -> TestResult {
    let scratch = Scratch::new()?;
    let _first = scratch.home()?;
    let error: TestError = scratch.home().err().ok_or("the folder was free")?;
    let folder = scratch.path().display();
    assert_eq!(
        error.to_string(),
        format!(
            "another cave-home is running with the data folder `{folder}` — stop that one first, \
             or choose another folder for this one"
        )
    );
    Ok(())
}
