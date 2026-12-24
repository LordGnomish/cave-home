// SPDX-License-Identifier: Apache-2.0
//! The sign-in for the household's devices: one file in the data folder,
//! created on the first start and only read on every later one.

mod scratch;

use cave_home_binary::sign_in::{FILE_NAME, SignIn, USER_NAME};
use scratch::Scratch;
use std::collections::BTreeSet;
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::sync::Barrier;
use std::sync::atomic::{AtomicBool, Ordering};

type TestResult = Result<(), Box<dyn std::error::Error>>;

/// The permission bits of a file or folder.
fn mode(path: &Path) -> std::io::Result<u32> {
    Ok(fs::metadata(path)?.permissions().mode() & 0o7777)
}

/// What stops the start, as the person at the hub reads it.
fn refusal(data_dir: &Path) -> Result<String, &'static str> {
    SignIn::load_or_create(data_dir)
        .err()
        .map(|error| error.to_string())
        .ok_or("the sign-in was accepted")
}

/// The names of everything in `folder`.
fn names_in(folder: &Path) -> std::io::Result<Vec<String>> {
    let mut names = Vec::new();
    for entry in fs::read_dir(folder)? {
        names.push(entry?.file_name().to_string_lossy().into_owned());
    }
    names.sort();
    Ok(names)
}

#[test]
fn the_first_start_creates_a_file_that_only_its_owner_can_read() -> TestResult {
    let folder = Scratch::new()?;
    let sign_in = SignIn::load_or_create(folder.path())?;
    assert!(sign_in.is_new());
    assert_eq!(sign_in.path(), folder.path().join(FILE_NAME));
    assert_eq!(mode(sign_in.path())?, 0o600);
    // Nothing else is left in the folder.
    assert_eq!(names_in(folder.path())?, [FILE_NAME]);
    Ok(())
}

#[test]
fn the_file_shows_the_name_and_the_password_to_a_person() -> TestResult {
    let folder = Scratch::new()?;
    let sign_in = SignIn::load_or_create(folder.path())?;
    let text = fs::read_to_string(sign_in.path())?;
    let name = format!("name: {USER_NAME}");
    let password = format!("password: {}", sign_in.password());
    assert!(
        text.lines().any(|line| line == name),
        "no line with the name"
    );
    assert!(
        text.lines().any(|line| line == password),
        "no line with the password"
    );
    Ok(())
}

#[test]
fn a_password_has_100_bits_and_no_characters_that_look_alike() -> TestResult {
    // Characters that are mistaken for one another on paper. Not one of
    // them is used, so none has to be told from another.
    const LOOK_ALIKES: &str = "0oO1lIi|2zZ5sS6bG8B9gqQuUvV";
    let mut used = BTreeSet::new();
    for _ in 0..200 {
        let folder = Scratch::new()?;
        let sign_in = SignIn::load_or_create(folder.path())?;
        let groups: Vec<&str> = sign_in.password().split('-').collect();
        assert_eq!(groups.len(), 6);
        for group in groups {
            assert_eq!(group.len(), 4);
            used.extend(group.chars());
        }
    }
    for character in &used {
        assert!(
            character.is_ascii_lowercase() || character.is_ascii_digit(),
            "{character:?} is not a small letter or a digit"
        );
        assert!(!LOOK_ALIKES.contains(*character), "{character:?}");
    }
    // 4800 characters show every character there is; a missing one has a
    // chance of 19 * (18/19)^4800, below 10^-111.
    let characters = f64::from(u32::try_from(used.len())?);
    let bits = 24.0 * characters.log2();
    assert!(bits >= 100.0, "{bits} bits from {} characters", used.len());
    Ok(())
}

#[test]
fn a_later_start_uses_the_same_sign_in_and_leaves_the_file_alone() -> TestResult {
    let folder = Scratch::new()?;
    let first = SignIn::load_or_create(folder.path())?;
    let before = fs::read(first.path())?;
    let second = SignIn::load_or_create(folder.path())?;
    assert!(!second.is_new());
    assert_eq!(second.password(), first.password());
    assert_eq!(fs::read(second.path())?, before);
    Ok(())
}

#[test]
fn the_file_may_have_been_through_an_editor() -> TestResult {
    let folder = Scratch::new()?;
    let first = SignIn::load_or_create(folder.path())?;
    let path = folder.path().join(FILE_NAME);
    let text = format!(
        "# written down in the kitchen\r\n\r\npassword:   {}  \r\nname: {USER_NAME}",
        first.password()
    );
    fs::write(&path, text)?;
    assert_eq!(
        SignIn::load_or_create(folder.path())?.password(),
        first.password()
    );
    Ok(())
}

#[test]
fn two_folders_get_different_passwords() -> TestResult {
    let mut passwords = BTreeSet::new();
    for _ in 0..50 {
        let folder = Scratch::new()?;
        passwords.insert(SignIn::load_or_create(folder.path())?.password().to_owned());
    }
    assert_eq!(passwords.len(), 50);
    Ok(())
}

