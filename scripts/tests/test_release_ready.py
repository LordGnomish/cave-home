#!/usr/bin/env python3
# SPDX-License-Identifier: Apache-2.0
"""Release decisions, without GitHub, gh, git, or real waiting."""

import importlib.util
import json
import tempfile
import unittest
import urllib.error
from pathlib import Path

SCRIPT = Path(__file__).resolve().parent.parent / "release-ready.py"
spec = importlib.util.spec_from_file_location("release_ready", SCRIPT)
ready = importlib.util.module_from_spec(spec)
spec.loader.exec_module(ready)

REPO = "owner/cave-home"
COMMIT = "merge-commit"
HEAD = "head-commit"
RUST = "a" * 64


def workflow_run(number, workflow, event, branch, sha, **changes):
    run = {
        "id": number,
        "run_attempt": 1,
        "head_sha": sha,
        "event": event,
        "head_branch": branch,
        "path": f".github/workflows/{workflow}",
        "head_repository": {"full_name": REPO},
        "status": "completed",
        "conclusion": "success",
    }
    run.update(changes)
    return run


def job(name, attempt=1, conclusion="success"):
    return {
        "name": name,
        "run_attempt": attempt,
        "status": "completed",
        "conclusion": conclusion,
    }


class Clock:
    def __init__(self):
        self.now = 0
        self.sleeps = []

    def time(self):
        return self.now

    def sleep(self, seconds):
        self.sleeps.append(seconds)
        self.now += seconds


class GitHub:
    def __init__(self, event="push"):
        branch = "feature" if event == "pull_request" else "main"
        sha = HEAD if event == "pull_request" else COMMIT
        self.lane = workflow_run(1, "rattle-lane.yml", event, branch, sha)
        self.ci = workflow_run(2, "ci.yml", event, branch, sha)
        self.answers = {"rattle-lane.yml": [[self.lane]], "ci.yml": [[self.ci]]}
        self.calls = {"rattle-lane.yml": 0, "ci.yml": 0}
        self.jobs = {1: [job("lane")], 2: [job("cargo test")]}
        self.artifacts = {
            1: [{"name": "rattle-lane", "expired": False}],
            2: [{"name": "cargo-test", "expired": False}],
        }
        common = {"commit": COMMIT, "repository": REPO, "event": event}
        self.records = {
            "rattle-lane": dict(
                common, workflow="rattle-lane.yml", run_id="1", attempt="1", rust=RUST
            ),
            "cargo-test": dict(common, workflow="ci.yml", run_id="2", attempt="1"),
        }
        self.downloads = []
        self.error = None

    def api(self, path):
        if self.error is not None:
            raise self.error
        for workflow, answers in self.answers.items():
            if f"/workflows/{workflow}/runs?" in path:
                index = min(self.calls[workflow], len(answers) - 1)
                self.calls[workflow] += 1
                return {"workflow_runs": answers[index]}
        for number in (1, 2):
            prefix = f"/repos/{REPO}/actions/runs/{number}"
            if path.startswith(prefix + "/attempts/"):
                return {"jobs": self.jobs[number]}
            if path == prefix + "/artifacts?per_page=100":
                return {"artifacts": self.artifacts[number]}
        raise AssertionError(path)

    def fetch(self, run_id, name, destination):
        self.downloads.append(name)
        folder = Path(destination)
        folder.mkdir(parents=True, exist_ok=True)
        filename = "rattle-lane.txt" if name == "rattle-lane" else "cargo-test.txt"
        text = "".join(f"{key}={value}\n" for key, value in self.records[name].items())
        (folder / filename).write_text(text, encoding="utf-8")


