// SPDX-License-Identifier: Apache-2.0
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_address_is_a_host_with_or_without_a_port() {
        for (address, host, port) in [
            ("192.0.2.1", "192.0.2.1", None),
            (" console.example.net ", "console.example.net", None),
            ("192.0.2.1:8443", "192.0.2.1", Some(8443)),
            ("192.0.2.1:443", "192.0.2.1", Some(443)),
            ("[2001:db8::1]:7443", "[2001:db8::1]", Some(7443)),
            ("[2001:db8::1]", "[2001:db8::1]", None),
        ] {
            let found = place(address).ok();
            assert_eq!(found, Some((host.to_owned(), port)), "{address}");
        }
        for address in [
            "",
            ":443",
            "https://192.0.2.1",
            "a@192.0.2.1",
            "192.0.2.1/x",
            "a b",
        ] {
            assert!(place(address).is_err(), "{address}");
        }
    }

    #[test]
    fn addresses_of_devices_are_read_as_people_write_them() {
        let settings = NetworkSettings {
            devices: Some(vec!["00-00-5E-00-53-01".to_owned()]),
            pausable: vec![" 00:00:5E:00:53:02".to_owned()],
            ..NetworkSettings::default()
        };
        let settings = settings.tidy();
        assert_eq!(settings.devices, Some(vec!["00:00:5e:00:53:01".to_owned()]));
        assert_eq!(settings.pausable, ["00:00:5e:00:53:02"]);
    }
}
