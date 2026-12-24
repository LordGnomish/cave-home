// SPDX-License-Identifier: Apache-2.0
//! A stick that is open for one person only, and what somebody types so that it is
//! open for the home.
//!
//! FAT32 and exFAT know no owners. Whoever opens such a stick says whose everything
//! on it is (mount(8)), and a desktop says that it belongs to the person at the
//! screen (udisks(8)). The home runs as a user of its own and cannot write there at
//! night. With a line in `/etc/fstab` (fstab(5)) the system opens the stick for the
//! home at every start. The person writes it, and not this program: the computer
//! needs that file to start.

use std::fs;
use std::os::unix::fs::MetadataExt;
use std::path::Path;

/// The folder in which the system opens the stick then.
pub const STICK: &str = "/media/stick";

/// The file systems without owners, as the kernel calls them.
const WITHOUT_OWNERS: [&str; 2] = ["vfat", "exfat"];

/// The file with what the system opens at its start.
const LIST: &str = "/etc/fstab";

/// What somebody types so that the system opens the stick with the folder `place`
/// for the owner of the folder `home`, from the next start of the computer on.
///
/// `None` if the files on it can have owners, and if that file knows it already or
/// has something else in that folder: then a person has to look.
#[must_use]
pub fn lines_for_a_stick(home: &Path, place: &Path) -> Option<Vec<String>> {
    let device = fs::metadata(place).ok()?.dev();
    let owner = fs::metadata(home).ok()?;
    let open = fs::read_to_string("/proc/self/mountinfo").ok()?;
    let form = form_of(device, &open)?;
    let name = name_of(device)?;
    let list = fs::read_to_string(LIST).unwrap_or_default();
    lines(form, &name, (owner.uid(), owner.gid()), &list)
}

/// The file system on `device`, by the list of what is open (proc(5), `mountinfo`).
fn form_of(device: u64, open: &str) -> Option<&str> {
    let (major, minor) = (rustix::fs::major(device), rustix::fs::minor(device));
    let number = format!("{major}:{minor}");
    let is_it = |line: &&str| line.split(' ').nth(2) == Some(&number);
    let (_, about) = open.lines().find(is_it)?.split_once(" - ")?;
    about.split(' ').next()
}

/// The name that `device` has for ever, also in another socket: the system has a
/// link with it for each disk (udev(7)).
fn name_of(device: u64) -> Option<String> {
    let links = fs::read_dir("/dev/disk/by-uuid").ok()?;
    let is_it = |link: &fs::DirEntry| {
        let about = fs::metadata(link.path());
        about.is_ok_and(|about| about.rdev() == device)
    };
    let link = links.filter_map(Result::ok).find(is_it)?;
    link.file_name().into_string().ok()
}

/// The lines for the stick with the file system `form` and this `name`, and for the
/// user and the group `owner`. `list` is what stands in [`LIST`].
fn lines(form: &str, name: &str, owner: (u32, u32), list: &str) -> Option<Vec<String>> {
    let is_one = name
        .chars()
        .all(|sign| sign.is_ascii_hexdigit() || sign == '-');
    if !WITHOUT_OWNERS.contains(&form) || !is_one {
        return None;
    }
    let is_about_it = |line: &str| {
        let mut words = line.split_whitespace();
        let what = words.next().filter(|what| !what.starts_with('#'));
        what.is_some_and(|what| what.contains(name) || words.next() == Some(STICK))
    };
    if list.lines().any(is_about_it) {
        return None;
    }
    let (user, group) = owner;
    Some(vec![
        format!("sudo mkdir -p {STICK}"),
        // `nofail`: the computer starts without the stick as well.
        format!(
            "echo 'UUID={name} {STICK} {form} uid={user},gid={group},umask=077,nofail 0 0' | \
             sudo tee -a {LIST}"
        ),
        "sudo reboot".to_owned(),
    ])
}

#[cfg(test)]
mod tests {
    use super::{form_of, lines};

    /// A small computer with a stick that somebody has plugged in.
    const OPEN: &str = "\
24 1 179:2 / / rw,noatime shared:1 - ext4 /dev/mmcblk0p2 rw
31 24 179:1 / /boot/firmware rw,relatime shared:30 - vfat /dev/mmcblk0p1 rw,fmask=0022
77 24 0:41 / /run/user/1000 rw,nosuid,nodev,relatime shared:55 - tmpfs tmpfs rw,uid=1000
90 24 8:1 / /media/anna/USB\\040DISK rw,nosuid,nodev shared:61 - exfat /dev/sda1 rw,uid=1000
";

    #[test]
    fn a_stick_is_known_by_its_number() {
        for (major, minor, form) in [
            (8, 1, Some("exfat")),
            (179, 1, Some("vfat")),
            (179, 2, Some("ext4")),
            (8, 17, None),
        ] {
            let device = rustix::fs::makedev(major, minor);
            assert_eq!(form_of(device, OPEN), form, "{major}:{minor}");
        }
    }

    #[test]
    fn whoever_types_the_lines_has_the_stick_open_for_the_home() {
        let told = lines("exfat", "5E4F-1A2B", (990, 985), "# UUID=5E4F-1A2B\n");
        let expected = [
            "sudo mkdir -p /media/stick",
            "echo 'UUID=5E4F-1A2B /media/stick exfat uid=990,gid=985,umask=077,nofail 0 0' | \
             sudo tee -a /etc/fstab",
            "sudo reboot",
        ];
        assert_eq!(told, Some(expected.map(str::to_owned).to_vec()));
    }

    /// Files on ext4 have owners. And whoever has written something about the stick
    /// or about that folder has to look at it.
    #[test]
    fn nobody_is_told_a_line_that_does_not_fit() {
        let another = "UUID=77C0-0D1E /media/stick vfat defaults 0 0\n";
        for (form, name, list) in [
            ("ext4", "5E4F-1A2B", ""),
            ("tmpfs", "5E4F-1A2B", ""),
            ("exfat", "' $(reboot)", ""),
            (
                "vfat",
                "5E4F-1A2B",
                "UUID=5E4F-1A2B /mnt/drive vfat defaults 0 0\n",
            ),
            ("vfat", "5E4F-1A2B", another),
        ] {
            assert_eq!(lines(form, name, (990, 985), list), None, "{form} {name}");
        }
        assert!(lines("vfat", "77C0-0D1F", (990, 985), "").is_some());
    }
}
