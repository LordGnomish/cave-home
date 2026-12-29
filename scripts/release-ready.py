#!/usr/bin/env python3
# SPDX-License-Identifier: Apache-2.0
"""Waits for the lane and cargo test, and publishes the commit and Rust digest."""

import json
import os
import re
import subprocess
import time
import urllib.error
import urllib.parse
import urllib.request

LANE_KEYS = ["commit", "repository", "workflow", "event", "run_id", "attempt", "rust"]
CARGO_KEYS = ["commit", "repository", "workflow", "event", "run_id", "attempt"]


def github_api(path, repo, token):
    request = urllib.request.Request(
        "https://api.github.com" + path,
        headers={
            "Authorization": "Bearer " + token,
            "Accept": "application/vnd.github+json",
            "X-GitHub-Api-Version": "2022-11-28",
        },
    )
    with urllib.request.urlopen(request, timeout=30) as response:
        return json.load(response)


def fetch_record(run_id, name, folder):
    subprocess.check_call(
        ["gh", "run", "download", str(run_id), "--name", name, "--dir", folder]
    )


def latest_run(api, repo, workflow, lookup, event, branch):
    query = urllib.parse.urlencode({"head_sha": lookup, "event": event, "per_page": "20"})
    data = api(f"/repos/{repo}/actions/workflows/{workflow}/runs?{query}")
    runs = []
    for run in data.get("workflow_runs", []):
        head = run.get("head_repository") or {}
        if (
            run.get("head_sha") == lookup
            and run.get("event") == event
            and run.get("head_branch") == branch
            and run.get("path") == f".github/workflows/{workflow}"
            and head.get("full_name") == repo
        ):
            runs.append(run)
    if not runs:
        return None
    runs.sort(key=lambda run: (run["id"], run.get("run_attempt", 1)), reverse=True)
    return runs[0]


def named_job(api, repo, run, name):
    attempt = run.get("run_attempt", 1)
    jobs = api(
        f"/repos/{repo}/actions/runs/{run['id']}/attempts/{attempt}/jobs?per_page=100"
    ).get("jobs", [])
    found = [job for job in jobs if job.get("name") == name]
    if len(found) > 1:
        raise SystemExit(f"the job {name} stands twice in run {run['id']}")
    if found and str(found[0].get("run_attempt", attempt)) != str(attempt):
        raise SystemExit(f"the job {name} belongs to another attempt")
    return found[0] if found else None


def one_artifact(api, repo, run, name):
    data = api(f"/repos/{repo}/actions/runs/{run['id']}/artifacts?per_page=100")
    found = [item for item in data.get("artifacts", []) if item.get("name") == name]
    if len(found) != 1:
        raise SystemExit(f"the artifact {name} is not there exactly once")
    if found[0].get("expired"):
        raise SystemExit(f"the artifact {name} has expired")


def read_record(path, keys):
    with open(path, encoding="utf-8") as file:
        lines = file.read().splitlines()
    if len(lines) != len(keys):
        raise SystemExit(f"{path} does not have the expected lines")
    record = {}
    for line in lines:
        key, separator, value = line.partition("=")
        if separator != "=" or key in record:
            raise SystemExit(f"{path} is not a record")
        record[key] = value
    if set(record) != set(keys):
        raise SystemExit(f"{path} is not a record")
    return record


def check_record(record, run, workflow, commit, repo, event):
    if record["commit"] != commit:
        raise SystemExit("the record belongs to another commit")
    if record["repository"] != repo or record["workflow"] != workflow:
        raise SystemExit("the record belongs to another workflow")
    if record["event"] != event:
        raise SystemExit("the record belongs to another event")
    if record["run_id"] != str(run["id"]):
        raise SystemExit("the record belongs to another run")
    if record["attempt"] != str(run.get("run_attempt", 1)):
        raise SystemExit("the record belongs to another attempt")


def cargo_conclusion(api, repo, ci_run):
    if ci_run is None:
        return None
    if ci_run.get("status") == "completed" and ci_run.get("conclusion") == "cancelled":
        raise SystemExit("the latest run of ci.yml was cancelled")
    cargo_job = named_job(api, repo, ci_run, "cargo test")
    if ci_run.get("status") == "completed" and cargo_job is None:
        raise SystemExit("the job cargo test of ci.yml is missing on this commit")
    cargo = None
    if cargo_job is not None and cargo_job.get("status") == "completed":
        cargo = cargo_job.get("conclusion")
        if cargo != "success":
            raise SystemExit("the job cargo test of ci.yml is not green on this commit")
    if (
        ci_run.get("status") == "completed"
        and ci_run.get("conclusion") != "success"
        and cargo == "success"
    ):
        raise SystemExit("the run of ci.yml is not green on this commit")
    return cargo


