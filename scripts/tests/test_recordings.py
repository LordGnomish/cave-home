# SPDX-License-Identifier: Apache-2.0
"""Tests of scripts/recordings.py.

    python3 -I scripts/tests/test_recordings.py
"""

import importlib.util
import pathlib
import tempfile
import unittest

PATH = pathlib.Path(__file__).parents[1] / "recordings.py"
SPEC = importlib.util.spec_from_file_location("recordings", PATH)
recordings = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(recordings)


class LeftOver(unittest.TestCase):
    def test_what_could_belong_to_somebody_is_found(self):
        for said, what in [
            ({"mac": "02:00:00:12:34:AB"}, "hardware address 02:00:00:12:34:AB"),
            ({"id": "example-0200001234ab"}, "hardware address 0200001234ab"),
            ({"0200001234AB": 1}, "hardware address 0200001234AB"),
            ({"ip": ["10.1.2.3"]}, "address 10.1.2.3"),
            ({"server": "10.1.2.3:80"}, "address 10.1.2.3"),
            ({"a": {"serial": "X1"}}, "serial number X1"),
        ]:
            self.assertEqual(list(recordings.left_over(said)), [f"the {what}"])

    def test_what_is_ours_stays(self):
        said = {
            "mac": "00:00:5e:00:53:01",
            "radio": "00:00:5e:00:53:00:00:01",
            "id": "example-00005e005301",
            "addresses": ["192.0.2.20", "224.0.23.12", "255.255.255.0"],
            "serial": "SN-0001",
            "resource": "8015b17f-8336-415b-966a-b364bd082397",
        }
        self.assertEqual(list(recordings.left_over(said)), [])

    def test_no_file_is_written_with_it(self):
        with tempfile.TemporaryDirectory() as folder:
            path = pathlib.Path(folder, "devices/lamp.json")
            with self.assertRaises(SystemExit):
                recordings.write(path, {"mac": "02:00:00:12:34:AB"})
            self.assertFalse(path.exists())
            recordings.write(path, {"mac": "00:00:5e:00:53:01"})
            self.assertTrue(path.exists())


if __name__ == "__main__":
    unittest.main()
