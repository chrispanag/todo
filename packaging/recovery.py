"""Test a restored checkpoint on an iOS simulator or with live CloudKit on Mac."""

import argparse
import pathlib
import plistlib
import subprocess
import sys
import tempfile
import uuid

import live


def simulator(device):
    # simctl spawn runs a test executable without installing over the app.
    # Give it its own simulated application ID using Xcode's linker sections.
    with tempfile.TemporaryDirectory() as folder:
        identity = pathlib.Path(folder) / "Recovery.xcent"
        der = identity.with_suffix(".xcent.der")
        identity.write_bytes(plistlib.dumps({
            "application-identifier": f"TESTTODOS1.local.todolist.recovery.{uuid.uuid4().hex}",
        }))
        subprocess.run(["derq", "query", "-f", "xml", "-i", identity, "-o", der, "--raw"], check=True)
        binary = live.test_binary([
            "cargo", "rustc", "--locked", "--profile", "test", "--lib", "--features", "ios",
            "--target", "aarch64-apple-ios-sim", "--message-format=json-render-diagnostics", "--",
            "-C", f"link-arg=-Wl,-sectcreate,__TEXT,__entitlements,{identity}",
            "-C", f"link-arg=-Wl,-sectcreate,__TEXT,__ents_der,{der}",
        ])
        subprocess.run([
            "xcrun", "simctl", "spawn", device, binary,
            "storage::tests::sync::replacement", "cloudkit::manual::tests::delivery_",
            "pairing::keychain::delivery_probe_", "--include-ignored", "--nocapture",
            "--test-threads=1",
        ], check=True)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--simulator", metavar="UDID", help="Booted iOS simulator, offline test transport")
    args = parser.parse_args()
    try:
        if args.simulator:
            simulator(args.simulator)
        else:
            live.run("cloudkit::development::replacement_device", {})
    except (ValueError, OSError, subprocess.CalledProcessError) as error:
        sys.exit(f"Recovery test failed. {error}")
