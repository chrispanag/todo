"""Mac companion for a disposable iOS exchange and a separate missed-push test."""

import argparse
import os
import pathlib
import re
import subprocess
import sys
import uuid

import live


def verify_mac(lines, run, poll):
    """Only the pass which actually downloads the phone's deletion counts."""
    zone = f"zone=TodosDelivery-{str(run).upper()}"
    registered = subscribed = received = False
    for line in lines:
        line = line.strip()
        if line == f"DELIVERY_REGISTERED {zone}":
            registered = True
        if line == f"DELIVERY_SUBSCRIBED {zone}":
            subscribed = True
        if line == f"DELIVERY_RECEIVED {zone} unfocused=true":
            received = registered and subscribed
        if not line.startswith(f"DELIVERY_SYNC {zone} "):
            continue
        match = re.fullmatch(
            rf"DELIVERY_SYNC {zone} trigger=([a-z-]+) before=1 after=2 accepted=0 early_ms=(\d+)",
            line,
        )
        if match:
            trigger, early = match.groups()
            if poll and trigger == "poll" and int(early) == 0:
                return line
            if not poll and received and trigger == "unfocused-push" and int(early) > 0:
                return line
            raise ValueError(f"Unexpected cause for the deletion download. {line}")
        # A notification can arrive during an earlier, unchanged pass.
        # Only the worker which consumed it can log unfocused-push.
    raise ValueError("No matching Mac download of the iPhone deletion yet")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("command", choices=["enroll", "write", "check", "cleanup", "poll"])
    parser.add_argument("--log", type=pathlib.Path, help="Mac stderr for check")
    parser.add_argument("--expect-poll", action="store_true", help="Require a fallback download")
    args = parser.parse_args()
    if args.command == "check" and not args.log:
        parser.error("check requires --log with the Mac app's stderr")
    if args.command != "check" and (args.log or args.expect_poll):
        parser.error("--log and --expect-poll apply only to check")
    if "TODOLIST_DATA_DIR" in os.environ:
        parser.error("Unset TODOLIST_DATA_DIR for delivery tests")
    if args.command == "poll":
        live.run("cloudkit::manual::delivery::missed_push", {})
        return
    if not os.getenv("TODOS_EXCHANGE_ID"):
        parser.error("Set TODOS_EXCHANGE_ID to a new UUID for this run")
    run = uuid.UUID(os.environ["TODOS_EXCHANGE_ID"])
    if args.command == "check":
        with args.log.open() as log:
            print(verify_mac(log, run, args.expect_poll))
    live.run("cloudkit::manual::delivery::exchange", {
        "TODOS_EXCHANGE_ID": str(run).upper(),
        "TODOS_DELIVERY_COMMAND": args.command,
    })


if __name__ == "__main__":
    try:
        main()
    except (ValueError, OSError, subprocess.CalledProcessError) as error:
        sys.exit(f"Delivery test failed. {error}")
