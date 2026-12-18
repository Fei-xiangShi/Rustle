import unittest
from unittest.mock import patch

import check_release_ci as gate
from stable_release import select_release, verify_manifest


class ReleaseGate(unittest.TestCase):
    def setUp(self):
        self.run_info = {
            "id": 1, "html_url": "run-1", "head_sha": "current", "head_branch": "main",
            "event": "push", "head_repository": {"full_name": "owner/project"},
            "status": "completed", "conclusion": "success",
        }
        self.jobs = [{"name": name, "conclusion": "success"} for name in sorted(gate.REQUIRED)]

    def check(self, *runs):
        with patch.object(gate, "api", side_effect=[{"workflow_runs": runs}, {"jobs": self.jobs}]):
            return gate.check("owner/project", "current")

    def test_exact_trusted_commit(self):
        self.assertEqual(self.check(self.run_info), "run-1")

    def test_unrelated_runs_do_not_count(self):
        self.assertIsNone(self.check())
        for changes in [{"event": "pull_request"}, {"head_sha": "other"}, {"head_branch": "topic"},
                        {"head_repository": {"full_name": "fork/project"}}]:
            with self.subTest(changes=changes):
                self.assertIsNone(self.check(self.run_info | changes))

    def test_newer_pending_run_takes_precedence(self):
        newer = self.run_info | {"id": 2, "status": "in_progress", "conclusion": None}
        self.assertIsNone(self.check(newer, self.run_info))

    def test_unsuccessful_run_blocks(self):
        for conclusion in ["cancelled", "failure", "skipped", "timed_out"]:
            with self.subTest(conclusion=conclusion), self.assertRaises(SystemExit):
                self.check(self.run_info, self.run_info | {"id": 2, "conclusion": conclusion})

    def test_missing_or_skipped_platform_blocks(self):
        self.jobs[0]["conclusion"] = "skipped"
        with self.assertRaises(SystemExit):
            self.check(self.run_info)
        self.jobs.pop(0)
        with self.assertRaises(SystemExit):
            self.check(self.run_info)


class Distribution(unittest.TestCase):
    def test_stable_versions_are_compared_numerically(self):
        current = {"tag_name": "v0.5.10", "draft": False, "prerelease": False}
        older = current | {"tag_name": "v0.5.9"}
        releases = [[older, current | {"tag_name": "v0.6.0", "draft": True}],
                    [current, current | {"tag_name": "v0.7.0", "prerelease": True}]]
        self.assertEqual(select_release("v0.5.10", releases), current)
        for tag in ["v0.5.9", "v0.6.0", "v0.7.0", "v0.6.0-rc1", "v0.5.10\n", "main"]:
            with self.subTest(tag=tag), self.assertRaises(SystemExit):
                select_release(tag, releases)

    def test_asset_matches_manifest_exactly_once(self):
        artifact = {"name": "binary", "sha256": "digest"}
        manifest = {"schema_version": 1, "package": "rustle", "tag": "v1.0.0", "version": "1.0.0",
                    "channel": "stable", "artifacts": [artifact]}
        verify_manifest(manifest, "v1.0.0", "binary", "digest")
        for changes in [{"tag": "v1.0.1"}, {"channel": "preview"}, {"artifacts": []},
                        {"artifacts": [artifact, artifact]}, {"artifacts": [artifact | {"sha256": "wrong"}]}]:
            with self.subTest(changes=changes), self.assertRaises(SystemExit):
                verify_manifest(manifest | changes, "v1.0.0", "binary", "digest")
