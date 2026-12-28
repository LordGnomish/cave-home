// SPDX-License-Identifier: Apache-2.0
//! The file with the key of the home.

use crate::TestResult;
use crate::support::Folder;
use cave_home_matter::cert::Certificate;
use cave_home_matter::identity::{compressed_fabric_id, group_key};
use cave_home_matter::store::{FILE_NAME, Known, Remembered, Store, StoreError};
use std::fs;
use std::os::unix::fs::{MetadataExt, PermissionsExt, chown};

fn device(node: u64) -> Known {
    Known {
        node,
        maker: 0xFFF1,
        product: 0x8000,
        address: Some(([127, 0, 0, 1], 5540).into()),
        last_event: Some(7),
        last_session: Some(Remembered {
            id: [1; 16],
            secret: [2; 32],
        }),
    }
}

#[test]
fn a_home_is_the_same_after_a_restart() -> TestResult {
    let folder = Folder::new()?;
    let (home, name) = {
        let mut store = Store::open(folder.path())?;
        store.put(device(5))?;
        store.put(device(6))?;
        store.put(Known {
            last_event: Some(8),
            ..device(5)
        })?;
        store.forget(6)?;
        (store.authority().fabric(), store.authority().home_name()?)
    };
    let store = Store::open(folder.path())?;
    assert_eq!(store.authority().fabric(), home);
    assert_eq!(store.authority().home_name()?, name);
    let expected = Known {
        last_event: Some(8),
        ..device(5)
    };
    assert_eq!(store.devices(), [expected]);
    // The hub is the same member as before, so the devices let it in.
    let us = store.authority().hub()?;
    assert_eq!(
        us.node(),
        Store::open(folder.path())?.authority().hub()?.node()
    );
    Ok(())
}

#[test]
fn two_homes_have_nothing_in_common() -> TestResult {
    let (one, other) = (Folder::new()?, Folder::new()?);
    let one = Store::open(one.path())?;
    let other = Store::open(other.path())?;
    assert_ne!(one.authority().home_name()?, other.authority().home_name()?);
    assert_ne!(one.authority().fabric(), other.authority().fabric());
    Ok(())
}

#[test]
fn only_the_user_of_the_hub_reads_the_key() -> TestResult {
    let folder = Folder::new()?;
    Store::open(folder.path())?;
    let path = folder.path().join(FILE_NAME);
    let mode = |path: &std::path::Path| fs::metadata(path).map(|it| it.permissions().mode());
    assert_eq!(mode(&path)? & 0o777, 0o600);
    // Somebody has copied it with other rights.
    fs::set_permissions(&path, fs::Permissions::from_mode(0o644))?;
    Store::open(folder.path())?;
    assert_eq!(mode(&path)? & 0o777, 0o600);
    // Nothing is left lying around.
    assert_eq!(fs::read_dir(folder.path())?.count(), 1);
    Ok(())
}

/// A new key instead of one that cannot be read would lose every device.
#[test]
fn a_damaged_file_stays_as_it_is() -> TestResult {
    let folder = Folder::new()?;
    Store::open(folder.path())?;
    let path = folder.path().join(FILE_NAME);
    let whole = fs::read(&path)?;
    let half = &whole[..whole.len() / 2];
    for content in [half, b"", b"{}", b"{\"version\": 1}"] {
        fs::write(&path, content)?;
        let opened = Store::open(folder.path());
        assert!(
            matches!(opened, Err(StoreError::Damaged { .. })),
            "{opened:?}"
        );
        assert_eq!(fs::read(&path)?, content);
    }
    fs::write(&path, b"{\"version\": 2, \"more\": true}")?;
    let opened = Store::open(folder.path());
    assert!(
        matches!(opened, Err(StoreError::Newer { .. })),
        "{opened:?}"
    );
    fs::remove_file(&path)?;
    fs::create_dir(&path)?;
    assert!(Store::open(folder.path()).is_err());
    Ok(())
}

#[test]
fn what_is_printed_has_no_key_in_it() -> TestResult {
    let folder = Folder::new()?;
    let mut store = Store::open(folder.path())?;
    store.put(device(5))?;
    let printed = format!("{store:?} {:?}", store.devices());
    let file = fs::read_to_string(folder.path().join(FILE_NAME))?;
    let secrets = file.split('"').filter(|part| part.len() >= 32);
    for secret in secrets {
        assert!(!printed.contains(secret));
    }
    assert!(!printed.contains("2, 2, 2, 2"), "{printed}");
    // Numbers are printed in another way than the file has them.
    let us = store.authority().hub()?;
    let printed = format!("{store:?} {us:?}");
    let epoch = format!("{:?}", store.authority().epoch());
    let root = Certificate::from_bytes(&store.authority().root())?;
    let group = compressed_fabric_id(root.key(), us.fabric())
        .and_then(|home| group_key(store.authority().epoch(), &home))?;
    for key in [epoch, format!("{group:?}")] {
        assert!(!printed.contains(key.trim_matches(['[', ']'])), "{printed}");
    }
    Ok(())
}

/// A key that cannot be read is not replaced by a new one: the devices would be
/// lost, and nobody would know why.
#[test]
fn a_key_that_cannot_be_read_stays() -> TestResult {
    let folder = Folder::new()?;
    let path = folder.path().join(FILE_NAME);
    std::os::unix::fs::symlink(&path, &path)?;
    assert!(Store::open(folder.path()).is_err());
    assert!(path.is_symlink());
    Ok(())
}

/// The disk with the key is not there. The next start may find it.
#[test]
fn a_link_that_leads_nowhere_is_no_new_home() -> TestResult {
    let folder = Folder::new()?;
    let path = folder.path().join(FILE_NAME);
    std::os::unix::fs::symlink(folder.path().join("missing"), &path)?;
    let opened = Store::open(folder.path());
    assert!(
        matches!(opened, Err(StoreError::Unreadable { .. })),
        "{opened:?}"
    );
    assert!(path.is_symlink());
    fs::remove_file(&path)?;
    assert!(Store::open(folder.path())?.is_new());
    assert!(!Store::open(folder.path())?.is_new());
    Ok(())
}

/// Somebody has started the hub by hand with `sudo`. The next start is by the
/// system again, whose user has to be able to read the file. Only root can
/// give a file away, so this sees more when root runs it.
#[test]
fn the_key_belongs_to_whoever_the_folder_belongs_to() -> TestResult {
    const SERVICE: u32 = 64_997;
    let folder = Folder::new()?;
    let _ = chown(folder.path(), Some(SERVICE), Some(SERVICE));
    let owner = fs::metadata(folder.path())?.uid();
    let mut store = Store::open(folder.path())?;
    let uid = || fs::metadata(folder.path().join(FILE_NAME)).map(|file| file.uid());
    assert_eq!(uid()?, owner);
    store.put(device(5))?;
    assert_eq!(uid()?, owner);
    Ok(())
}
