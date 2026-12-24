// SPDX-License-Identifier: Apache-2.0
//! What is still there after a restart, and what goes wrong.

use super::devices::Announcers;
use super::{config, list, ports, until};
use crate::testing::{Answer, Folder, TestResult};
use crate::{Change, Config, Finder, FinderError, Interfaces, Language, Standing, Trouble};

fn strip(number: u32) -> Answer {
    Answer::new(
        "_wled._tcp.local",
        &format!("Strip {number}"),
        &format!("s{number}.local"),
        80,
    )
    .txt(&[&format!("mac=02005eaa{number:04x}")])
    .address(&format!("127.0.1.{number}"))
}

#[tokio::test]
async fn what_was_found_and_ignored_is_there_after_a_restart() -> TestResult {
    let (folder, ports) = (Folder::new()?, ports()?);
    let devices = Announcers::start(ports, vec![strip(1), strip(2)])?;
    let finder = Finder::start(config(&folder, ports))?;
    let found = list(&finder, |list| list.len() == 2).await?;
    finder.ignore(&found[0].id).await?;
    let ignored = |list: &[crate::Found]| {
        let of_no_interest = |one: &&crate::Found| one.standing == Standing::Ignored;
        list.iter().filter(of_no_interest).count() == 1
    };
    assert!(ignored(&finder.list()), "at once");
    assert!(matches!(
        finder.ignore("nothing").await,
        Err(FinderError::NotThere)
    ));
    finder.stop().await;

    let finder = Finder::start(config(&folder, ports))?;
    let list_now = finder.list();
    assert_eq!(list_now.len(), 2);
    assert!(ignored(&list_now));
    assert!(list_now.iter().all(|one| !one.is_here));
    let (_, mut changes) = finder.watch();
    list(&finder, |list| list.iter().all(|one| one.is_here)).await?;
    finder.notice_again(&found[0].id).await?;
    assert!(!ignored(&finder.list()));
    assert!(matches!(
        finder.notice_again("nothing").await,
        Err(FinderError::NotThere)
    ));
    finder.stop().await;
    while let Some(change) = changes.next().await {
        assert!(
            matches!(change, Change::Changed(_)),
            "nothing comes twice: {change:?}"
        );
    }
    drop(devices);
    Ok(())
}

#[tokio::test]
async fn what_was_found_is_in_the_file_when_the_stop_is_over() -> TestResult {
    let (folder, ports) = (Folder::new()?, ports()?);
    let _devices = Announcers::start(ports, vec![strip(1)])?;
    let finder = Finder::start(config(&folder, ports))?;
    let found = list(&finder, |list| list.len() == 1).await?;
    finder.stop().await;
    let finder = Finder::start(config(&folder, ports))?;
    let ids: Vec<_> = finder.list().into_iter().map(|one| one.id).collect();
    assert_eq!(ids, [found[0].id.as_str()]);
    finder.stop().await;
    Ok(())
}

#[tokio::test]
async fn what_is_ignored_is_in_the_file_before_the_answer() -> TestResult {
    let (folder, ports) = (Folder::new()?, ports()?);
    let _devices = Announcers::start(ports, vec![strip(1)])?;
    let finder = Finder::start(config(&folder, ports))?;
    let found = list(&finder, |list| list.len() == 1).await?;
    finder.ignore(&found[0].id).await?;
    let content = std::fs::read_to_string(folder.path().join("ignored-devices.json"))?;
    let content: serde_json::Value = serde_json::from_str(&content)?;
    assert_eq!(content["ignored"][0]["id"], found[0].id.as_str());
    // A power failure: there is no stop.
    drop(finder);
    Ok(())
}

#[tokio::test]
async fn a_file_that_cannot_be_written_is_told_and_the_rest_goes_on() -> TestResult {
    let (folder, ports) = (Folder::new()?, ports()?);
    let _devices = Announcers::start(ports, vec![strip(1)])?;
    let finder = Finder::start(config(&folder, ports))?;
    let found = list(&finder, |list| list.len() == 1).await?;
    // Something else is where the new file has to go.
    let place = folder.path().join(".ignored-devices.json.unfinished/x");
    std::fs::create_dir_all(place)?;
    let result = finder.ignore(&found[0].id).await;
    assert!(
        matches!(result, Err(FinderError::NotSaved { .. })),
        "{result:?}"
    );
    assert_eq!(finder.list()[0].standing, Standing::Ignored, "for now");
    assert!(matches!(
        finder.troubles().as_slice(),
        [Trouble::CannotSave { .. }]
    ));
    finder.stop().await;
    Ok(())
}

#[tokio::test]
async fn a_damaged_file_is_no_reason_not_to_start() -> TestResult {
    let (folder, ports) = (Folder::new()?, ports()?);
    std::fs::write(folder.path().join("found-devices.json"), "{")?;
    let finder = Finder::start(config(&folder, ports))?;
    assert_eq!(finder.list(), []);
    assert!(folder.path().join("found-devices.damaged.json").exists());
    finder.stop().await;
    Ok(())
}

#[tokio::test]
async fn a_folder_that_cannot_be_used_is_an_error_in_plain_words() -> TestResult {
    let folder = Folder::new()?;
    let file = folder.path().join("a file");
    std::fs::write(&file, "")?;
    let result = Finder::start(Config::new(file)).map(|_| ());
    let Err(error) = result else {
        return Err("it cannot start".into());
    };
    assert!(matches!(error, FinderError::Unreadable { .. }));
    for language in Language::ALL {
        assert!(error.message(language).contains("found-devices.json"));
    }
    Ok(())
}

#[test]
fn without_a_runtime_there_is_an_error() -> TestResult {
    let folder = Folder::new()?;
    let result = Finder::start(Config::new(folder.path().to_owned())).map(|_| ());
    assert!(matches!(result, Err(FinderError::NoRuntime)));
    Ok(())
}

#[tokio::test]
async fn without_a_network_the_finder_waits_for_one() -> TestResult {
    let (folder, ports) = (Folder::new()?, ports()?);
    let mut config = config(&folder, ports);
    config.interfaces = Interfaces::Only(vec!["not-there".to_owned()]);
    let finder = Finder::start(config)?;
    let network = "not-there".to_owned();
    let trouble = Trouble::NoSuchNetwork { network };
    until(|| finder.troubles() == [trouble.clone()]).await?;
    finder.stop().await;
    Ok(())
}

#[tokio::test]
async fn a_port_that_another_program_keeps_for_itself_is_told() -> TestResult {
    let (folder, ports) = (Folder::new()?, ports()?);
    let _other = std::net::UdpSocket::bind(("0.0.0.0", ports.mdns))?;
    let finder = Finder::start(config(&folder, ports))?;
    until(|| matches!(finder.troubles().as_slice(), [Trouble::CannotListen { .. }])).await?;
    finder.stop().await;
    Ok(())
}
