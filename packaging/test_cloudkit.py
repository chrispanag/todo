"""Offline checks for the macOS profile and shared signing template."""

import datetime
import unittest

import cloudkit


class SigningTests(unittest.TestCase):
    def setUp(self):
        self.config = {
            "TODOS_CLOUDKIT": "Development",
            "TODOS_CLOUDKIT_TEAM": "TESTTEAM01",
            "TODOS_BUNDLE_ID": "com.example.todos",
            "TODOS_CONTAINER": "iCloud.com.example.todos",
        }
        self.profile = {
            "ApplicationIdentifierPrefix": ["TESTPREFIX"],
            "ExpirationDate": datetime.datetime(2099, 1, 1),
            "Entitlements": {
                cloudkit.APP: "TESTPREFIX.com.example.todos",
                cloudkit.TEAM: "TESTTEAM01",
                cloudkit.ENV: ["Development", "Production"],
                cloudkit.APS: "development",
                cloudkit.SERVICES: ["CloudKit"],
                cloudkit.CONTAINERS: ["iCloud.com.example.todos", "iCloud.com.example.other"],
                "com.apple.security.get-task-allow": True,
            },
        }

    def test_only_requested_claims_are_signed(self):
        for mode in ("Development", "Production"):
            self.config["TODOS_CLOUDKIT"] = mode
            self.profile["Entitlements"][cloudkit.APS] = mode.lower()
            claims = cloudkit.validate(self.config, self.profile)
            self.assertEqual(claims, {
                cloudkit.APP: "TESTPREFIX.com.example.todos",
                cloudkit.TEAM: "TESTTEAM01",
                cloudkit.ENV: mode,
                cloudkit.APS: mode.lower(),
                cloudkit.SERVICES: ["CloudKit"],
                cloudkit.CONTAINERS: ["iCloud.com.example.todos"],
            })

    def test_wrong_team_identifier_service_environment_or_container(self):
        for key, wrong in [
            (cloudkit.TEAM, "OTHERTEAM1"),
            (cloudkit.APP, "TESTPREFIX.com.example.other"),
            (cloudkit.SERVICES, ["CloudDocuments"]),
            (cloudkit.ENV, "Production"),
            (cloudkit.APS, "production"),
            (cloudkit.CONTAINERS, ["iCloud.com.example.other"]),
        ]:
            with self.subTest(key=key):
                profile = dict(self.profile)
                profile["Entitlements"] = {**profile["Entitlements"], key: wrong}
                with self.assertRaises(ValueError):
                    cloudkit.validate(self.config, profile)

    def test_expired_profile(self):
        self.profile["ExpirationDate"] = datetime.datetime(2000, 1, 1)
        with self.assertRaisesRegex(ValueError, "expired"):
            cloudkit.validate(self.config, self.profile)


if __name__ == "__main__":
    unittest.main()
