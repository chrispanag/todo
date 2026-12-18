"""Read the shared build settings and sign the macOS CloudKit bundle."""

import datetime
import hashlib
import os
import pathlib
import plistlib
import re
import shutil
import subprocess
import sys
import tempfile

ROOT = pathlib.Path(__file__).resolve().parent
ENV = "com.apple.developer.icloud-container-environment"
CONTAINERS = "com.apple.developer.icloud-container-identifiers"
SERVICES = "com.apple.developer.icloud-services"
TEAM = "com.apple.developer.team-identifier"
APP = "com.apple.application-identifier"
APS = "com.apple.developer.aps-environment"


def settings():
    values = {}
    for filename in ["CloudKit.xcconfig", "CloudKit.local.xcconfig"]:
        path = ROOT / filename
        if not path.exists() and filename == "CloudKit.local.xcconfig":
            continue
        for line in path.read_text().splitlines():
            line = line.partition("//")[0].strip()
            if not line:
                continue
            key, separator, value = line.partition("=")
            key, value = key.strip(), value.strip()
            if not separator or not re.fullmatch(r"TODOS_[A-Z_]+", key) or not re.fullmatch(r"[a-zA-Z0-9.-]*", value):
                raise ValueError(f"Expected a plain KEY = value setting in {filename}")
            values[key] = value
    return {key: os.getenv(key, value) for key, value in values.items()}


def validate(config, profile):
    team, identifier = config["TODOS_CLOUDKIT_TEAM"], config["TODOS_BUNDLE_ID"]
    container, mode = config["TODOS_CONTAINER"], config["TODOS_CLOUDKIT"]
    ent = profile["Entitlements"]
    if mode not in ("Development", "Production") or not team or not re.fullmatch(r"iCloud\.[a-zA-Z0-9.-]+", container):
        raise ValueError("Set the CloudKit environment, team and iCloud container")
    if profile["ExpirationDate"] <= datetime.datetime.now(datetime.timezone.utc).replace(tzinfo=None):
        raise ValueError("The Mac provisioning profile has expired")
    if ent.get(TEAM) != team or not any(
        ent.get(APP) == f"{prefix}.{identifier}" for prefix in profile["ApplicationIdentifierPrefix"]
    ):
        raise ValueError("The Mac provisioning profile does not match the team and bundle ID")
    environments = ent.get(ENV, [])
    if isinstance(environments, str):
        environments = [environments]
    services = ent.get(SERVICES, [])
    if (mode not in environments or container not in ent.get(CONTAINERS, [])
            or not ("CloudKit" in services or "*" in services)):
        raise ValueError("The Mac profile does not authorize this CloudKit container and environment")
    if ent.get(APS) != mode.lower():
        raise ValueError("Regenerate the Mac profile with Push Notifications for this environment")
    template = (ROOT / "CloudKit.entitlements").read_text()
    for key in ["TODOS_CONTAINER", "TODOS_CLOUDKIT"]:
        template = template.replace(f"$({key})", config[key])
    claims = plistlib.loads(template.encode())
    # macOS uses the prefixed spelling of the iOS push entitlement.
    del claims["aps-environment"]
    claims[APS] = ent[APS]
    claims.update({APP: ent[APP], TEAM: team})
    return claims


def signing(config):
    path = os.getenv("TODOS_MAC_PROFILE")
    if not path or not pathlib.Path(path).is_file():
        raise ValueError("Set TODOS_MAC_PROFILE to the Mac .provisionprofile file")
    profile = plistlib.loads(subprocess.check_output(["security", "cms", "-D", "-i", path]))
    claims = validate(config, profile)
    # codesign accepts the certificate fingerprint as an unambiguous identity.
    installed = subprocess.check_output(["security", "find-identity", "-v", "-p", "codesigning"], text=True)
    for certificate in profile["DeveloperCertificates"]:
        fingerprint = hashlib.sha1(certificate).hexdigest().upper()
        if fingerprint in installed:
            return path, claims, fingerprint
    raise ValueError("No installed signing identity matches the Mac provisioning profile")


def main():
    config = settings()
    mode = config["TODOS_CLOUDKIT"]
    if mode == "Off":
        print(mode)
        return
    if mode not in ("Development", "Production"):
        raise ValueError("TODOS_CLOUDKIT must be Off, Development or Production")
    profile, claims, identity = signing(config)
    if len(sys.argv) == 1:
        print(mode)
        return
    app = pathlib.Path(sys.argv[1])
    contents = app / "Contents"
    info = contents / "Info.plist"
    metadata = plistlib.loads(info.read_bytes())
    metadata.update(CFBundleIdentifier=config["TODOS_BUNDLE_ID"],
                    TodosCloudKitEnvironment=mode, TodosCloudKitContainer=config["TODOS_CONTAINER"])
    info.write_bytes(plistlib.dumps(metadata))
    shutil.copyfile(profile, contents / "embedded.provisionprofile")
    with tempfile.TemporaryDirectory() as folder:
        entitlements = pathlib.Path(folder) / "Todos.entitlements"
        entitlements.write_bytes(plistlib.dumps(claims))
        subprocess.run(["codesign", "--force", "--sign", identity, "--entitlements", entitlements, app], check=True)
    actual = plistlib.loads(subprocess.check_output(["codesign", "-d", "--entitlements", "-", "--xml", app]))
    if any(actual.get(key) != value for key, value in claims.items()):
        raise ValueError("Signed Mac app has unexpected CloudKit entitlements")


if __name__ == "__main__":
    try:
        main()
    except (ValueError, KeyError, OSError, subprocess.CalledProcessError) as error:
        sys.exit(f"CloudKit signing failed. {error}")
