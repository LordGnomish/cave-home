# SPDX-License-Identifier: Apache-2.0
import hashlib
import json
import unittest
from fixture_keys import digest_matches
from sarif_gate import count_findings


def sarif(results, **extra):
    return json.dumps({"version":"2.1.0", "runs":[{"tool":{"driver":{"name":"CodeQL"}}, "results":results, **extra}]}).encode()


class SecurityTests(unittest.TestCase):
    def test_digest_exact(self):
        raw=b"synthetic-only fixture"
        h=hashlib.sha256(raw).hexdigest()
        self.assertTrue(digest_matches(raw,h))
        self.assertFalse(digest_matches(raw+b"x",h))
        self.assertFalse(digest_matches(b"x"*65537,hashlib.sha256(b"x"*65537).hexdigest()))
    def test_results_empty(self):
        self.assertEqual(count_findings(sarif([])),0)
    def test_results_block(self):
        # Even notes or suppressed results require review; no silent bypass.
        self.assertEqual(count_findings(sarif([{"ruleId":"example","level":"note"}])),1)
    def test_missing_and_malformed(self):
        for raw in (b"", b"{}", b'{"version":"2.1.0","runs":[]}', sarif([{}]), sarif(None)):
            with self.subTest(raw=raw), self.assertRaises((ValueError,TypeError)):
                count_findings(raw)
    def test_failed_or_error_analysis(self):
        for invocation in ({"executionSuccessful":False},{"toolExecutionNotifications":[{"level":"error"}]}):
            with self.assertRaises(ValueError):
                count_findings(sarif([],invocations=[invocation]))
    def test_wrong_analyzer(self):
        with self.assertRaises(ValueError):
            count_findings(sarif([]).replace(b"CodeQL",b"NotCodeQL"))

class DependencyTests(unittest.TestCase):
    def test_requirements_exact(self):
        from dependency_gate import expected_requirements
        self.assertEqual(expected_requirements("# comment\nexample-tool==1.0 \\\n --hash=sha256:example\n"),{("example-tool","1.0")})
        with self.assertRaises(ValueError):
            expected_requirements("example-tool>=1.0")
    def test_osv_coverage(self):
        from dependency_gate import osv_coverage
        expected={("example-tool","1.0")}
        p={"package":{"ecosystem":"PyPI","name":"example-tool","version":"1.0"}}
        def report(entries):
            return json.dumps({"results":[{"packages":entries}]}).encode()
        osv_coverage(report([p]),expected)
        with self.assertRaises(ValueError):
            osv_coverage(report([]),expected)
        with self.assertRaises(ValueError):
            osv_coverage(report([{**p,"vulnerabilities":[{"id":"example"}]}]),expected)
