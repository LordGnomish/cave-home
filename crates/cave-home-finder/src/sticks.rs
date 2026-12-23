// SPDX-License-Identifier: Apache-2.0
//! Sticks at the USB ports of this computer, by what the system says about
//! them. Nothing is opened: what a stick has to say is in files of the system.

use crate::table::Usb;
use crate::text::clean;
use std::fs;
use std::path::{Path, PathBuf};

/// Where the system says what is there.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StickPlaces {
    /// The serial ports, on Linux: `/sys/class/tty`.
    pub ports: PathBuf,
    /// The files of the devices: `/dev`.
    pub files: PathBuf,
}

impl Default for StickPlaces {
    fn default() -> Self {
        Self {
            ports: "/sys/class/tty".into(),
            files: "/dev".into(),
        }
    }
}

/// How far the entry of the stick is above that of its port. It is three
/// levels, and some more behind other drivers.
const HIGHEST: usize = 8;

impl StickPlaces {
    /// All serial ports at the USB. An empty list where there are none, or
    /// where the system does not say.
    pub(crate) fn sticks(&self) -> Vec<Usb> {
        let mut sticks = self.of_linux();
        if sticks.is_empty() && !self.ports.exists() {
            sticks = self.of_macos();
        }
        sticks.sort_by(|one, other| one.path.cmp(&other.path));
        sticks
    }

    fn of_linux(&self) -> Vec<Usb> {
        let lasting = self.lasting_paths();
        entries(&self.ports)
            .filter_map(|port| {
                let name = port.file_name()?.to_owned();
                // A link to the port, deep below the stick it belongs to.
                let place = fs::canonicalize(&port).ok()?;
                let stick = place
                    .ancestors()
                    .take(HIGHEST)
                    .find(|folder| folder.join("idVendor").is_file())?;
                let interface = place
                    .ancestors()
                    .find(|folder| folder.join("bInterfaceNumber").is_file());
                let file = self.files.join(name);
                let path = lasting
                    .iter()
                    .find(|(target, _)| *target == file)
                    .map_or(file, |(_, link)| link.clone());
                Some(Usb {
                    vendor: number(stick, "idVendor")?,
                    product: number(stick, "idProduct")?,
                    maker: text(stick, "manufacturer"),
                    name: text(stick, "product"),
                    serial: text(stick, "serial"),
                    interface: interface.and_then(|at| text(at, "bInterfaceNumber")),
                    interface_name: interface.and_then(|at| text(at, "interface")),
                    path,
                })
            })
            .collect()
    }

    /// The paths in `/dev/serial/by-id`, each with where it leads now. They
    /// stay the same when the sticks change their ports.
    fn lasting_paths(&self) -> Vec<(PathBuf, PathBuf)> {
        let files = fs::canonicalize(&self.files);
        entries(&self.files.join("serial/by-id"))
            .filter_map(|link| {
                let target = fs::canonicalize(&link).ok()?;
                let below = target.strip_prefix(files.as_ref().ok()?).ok()?;
                Some((self.files.join(below), link))
            })
            .collect()
    }

    /// macOS has a file for each port, and its name says that it is at the
    /// USB. Whose stick it is would only be in the registry of the system.
    fn of_macos(&self) -> Vec<Usb> {
        const BEGINNINGS: [&str; 4] = ["cu.usb", "cu.wchusb", "cu.SLAB_USB", "cu.USB"];
        entries(&self.files)
            .filter(|path| {
                let name = path.file_name().map(|name| name.to_string_lossy());
                name.is_some_and(|name| BEGINNINGS.iter().any(|begin| name.starts_with(begin)))
            })
            .map(|path| Usb {
                vendor: 0,
                product: 0,
                maker: None,
                name: None,
                serial: None,
                interface: None,
                interface_name: None,
                path,
            })
            .collect()
    }
}

fn entries(folder: &Path) -> impl Iterator<Item = PathBuf> {
    fs::read_dir(folder)
        .into_iter()
        .flatten()
        .filter_map(|entry| Some(entry.ok()?.path()))
}

fn text(folder: &Path, file: &str) -> Option<String> {
    clean(&String::from_utf8_lossy(&fs::read(folder.join(file)).ok()?))
}