#[test]
fn a_file_that_other_users_can_read_is_refused() -> TestResult {
    for open in [0o604, 0o640, 0o644, 0o660, 0o666, 0o602] {
        let folder = Scratch::new()?;
        let sign_in = SignIn::load_or_create(folder.path())?;
        fs::set_permissions(sign_in.path(), fs::Permissions::from_mode(open))?;
        let before = fs::read(sign_in.path())?;

        let message = refusal(folder.path())?;
        assert!(message.contains(FILE_NAME), "{message}");
        assert!(!message.contains(sign_in.password()));
        // Not repaired behind the back of the person: the password may be
        // known to others by now.
        assert_eq!(mode(sign_in.path())?, open);
        assert_eq!(fs::read(sign_in.path())?, before);
    }
    Ok(())
}

#[test]
fn a_damaged_file_is_refused_and_not_overwritten() -> TestResult {
    let good = "acde-fhjk-mnpr-twxy-3473-acde";
    let damaged: Vec<Vec<u8>> = vec![
        Vec::new(),
        b"\n\n# only a remark\n".to_vec(),
        b"name: home\n".to_vec(),
        format!("password: {good}\n").into_bytes(),
        // Cut off in the middle of the password.
        b"name: home\npassword: acde-fhjk-mn".to_vec(),
        b"name: home\npassword:\n".to_vec(),
        format!("name:\npassword: {good}\n").into_bytes(),
        format!("name: home\npassword: {good}\npassword: {good}\n").into_bytes(),
        format!("name: home\npassword: {good}\nsomething else\n").into_bytes(),
        b"name: home\npassword: \xff\xfe\n".to_vec(),
        vec![b'#'; 1024 * 1024],
    ];
    for content in damaged {
        let folder = Scratch::new()?;
        let path = folder.path().join(FILE_NAME);
        fs::write(&path, &content)?;
        fs::set_permissions(&path, fs::Permissions::from_mode(0o600))?;

        let shown = String::from_utf8_lossy(&content[..content.len().min(80)]).into_owned();
        let message = refusal(folder.path()).map_err(|error| format!("{error}: {shown}"))?;
        assert!(message.contains(FILE_NAME), "{message}");
        // The message does not repeat what is in the file: it may be the
        // password but for one character.
        for word in ["acde", "ACDE", "somebody", "something else"] {
            assert!(!message.contains(word), "{message}");
        }
        assert_eq!(fs::read(&path)?, content, "{shown}");
        assert_eq!(names_in(folder.path())?, [FILE_NAME]);
    }
    Ok(())
}

/// Somebody has written it into every lamp already, for the home they had
/// before. Each of these is long enough for a password of one's own, also one
/// from here with a slip in it.
#[test]
fn the_name_and_the_password_are_what_a_person_has_written() -> TestResult {
    for (name, password) in [
        ("somebody", "acde-fhjk-mnpr-twxy-3473-acde"),
        ("home", "acde-fhjk-mnpr-twxy-3473-acd"),
        ("home", "ACDE-FHJK-MNPR-TWXY-3473-ACDE"),
        ("home", "acde-fhjk-mnpr-twxy-3473-acd0"),
        // Pasted twice.
        (
            "home",
            "acde-fhjk-mnpr-twxy-3473-acdeacde-fhjk-mnpr-twxy-3473-acde",
        ),
        ("Haus am See", "Wo ist denn der Schlüssel?"),
    ] {
        let folder = Scratch::new()?;
        let path = folder.path().join(FILE_NAME);
        fs::write(&path, format!("name: {name}\npassword: {password}\n"))?;
        fs::set_permissions(&path, fs::Permissions::from_mode(0o600))?;
        let sign_in = SignIn::load_or_create(folder.path())?;
        assert!(!sign_in.is_new());
        assert_eq!((sign_in.name(), sign_in.password()), (name, password));
    }
    Ok(())
}

/// The file says how, in the words of the message about one that is too short.
#[test]
fn the_file_says_how_long_a_password_of_ones_own_is() -> TestResult {
    let folder = Scratch::new()?;
    let sign_in = SignIn::load_or_create(folder.path())?;
    assert_eq!(sign_in.name(), USER_NAME);
    let text = fs::read_to_string(sign_in.path())?.replace("\n# ", " ");
    assert!(text.contains("name and a password of your own"), "{text}");
    let rule = "15 to 64 characters, and blanks and dashes do not count";
    assert!(text.contains(rule), "{text}");
    fs::write(sign_in.path(), "name: home\npassword: lamp\n")?;
    let message = refusal(folder.path())?;
    assert!(message.contains(rule), "{message}");
    Ok(())
}

#[test]
fn a_folder_in_the_place_of_the_file_is_refused() -> TestResult {
    let folder = Scratch::new()?;
    fs::create_dir(folder.path().join(FILE_NAME))?;
    let message = refusal(folder.path())?;
    assert!(message.contains(FILE_NAME), "{message}");
    Ok(())
}

#[test]
fn a_data_folder_that_does_not_exist_is_created_for_its_owner_only() -> TestResult {
    let folder = Scratch::new()?;
    let data_dir = folder.path().join("not").join("there");
    let sign_in = SignIn::load_or_create(&data_dir)?;
    assert!(sign_in.is_new());
    assert_eq!(mode(&data_dir)?, 0o700);
    Ok(())
}