def runs_are_green(api, repo, lane_run, ci_run):
    cargo = cargo_conclusion(api, repo, ci_run)
    if lane_run is None or lane_run.get("status") != "completed":
        return False
    if lane_run.get("conclusion") == "cancelled":
        raise SystemExit("the latest run of the lane was cancelled")
    lane_job = named_job(api, repo, lane_run, "lane")
    if lane_job is None:
        raise SystemExit("the job lane is missing on this commit")
    if lane_job.get("status") != "completed" or lane_job.get("conclusion") != "success":
        raise SystemExit("the job lane is not green on this commit")
    return (
        cargo == "success"
        and ci_run is not None
        and ci_run.get("status") == "completed"
        and ci_run.get("conclusion") == "success"
        and lane_run.get("conclusion") == "success"
    )


def wait_for_runs(api, repo, lookup, event, branch, clock, sleep):
    deadline = clock() + 90 * 60
    lane_run = ci_run = None
    while clock() < deadline:
        try:
            lane_run = latest_run(api, repo, "rattle-lane.yml", lookup, event, branch)
            ci_run = latest_run(api, repo, "ci.yml", lookup, event, branch)
            if runs_are_green(api, repo, lane_run, ci_run):
                break
        except (urllib.error.URLError, TimeoutError, OSError, json.JSONDecodeError) as error:
            raise SystemExit(f"the results of this commit cannot be read: {error}") from None
        sleep(60)
    else:
        raise SystemExit("the lane or the job cargo test of ci.yml is missing on this commit")
    return lane_run, ci_run


def same_run(before, after, outcome=False):
    if after is None:
        return False
    if after["id"] != before["id"] or after.get("run_attempt") != before.get("run_attempt"):
        return False
    if outcome and (
        after.get("status") != before.get("status")
        or after.get("conclusion") != before.get("conclusion")
    ):
        return False
    return True


def require_same_runs(api, repo, lookup, event, branch, lane, ci, after_records):
    again_lane = latest_run(api, repo, "rattle-lane.yml", lookup, event, branch)
    again_ci = latest_run(api, repo, "ci.yml", lookup, event, branch)
    same = same_run(lane, again_lane, after_records) and same_run(ci, again_ci, after_records)
    if not same:
        if after_records:
            raise SystemExit("the latest runs changed after the records were read")
        raise SystemExit("the latest runs changed while the release waited")


def lookup_for(environment):
    if environment["GITHUB_EVENT_NAME"] == "pull_request":
        lookup, event, branch = environment["PR_HEAD"], "pull_request", environment["PR_BRANCH"]
    else:
        lookup, event, branch = environment["GITHUB_SHA"], "push", "main"
    if not lookup or not branch:
        raise SystemExit("there is no commit to look up")
    return lookup, event, branch


def read_records(folder, lane_run, ci_run, commit, repo, event):
    lane = read_record(folder + "/lane/rattle-lane.txt", LANE_KEYS)
    cargo = read_record(folder + "/cargo/cargo-test.txt", CARGO_KEYS)
    check_record(lane, lane_run, "rattle-lane.yml", commit, repo, event)
    check_record(cargo, ci_run, "ci.yml", commit, repo, event)
    return lane


def release_ready(environment, commit, api, fetch, clock, sleep):
    repo = environment["GITHUB_REPOSITORY"]
    lookup, event, branch = lookup_for(environment)
    lane, ci = wait_for_runs(api, repo, lookup, event, branch, clock, sleep)
    require_same_runs(api, repo, lookup, event, branch, lane, ci, False)
    one_artifact(api, repo, lane, "rattle-lane")
    one_artifact(api, repo, ci, "cargo-test")
    folder = os.path.join(environment["RUNNER_TEMP"], "records")
    os.makedirs(folder, exist_ok=True)
    fetch(lane["id"], "rattle-lane", folder + "/lane")
    fetch(ci["id"], "cargo-test", folder + "/cargo")
    require_same_runs(api, repo, lookup, event, branch, lane, ci, True)
    record = read_records(folder, lane, ci, commit, repo, event)
    if re.fullmatch(r"[0-9a-f]{64}", record["rust"]) is None:
        raise SystemExit("the digest of stable Rust is not 64 hex digits")
    with open(environment["GITHUB_OUTPUT"], "a", encoding="utf-8") as out:
        out.write(f"commit={commit}\n")
        out.write(f"rust={record['rust']}\n")
    print(f"{commit}: stable Rust {record['rust']}")


def main():
    environment = os.environ
    repo = environment["GITHUB_REPOSITORY"]
    token = environment["GH_TOKEN"]
    commit = subprocess.check_output(["git", "rev-parse", "HEAD"], text=True).strip()

    def api(path):
        return github_api(path, repo, token)

    release_ready(environment, commit, api, fetch_record, time.time, time.sleep)


if __name__ == "__main__":
    main()
