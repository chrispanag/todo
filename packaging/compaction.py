"""Exercise a disposable CloudKit history with three clients on one or three Macs."""

import argparse
import subprocess
import sys
import uuid

import live


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--role", choices=["all", "writer", "observer", "offline"], default="all")
    parser.add_argument("--run", type=uuid.UUID, help="Writer's run UUID, only for observer and offline")
    args = parser.parse_args()
    if (args.role in ("observer", "offline")) != bool(args.run):
        parser.error("--run is required for observer and offline, forbidden for writer and all")
    live.run("storage::tests::sync::development::live_compaction", {
        "TODOS_COMPACTION_ROLE": args.role,
        "TODOS_COMPACTION_JOIN": str(args.run or ""),
    })


if __name__ == "__main__":
    try:
        main()
    except (ValueError, OSError, subprocess.CalledProcessError) as error:
        sys.exit(f"CloudKit compaction test failed. {error}")
