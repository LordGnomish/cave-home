// SPDX-License-Identifier: Apache-2.0
//! Somebody stops the service and starts the home by hand, with `sudo` in front.

use crate::browser::Phone;
use crate::program::Program;
use crate::scratch::Scratch;
use crate::support::TestResult;
use crate::tasmota::reading_lamp;
use std::fs;
use std::os::unix::fs::{MetadataExt, chown};

/// The user the home runs as when the system starts it.
const SERVICE: u32 = 64_997;

const RULE: &str = r#"
- alias: "Light for whoever gets up first"
  triggers:
    - trigger: time
      at: "06:30"
  actions:
    - action: light.turn_on
      target:
        entity_id: light.reading_lamp
"#;

/// Everything the home saves meanwhile belongs to whoever has its folder. If it
/// were root's, the service could not read it, and would never start again.
///
/// Only root sees all of this; for anybody else the folder is their own.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_home_that_somebody_runs_as_root_leaves_no_file_of_root_behind() -> TestResult {
    let folder = Scratch::new()?;
    let rules = folder.path().join("automations.yaml");
    fs::write(&rules, RULE)?;
    if fs::metadata(folder.path())?.uid() == 0 {
        for path in [folder.path(), &rules] {
            chown(path, Some(SERVICE), Some(SERVICE))?;
        }
    }
    let home = Program::run(folder.path(), &[]).await?;
    let mut phone = Phone::new(home.page()?);
    phone.sign_in(&home.for_people()?).await?;
    let mut page = phone.leave_open().await?;
    let _lamp = reading_lamp().plug_in(&home.for_devices()?).await?;
    phone.sees(&mut page, "Reading lamp", "Off").await?;
    home.stop().await?;

    let owner = |path| fs::metadata(path).map(|found| (found.uid(), found.gid()));
    let expected = owner(folder.path().to_owned())?;
    let mut names = Vec::new();
    for file in fs::read_dir(folder.path())? {
        let file = file?;
        assert_eq!(owner(file.path())?, expected, "{file:?}");
        names.push(file.file_name().to_string_lossy().into_owned());
    }
    for file in fs::read_dir(folder.path().join("certificates"))? {
        assert_eq!(owner(file?.path())?, expected);
    }
    names.sort();
    let all = [
        "automations.last-good.yaml",
        "automations.yaml",
        "certificates",
        "device-sign-in.txt",
        "names-and-rooms.json",
        "portal-sessions.json",
        "portal-sign-in.txt",
        "what-devices-can-do.json",
    ];
    assert_eq!(names, all);
    Ok(())
}
