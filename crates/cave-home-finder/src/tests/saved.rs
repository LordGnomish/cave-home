// SPDX-License-Identifier: Apache-2.0
//! The list for a program beside the finder: a command, or the page.

use super::devices::Announcers;
use super::{change, config, list, ports, until};
use crate::testing::{Answer, Folder, TestResult};
use crate::{Change, Finder, FinderError, Standing, saved};

fn strip() -> Answer {
    Answer::new("_wled._tcp.local", "Shelf", "s.local", 80)
        .txt(&["mac=02005eaa0001"])
        .address("127.0.1.1")
}

#[tokio::test]
async fn somebody_beside_the_finder_reads_its_list_and_ignores_a_device() -> TestResult {
    let (folder, ports) = (Folder::new()?, ports()?);
    assert!(
        saved::list(folder.path())?.is_none(),
        "nobody has looked yet"
    );
    let _devices = Announcers::start(ports, vec![strip()])?;
    let finder = Finder::start(config(&folder, ports))?;
    list(&finder, |list| list.len() == 1).await?;
    // The file is there within seconds.
    until(|| matches!(saved::list(folder.path()), Ok(Some(list)) if list.len() == 1)).await?;
    let there = saved::list(folder.path())?.unwrap_or_default();
    assert_eq!(there, finder.list());

    let is_ignored = |list: &[crate::Found]| list[0].standing == Standing::Ignored;
    saved::ignore(folder.path(), &there[0].id)?;
    assert!(
        is_ignored(&saved::list(folder.path())?.unwrap_or_default()),
        "at once"
    );
    list(&finder, is_ignored).await?;
    saved::notice_again(folder.path(), &there[0].id)?;
    list(&finder, |list| !is_ignored(list)).await?;
    for result in [
        saved::ignore(folder.path(), "nothing"),
        saved::notice_again(folder.path(), "nothing"),
    ] {
        assert!(matches!(result, Err(FinderError::NotThere)));
    }
    finder.stop().await;
    Ok(())
}

#[tokio::test]
async fn what_the_home_has_is_in_the_file_as_such() -> TestResult {
    let (folder, ports) = (Folder::new()?, ports()?);
    let _devices = Announcers::start(ports, vec![strip()])?;
    let mut config = config(&folder, ports);
    config.known = vec![crate::Known {
        id: Some("02005eaa0001".to_owned()),
        ..crate::Known::default()
    }];
    let finder = Finder::start(config)?;
    list(&finder, |list| list.len() == 1).await?;
    finder.stop().await;
    let there = saved::list(folder.path())?.unwrap_or_default();
    assert_eq!(there[0].standing, Standing::AtHome);
    Ok(())
}

#[tokio::test]
async fn a_device_that_is_taken_in_is_at_home_in_the_list_within_seconds() -> TestResult {
    let (folder, ports) = (Folder::new()?, ports()?);
    let _devices = Announcers::start(ports, vec![strip()])?;
    let finder = Finder::start(config(&folder, ports))?;
    list(&finder, |list| list.len() == 1).await?;
    until(|| matches!(saved::list(folder.path()), Ok(Some(list)) if list.len() == 1)).await?;
    finder.set_known(vec![crate::Known {
        id: Some("02005eaa0001".to_owned()),
        ..crate::Known::default()
    }]);
    let is_at_home = || {
        let there = saved::list(folder.path())
            .ok()
            .flatten()
            .unwrap_or_default();
        there.iter().any(|one| one.standing == Standing::AtHome)
    };
    tokio::time::timeout(std::time::Duration::from_secs(15), until(is_at_home)).await??;
    finder.stop().await;
    Ok(())
}

#[tokio::test]
async fn news_comes_once_and_not_again_after_a_restart() -> TestResult {
    let (folder, ports) = (Folder::new()?, ports()?);
    let devices = Announcers::start(ports, vec![strip()])?;
    let finder = Finder::start(config(&folder, ports))?;
    let (_, mut changes) = finder.watch();
    while let Some(next) = changes.next().await {
        if let Change::New(one) = next {
            assert!(one.is_new());
            break;
        }
    }
    devices.leave("Shelf").await;
    change(&mut changes, |change| matches!(change, Change::Gone(_))).await?;
    finder.stop().await;

    devices.are_now(vec![strip()]).await;
    let finder = Finder::start(config(&folder, ports))?;
    let (_, mut changes) = finder.watch();
    list(&finder, |list| list.len() == 1).await?;
    finder.stop().await;
    while let Some(next) = changes.next().await {
        assert!(!matches!(next, Change::New(_)), "{next:?}");
    }
    Ok(())
}