#[test]
fn a_data_folder_that_cannot_be_written_is_refused() -> TestResult {
    // A file stands where the folder would be. (Taking the permission to
    // write away does not stop the administrator, as whom tests may run.)
    let folder = Scratch::new()?;
    let data_dir = folder.path().join("a-file");
    fs::write(&data_dir, b"")?;
    let message = refusal(&data_dir)?;
    assert!(message.contains("a-file"), "{message}");
    assert!(message.contains("data folder"), "{message}");
    Ok(())
}

#[test]
fn starts_at_the_same_moment_end_with_one_sign_in() -> TestResult {
    const STARTS: usize = 8;
    for _ in 0..50 {
        let folder = Scratch::new()?;
        let barrier = Barrier::new(STARTS);
        let results: Vec<_> = std::thread::scope(|scope| {
            let starts: Vec<_> = (0..STARTS)
                .map(|_| {
                    scope.spawn(|| {
                        barrier.wait();
                        SignIn::load_or_create(folder.path())
                            .map(|sign_in| (sign_in.password().to_owned(), sign_in.is_new()))
                            .map_err(|error| error.to_string())
                    })
                })
                .collect();
            starts
                .into_iter()
                .map(std::thread::ScopedJoinHandle::join)
                .collect()
        });
        let mut passwords = BTreeSet::new();
        let mut created = 0;
        for result in results {
            let (password, is_new) = result.map_err(|_| "a start panicked")??;
            passwords.insert(password);
            created += usize::from(is_new);
        }
        assert_eq!(passwords.len(), 1, "different sign-ins");
        assert_eq!(created, 1);
        assert_eq!(names_in(folder.path())?, [FILE_NAME]);
    }
    Ok(())
}

/// Another program looks at the folder all the time while sign-ins are
/// created in it: no file in it is ever open to other users, whatever its
/// name, and the sign-in is never there in part.
#[test]
fn the_file_is_never_open_to_others_and_never_incomplete() -> TestResult {
    let folder = Scratch::new()?;
    let over = AtomicBool::new(false);
    let (seen, created) = std::thread::scope(|scope| {
        let watching = scope.spawn(|| {
            let mut seen = 0_u32;
            while !over.load(Ordering::Relaxed) {
                for entry in fs::read_dir(folder.path())? {
                    let path = entry?.path();
                    // The file may be gone again by the time it is looked at.
                    let Ok(mode) = mode(&path) else { continue };
                    if mode & 0o077 != 0 {
                        return Err(std::io::Error::other(format!("mode {mode:o}")));
                    }
                    if !path.ends_with(FILE_NAME) {
                        continue;
                    }
                    let Ok(text) = fs::read_to_string(&path) else {
                        continue;
                    };
                    if !text.ends_with('\n') || !text.contains("password: ") {
                        return Err(std::io::Error::other("an incomplete file"));
                    }
                    seen += 1;
                }
            }
            Ok(seen)
        });
        let mut created = Ok(());
        for _ in 0..500 {
            created = SignIn::load_or_create(folder.path())
                .map_err(|error| error.to_string())
                .and_then(|sign_in| {
                    fs::remove_file(sign_in.path()).map_err(|error| error.to_string())
                });
            if created.is_err() {
                break;
            }
        }
        over.store(true, Ordering::Relaxed);
        (watching.join(), created)
    });
    created?;
    // How often the watcher got to see the file is up to the machine.
    let _seen: u32 = seen.map_err(|_| "the watcher panicked")??;
    Ok(())
}

#[test]
fn the_password_does_not_show_when_the_sign_in_is_printed_for_a_developer() -> TestResult {
    let folder = Scratch::new()?;
    let sign_in = SignIn::load_or_create(folder.path())?;
    let printed = format!("{sign_in:?} {sign_in:#?}");
    assert!(!printed.contains(sign_in.password()));
    Ok(())
}

#[test]
fn the_messages_use_the_words_of_the_home() -> TestResult {
    let damaged = Scratch::new()?;
    fs::write(damaged.path().join(FILE_NAME), b"")?;
    fs::set_permissions(
        damaged.path().join(FILE_NAME),
        fs::Permissions::from_mode(0o600),
    )?;
    let short = Scratch::new()?;
    let sign_in = SignIn::load_or_create(short.path())?;
    fs::write(sign_in.path(), "name: home\npassword: lamp\n")?;
    let open = Scratch::new()?;
    let sign_in = SignIn::load_or_create(open.path())?;
    fs::set_permissions(sign_in.path(), fs::Permissions::from_mode(0o644))?;
    for message in [
        refusal(damaged.path())?,
        refusal(short.path())?,
        refusal(open.path())?,
        refusal(Path::new("/dev/null/folder"))?,
    ] {
        let lower = message.to_ascii_lowercase();
        for word in ["mqtt", "broker", "topic", "client", "credential", "token"] {
            assert!(!lower.contains(word), "`{word}` in: {message}");
        }
    }
    Ok(())
}