class ReleaseReady(unittest.TestCase):
    def setUp(self):
        temporary = tempfile.TemporaryDirectory()
        self.addCleanup(temporary.cleanup)
        self.temp = Path(temporary.name)
        self.output = self.temp / "output"
        self.environment = {
            "GITHUB_REPOSITORY": REPO,
            "GITHUB_EVENT_NAME": "push",
            "GITHUB_SHA": COMMIT,
            "RUNNER_TEMP": str(self.temp),
            "GITHUB_OUTPUT": str(self.output),
        }
        self.github = GitHub()
        self.clock = Clock()

    def check(self, sleep=None):
        ready.release_ready(
            self.environment,
            COMMIT,
            self.github.api,
            self.github.fetch,
            self.clock.time,
            sleep or self.clock.sleep,
        )

    def red(self, sentence):
        with self.assertRaises(SystemExit) as caught:
            self.check()
        self.assertEqual(str(caught.exception), sentence)

    def run_change_is_red(self, workflow, after_records, **changes):
        self.github = GitHub()
        run = self.github.lane if workflow == "rattle-lane.yml" else self.github.ci
        changed = dict(run, **changes)
        answers = [[run], [changed]]
        if after_records:
            answers.insert(1, [run])
        self.github.answers[workflow] = answers
        when = "after the records were read" if after_records else "while the release waited"
        self.red(f"the latest runs changed {when}")

    def test_green_on_main(self):
        self.check()
        self.assertEqual(self.output.read_text(), f"commit={COMMIT}\nrust={RUST}\n")
        self.assertEqual(self.github.downloads, ["rattle-lane", "cargo-test"])
        self.assertEqual(self.clock.sleeps, [])

    def test_green_for_a_pull_request(self):
        self.environment.update(
            GITHUB_EVENT_NAME="pull_request", PR_HEAD=HEAD, PR_BRANCH="feature"
        )
        self.assertNotEqual(COMMIT, HEAD)
        self.assertEqual(
            ready.lookup_for(self.environment), (HEAD, "pull_request", "feature")
        )
        self.github = GitHub("pull_request")
        self.check()
        self.assertEqual(self.output.read_text(), f"commit={COMMIT}\nrust={RUST}\n")

    def test_no_commit_to_look_up(self):
        self.environment["GITHUB_SHA"] = ""
        self.red("there is no commit to look up")

    def test_a_commit_to_look_up_but_no_branch(self):
        self.environment.update(
            GITHUB_EVENT_NAME="pull_request", PR_HEAD=HEAD, PR_BRANCH=""
        )
        self.red("there is no commit to look up")

    def test_nobody_answers(self):
        error = urllib.error.URLError("offline")
        self.github.error = error
        self.red(f"the results of this commit cannot be read: {error}")

    def test_an_answer_that_is_not_json(self):
        error = json.JSONDecodeError("not JSON", "answer", 0)
        self.github.error = error
        self.red(f"the results of this commit cannot be read: {error}")

    def test_ninety_minutes_are_over(self):
        self.github.answers = {"rattle-lane.yml": [[]], "ci.yml": [[]]}
        self.red("the lane or the job cargo test of ci.yml is missing on this commit")
        self.assertEqual(self.clock.sleeps, [60] * 90)

    def test_newest_run_cancelled_and_an_older_one_green(self):
        newer = dict(self.github.ci, id=3, conclusion="cancelled")
        self.github.answers["ci.yml"] = [[self.github.ci, newer]]
        self.red("the latest run of ci.yml was cancelled")

    def test_the_latest_lane_run_was_cancelled(self):
        self.github.lane["conclusion"] = "cancelled"
        self.red("the latest run of the lane was cancelled")

    def test_a_job_of_an_earlier_attempt(self):
        self.github.jobs[2] = [job("cargo test", attempt=0)]
        self.red("the job cargo test belongs to another attempt")

    def test_a_job_that_is_there_twice(self):
        self.github.jobs[2] = [job("cargo test"), job("cargo test")]
        self.red("the job cargo test stands twice in run 2")

    def test_the_cargo_job_is_missing(self):
        self.github.jobs[2] = []
        self.red("the job cargo test of ci.yml is missing on this commit")

    def test_the_cargo_job_is_not_green(self):
        self.github.jobs[2] = [job("cargo test", conclusion="failure")]
        self.red("the job cargo test of ci.yml is not green on this commit")

    def test_cargo_test_still_running_waits_and_then_goes_on(self):
        self.github.jobs[2] = [
            dict(job("cargo test"), status="in_progress", conclusion=None)
        ]

        def finish_cargo(seconds):
            self.clock.sleep(seconds)
            self.github.jobs[2] = [job("cargo test")]

        self.check(finish_cargo)
        self.assertEqual(self.clock.sleeps, [60])
        self.assertEqual(self.output.read_text(), f"commit={COMMIT}\nrust={RUST}\n")

    def test_the_lane_job_is_missing(self):
        self.github.jobs[1] = []
        self.red("the job lane is missing on this commit")

    def test_the_lane_job_is_not_green(self):
        self.github.jobs[1] = [job("lane", conclusion="failure")]
        self.red("the job lane is not green on this commit")

    def test_finished_run_not_green_although_its_job_is(self):
        self.github.ci["conclusion"] = "failure"
        self.red("the run of ci.yml is not green on this commit")

    def test_finished_lane_run_not_green_although_its_job_is(self):
        self.github.lane["conclusion"] = "failure"
        self.red("the lane or the job cargo test of ci.yml is missing on this commit")
        self.assertEqual(self.clock.sleeps, [60] * 90)

    def test_the_newest_run_changes_while_the_release_waits(self):
        self.run_change_is_red("rattle-lane.yml", False, id=3)

    def test_the_newest_run_changes_after_the_records_were_read(self):
        self.run_change_is_red("rattle-lane.yml", True, id=3)

    def test_the_run_outcome_changes_after_the_records_were_read(self):
        self.run_change_is_red("rattle-lane.yml", True, conclusion="failure")

    def test_the_newest_run_has_a_second_attempt(self):
        for after_records in (False, True):
            with self.subTest(after_records=after_records):
                self.run_change_is_red("rattle-lane.yml", after_records, run_attempt=2)

    def test_the_newest_run_is_running_again_after_the_records(self):
        self.run_change_is_red("rattle-lane.yml", True, status="in_progress")

    def test_the_ci_run_changes(self):
        for after_records in (False, True):
            with self.subTest(after_records=after_records):
                self.run_change_is_red("ci.yml", after_records, id=3)

    def test_an_artifact_is_missing(self):
        self.github.artifacts[1] = []
        self.red("the artifact rattle-lane is not there exactly once")

    def test_an_artifact_is_there_twice(self):
        artifact = self.github.artifacts[1][0]
        self.github.artifacts[1] = [artifact, artifact]
        self.red("the artifact rattle-lane is not there exactly once")

    def test_an_artifact_has_expired(self):
        self.github.artifacts[1] = [{"name": "rattle-lane", "expired": True}]
        self.red("the artifact rattle-lane has expired")

    def test_the_cargo_artifact_is_missing_duplicated_or_expired(self):
        artifact = {"name": "cargo-test", "expired": False}
        cases = [
            ([], "is not there exactly once"),
            ([artifact, artifact], "is not there exactly once"),
            ([dict(artifact, expired=True)], "has expired"),
        ]
        for artifacts, reason in cases:
            with self.subTest(reason=reason, artifacts=artifacts):
                self.github = GitHub()
                self.github.artifacts[2] = artifacts
                self.red(f"the artifact cargo-test {reason}")

    def test_a_record_for_another_commit(self):
        self.github.records["rattle-lane"]["commit"] = "another"
        self.red("the record belongs to another commit")

    def test_a_record_for_another_repository(self):
        self.github.records["cargo-test"]["repository"] = "another/repository"
        self.red("the record belongs to another workflow")

    def test_a_record_for_another_workflow(self):
        self.github.records["rattle-lane"]["workflow"] = "another.yml"
        self.red("the record belongs to another workflow")

    def test_a_record_for_another_event(self):
        self.github.records["rattle-lane"]["event"] = "pull_request"
        self.red("the record belongs to another event")

    def test_a_record_for_another_run(self):
        self.github.records["cargo-test"]["run_id"] = "99"
        self.red("the record belongs to another run")

    def test_a_record_for_another_attempt(self):
        self.github.records["rattle-lane"]["attempt"] = "2"
        self.red("the record belongs to another attempt")

    def test_a_digest_that_is_not_64_hex_digits(self):
        for digest in ("a" * 63, "a" * 65, "A" * 64, "not-a-digest"):
            with self.subTest(digest=digest):
                self.github.records["rattle-lane"]["rust"] = digest
                self.red("the digest of stable Rust is not 64 hex digits")

    def bad_record(self, text, keys, ending):
        path = self.temp / "bad-record"
        path.write_text(text, encoding="utf-8")
        with self.assertRaises(SystemExit) as caught:
            ready.read_record(str(path), keys)
        self.assertEqual(str(caught.exception), f"{path} {ending}")

    def test_a_record_with_a_line_more(self):
        self.bad_record("a=1\nb=2\n", ["a"], "does not have the expected lines")

    def test_a_record_with_a_line_less(self):
        self.bad_record("", ["a"], "does not have the expected lines")

    def test_a_record_with_a_name_twice(self):
        # The doubled expected key isolates duplicate detection from the set check.
        for keys in (["a", "b"], ["a", "a"]):
            with self.subTest(keys=keys):
                self.bad_record("a=1\na=2\n", keys, "is not a record")

    def test_a_record_with_an_unknown_name(self):
        self.bad_record("a=1\nunknown=2\n", ["a", "b"], "is not a record")

    def test_a_record_without_an_equals_sign(self):
        self.bad_record("a\n", ["a"], "is not a record")

    def test_latest_run_takes_only_the_right_run(self):
        cases = {
            "commit": {"head_sha": "another"},
            "event": {"event": "pull_request"},
            "branch": {"head_branch": "other"},
            "workflow": {"path": ".github/workflows/ci.yml"},
            "repository": {"head_repository": {"full_name": "somebody/copy"}},
        }
        for field, changes in cases.items():
            with self.subTest(field=field):
                run = dict(self.github.lane, **changes)

                def api(path):
                    return {"workflow_runs": [run]}

                chosen = ready.latest_run(api, REPO, "rattle-lane.yml", COMMIT, "push", "main")
                self.assertIsNone(chosen)

    def test_a_branch_of_somebody_elses_copy_with_the_same_name(self):
        fork = dict(self.github.lane, head_repository={"full_name": "somebody/copy"})

        def api(path):
            return {"workflow_runs": [fork]}

        chosen = ready.latest_run(api, REPO, "rattle-lane.yml", COMMIT, "push", "main")
        self.assertIsNone(chosen)


if __name__ == "__main__":
    unittest.main()
