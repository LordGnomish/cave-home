# SPDX-License-Identifier: Apache-2.0
"""Synthetic only: actual CLI exit status and redaction boundary."""
import json
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest

GATE=Path(__file__).with_name("sarif_gate.py")
MARKER="NEVER_PRINT_SYNTHETIC"
def sarif(**extra):
 return json.dumps({"version":"2.1.0","runs":[{"tool":{"driver":{"name":"CodeQL"}},"results":[],**extra}]}).encode()
def note(**extra):return {"message":{"text":MARKER},**extra}
class SarifShape(unittest.TestCase):
 def cli(self,raw,expected):
  with tempfile.TemporaryDirectory() as tmp:
   (Path(tmp)/"fixture.sarif").write_bytes(raw)
   result=subprocess.run([sys.executable,str(GATE),tmp],capture_output=True,timeout=10)
   self.assertNotIn(MARKER.encode(),result.stdout+result.stderr)
   self.assertEqual(result.returncode,expected)
 def test_execution_success_must_be_boolean_true(self):
  for value in (0,1,"false","true",None,[],{}):
   with self.subTest(value=value):self.cli(sarif(invocations=[{"executionSuccessful":value}]),1)
 def test_missing_execution_success(self):self.cli(sarif(invocations=[{}]),1)
 def test_invocation_container(self):
  for value in ({},"",None,0,[{}],[[True]]):
   with self.subTest(value=value):self.cli(sarif(invocations=value),1)
 def test_notification_containers(self):
  for name in ("toolExecutionNotifications","toolConfigurationNotifications"):
   for value in ({},"",None,0,[[]]):
    with self.subTest(name=name,value=value):self.cli(sarif(invocations=[{"executionSuccessful":True,name:value}]),1)
 def test_error_configuration_and_execution(self):
  for name in ("toolExecutionNotifications","toolConfigurationNotifications"):
   with self.subTest(name=name):self.cli(sarif(invocations=[{"executionSuccessful":True,name:[note(level="error")]}]),1)
 def test_invalid_notification_level(self):
  for level in (0,None,"ERROR","unexpected",[]):
   with self.subTest(level=level):self.cli(sarif(invocations=[{"executionSuccessful":True,"toolExecutionNotifications":[note(level=level)]}]),1)
 def test_notification_message_shape(self):
  for value in ({"level":"warning"},{"level":"warning","message":[]}):
   with self.subTest(value=value):self.cli(sarif(invocations=[{"executionSuccessful":True,"toolExecutionNotifications":[value]}]),1)
 def test_duplicate_keys(self):
  for raw in (sarif().replace(b'"results": []',b'"results": [{"ruleId":"fixture"}], "results": []'),
              sarif(invocations=[{"executionSuccessful":True}]).replace(b'"executionSuccessful": true',b'"executionSuccessful": false, "executionSuccessful": true'),
              sarif(invocations=[{"executionSuccessful":True,"toolExecutionNotifications":[note(level="warning")]}]).replace(b'"level": "warning"',b'"level": "error", "level": "warning"')):
   with self.subTest(case=raw.count(b"executionSuccessful")+raw.count(b"level")):self.cli(raw,1)
 def test_nonfinite_json(self):
  for token in (b'NaN',b'Infinity',b'-Infinity',b'1e309'):
   with self.subTest(token=token):self.cli(sarif().replace(b'"results": []',b'"results": [], "properties": {"synthetic": '+token+b'}'),1)
 def test_valid_optional_invocations_and_notification_levels(self):
  self.cli(sarif(),0);self.cli(sarif(invocations=[]),0)
  for value in (note(),note(level="warning"),note(level="note"),note(level="none")):
   with self.subTest(value=value):self.cli(sarif(invocations=[{"executionSuccessful":True,"toolExecutionNotifications":[value],"toolConfigurationNotifications":[]}]),0)
 def test_existing_result_and_boolean_failure(self):
  self.cli(sarif(invocations=[{"executionSuccessful":False}]),1)
  self.cli(sarif().replace(b'"results": []',b'"results": [{"ruleId":"fixture"}]'),1)
if __name__=="__main__":unittest.main()
