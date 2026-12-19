"""Build and run one ignored library test in its own Development-signed Mac app."""

import json
import os
import pathlib
import plistlib
import shutil
import subprocess
import sys
import tempfile

import cloudkit


def test_binary(command):
    output = subprocess.check_output(command, cwd=cloudkit.ROOT.parent, text=True)
    (binary,) = [
        item["executable"] for item in map(json.loads, output.splitlines())
        if item["reason"] == "compiler-artifact" and item["profile"]["test"] and item["executable"]
    ]
    return binary


def run(test_name, env):
    if cloudkit.settings()["TODOS_CLOUDKIT"] != "Development":
        raise ValueError("Live tests require TODOS_CLOUDKIT = Development")
    root = cloudkit.ROOT
    signing = [sys.executable, str(root / "cloudkit.py")]
    # Fail before the build if there is no suitable provisioning profile.
    if subprocess.check_output(signing, text=True).strip() != "Development":
        raise ValueError("Expected a Mac Development provisioning profile")
    executable = test_binary([
        "cargo", "test", "--locked", "--lib", "--no-run", "--message-format=json-render-diagnostics",
    ])
    with tempfile.TemporaryDirectory() as folder:
        app = pathlib.Path(folder) / "TodosTests.app"
        contents = app / "Contents"
        binary = contents / "MacOS" / "todolist"
        binary.parent.mkdir(parents=True)
        shutil.copy2(executable, binary)
        info = plistlib.loads((root / "Info.plist").read_bytes())
        info.update(CFBundleName="TodosTests", CFBundleVersion="1", CFBundleShortVersionString="1.0")
        (contents / "Info.plist").write_bytes(plistlib.dumps(info))
        subprocess.run([*signing, app], check=True)
        subprocess.run(["codesign", "--verify", "--strict", app], check=True)
        command = [binary, "--ignored", "--exact", test_name]
        listing = subprocess.check_output([*command, "--list"], text=True)
        if f"{test_name}: test" not in listing.splitlines():
            raise ValueError(f"No ignored test named {test_name}")
        subprocess.run([*command, "--nocapture"], env={**os.environ, **env}, check=True)
