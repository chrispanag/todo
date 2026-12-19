"""Offline checks for live-test selection. No signing or network access."""

import contextlib
import io
import sys
import unittest
from unittest.mock import patch
import uuid

import compaction
import live


class LiveTestSafety(unittest.TestCase):
    def test_requires_development_before_any_build_or_signing(self):
        for mode in ("Off", "Production"):
            with self.subTest(mode=mode), patch.object(live.cloudkit, "settings", return_value={"TODOS_CLOUDKIT": mode}), \
                    patch.object(live.subprocess, "check_output") as commands:
                with self.assertRaisesRegex(ValueError, "Development"):
                    live.run("ignored", {})
                commands.assert_not_called()

    def test_only_peers_can_specify_a_run_uuid(self):
        with patch.object(live, "run") as run:
            for role in ["writer", "all", "observer", "offline"]:
                arguments = ["compaction.py", "--role", role]
                if role in ("writer", "all"):
                    arguments.extend(["--run", str(uuid.uuid4())])
                with patch.object(sys, "argv", arguments), contextlib.redirect_stderr(io.StringIO()):
                    with self.assertRaises(SystemExit) as invalid:
                        compaction.main()
                    self.assertEqual(invalid.exception.code, 2)
            run.assert_not_called()

    def test_default_run_uses_the_ignored_three_client_scenario(self):
        with patch.object(live, "run") as run, patch.object(sys, "argv", ["compaction.py"]):
            compaction.main()
            run.assert_called_once_with("storage::tests::sync::development::live_compaction", {
                "TODOS_COMPACTION_ROLE": "all",
                "TODOS_COMPACTION_JOIN": "",
            })


if __name__ == "__main__":
    unittest.main()
