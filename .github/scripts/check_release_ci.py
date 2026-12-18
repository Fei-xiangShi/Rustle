import json
import os
import subprocess
import time
from urllib.parse import urlencode


REQUIRED = {"rust-linux", "rust-windows", "rust-macos"}


def api(path):
    return json.loads(subprocess.check_output(["gh", "api", f"repos/{{owner}}/{{repo}}/{path}"], timeout=45))


def check(repository, sha):
    query = urlencode({"branch": "main", "event": "push", "head_sha": sha, "per_page": 100})
    runs = api(f"actions/workflows/rust-ci.yml/runs?{query}")["workflow_runs"]
    matching = [run for run in runs if run["head_sha"] == sha and run["head_branch"] == "main"
                and run["event"] == "push" and run["head_repository"]["full_name"] == repository]
    if not matching:
        return None
    run = max(matching, key=lambda item: item["id"])
    if run["status"] != "completed":
        return None
    if run["conclusion"] != "success":
        raise SystemExit(f"Rust CI {run['html_url']}: {run['conclusion']}")
    jobs = api(f"actions/runs/{run['id']}/jobs?filter=latest&per_page=100")["jobs"]
    passed = {job["name"] for job in jobs if job["conclusion"] == "success"}
    if REQUIRED - passed:
        raise SystemExit(f"Missing successful jobs: {sorted(REQUIRED - passed)}")
    return run["html_url"]


def main():
    sha = os.environ["GITHUB_SHA"]
    deadline = time.monotonic() + 900
    while time.monotonic() < deadline:
        result = check(os.environ["GITHUB_REPOSITORY"], sha)
        if result:
            with open(os.environ["GITHUB_STEP_SUMMARY"], "a", encoding="utf-8") as summary:
                print(f"[Rust CI]({result}) passed for `{sha}`", file=summary)
            return
        print(f"Waiting for main push CI for {sha}", flush=True)
        time.sleep(20)
    raise SystemExit(f"Timed out waiting for Rust CI for {sha}")


if __name__ == "__main__":
    main()