fn number(folder: &Path, file: &str) -> Option<u16> {
    u16::from_str_radix(&text(folder, file)?, 16).ok()
}

#[cfg(test)]
pub mod tests {
    use super::*;
    use crate::testing::{Folder, TestResult};
    use std::os::unix::fs::symlink;

    /// The folders of a computer with one stick, as Linux has them.
    pub fn plug_in(
        at: &Folder,
        port: &str,
        name: &str,
        by_id: Option<&str>,
    ) -> std::io::Result<()> {
        let stick = at.path().join(format!("sys/devices/usb1/{port}"));
        let place = stick.join(format!("{port}:1.0/{port}/tty/{port}"));
        fs::create_dir_all(&place)?;
        for (file, content) in [
            ("idVendor", "10c4\n"),
            ("idProduct", "ea60\n"),
            ("manufacturer", "Itead\n"),
            ("product", name),
            ("serial", "0001\n"),
        ] {
            fs::write(stick.join(file), content)?;
        }
        fs::write(stick.join(format!("{port}:1.0/bInterfaceNumber")), "00\n")?;
        let ports = at.path().join("sys/class/tty");
        let files = at.path().join("dev");
        fs::create_dir_all(&ports)?;
        fs::create_dir_all(files.join("serial/by-id"))?;
        symlink(&place, ports.join(port))?;
        fs::write(files.join(port), "")?;
        if let Some(link) = by_id {
            symlink(
                format!("../../{port}"),
                files.join("serial/by-id").join(link),
            )?;
        }
        Ok(())
    }

    pub fn places(at: &Folder) -> StickPlaces {
        StickPlaces {
            ports: at.path().join("sys/class/tty"),
            files: at.path().join("dev"),
        }
    }

    #[test]
    fn a_stick_with_a_path_that_stays_and_one_without() -> TestResult {
        let folder = Folder::new()?;
        plug_in(
            &folder,
            "ttyUSB0",
            "Sonoff Zigbee 3.0 USB Dongle Plus\n",
            Some("usb-Itead"),
        )?;
        plug_in(&folder, "ttyUSB1", "CP2102", None)?;
        let sticks = places(&folder).sticks();
        let files = folder.path().join("dev");
        let paths: Vec<_> = sticks.iter().map(|stick| stick.path.clone()).collect();
        assert_eq!(
            paths,
            [files.join("serial/by-id/usb-Itead"), files.join("ttyUSB1")]
        );
        assert_eq!((sticks[0].vendor, sticks[0].product), (0x10c4, 0xea60));
        assert_eq!(
            sticks[0].name.as_deref(),
            Some("Sonoff Zigbee 3.0 USB Dongle Plus")
        );
        assert_eq!(sticks[0].serial.as_deref(), Some("0001"));
        assert_eq!(sticks[0].interface.as_deref(), Some("00"));
        Ok(())
    }

    #[test]
    fn a_serial_port_that_is_not_at_the_usb_is_no_stick() -> TestResult {
        let folder = Folder::new()?;
        let place = folder.path().join("sys/devices/platform/serial/tty/ttyS0");
        fs::create_dir_all(&place)?;
        let ports = folder.path().join("sys/class/tty");
        fs::create_dir_all(&ports)?;
        symlink(&place, ports.join("ttyS0"))?;
        symlink("nowhere", ports.join("ttyUSB9"))?;
        assert_eq!(places(&folder).sticks(), []);
        Ok(())
    }

    #[test]
    fn a_computer_without_sticks_and_without_these_folders_has_none() -> TestResult {
        let folder = Folder::new()?;
        assert_eq!(places(&folder).sticks(), []);
        Ok(())
    }

    #[test]
    fn on_macos_the_name_of_the_file_says_that_it_is_a_stick() -> TestResult {
        let folder = Folder::new()?;
        let files = folder.path().join("dev");
        fs::create_dir_all(&files)?;
        for name in [
            "cu.usbserial-0001",
            "cu.Bluetooth-Incoming-Port",
            "tty.usbserial-0001",
        ] {
            fs::write(files.join(name), "")?;
        }
        let paths: Vec<_> = places(&folder)
            .sticks()
            .into_iter()
            .map(|one| one.path)
            .collect();
        assert_eq!(paths, [files.join("cu.usbserial-0001")]);
        Ok(())
    }
}
