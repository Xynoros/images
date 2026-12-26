#!/usr/bin/env python3
"""What one request for the list of resources takes of a running Archivist.

    listing.py --archivist PROGRAM --log RESOURCESxEVENTS ... --work DIRECTORY --runs N

The request comes over the bus, as a client's does, from the stand-in for the
gateway. Its time is from the frame that is sent to the reply that arrives.
"""

import argparse
import json
import shutil
import statistics
import subprocess
import time
from pathlib import Path

import measure

LIST = "browse:resources-requested"
ONE = "browse:resource-requested"


def memory(process, what):
    status = Path(f"/proc/{process}/status").read_text()
    return next(int(line.split()[1]) // 1024 for line in status.splitlines() if line.startswith(what))


def asked(process, requests):
    """Send `requests`, each after so many seconds, and say what each took, and the memory all of them did."""
    time.sleep(2)
    before = memory(process, "VmRSS")
    Path(f"/proc/{process}/clear_refs").write_text("5")
    sent, took = {}, {}
    for number, (after, channel, payload) in enumerate(requests):
        time.sleep(after)
        correlation = f"{time.monotonic_ns()}-{number}"
        sent[correlation] = (number, time.monotonic())
        measure.StandIn.ask(channel, payload, correlation)
    while len(took) < len(requests):
        at, reply, size = measure.StandIn.replies.get(timeout=600)
        if reply["correlationId"] in sent:
            number, since = sent[reply["correlationId"]]
            if not reply["channel"].endswith("-result"):
                raise SystemExit(f"It was refused: {json.dumps(reply)[:500]}")
            took[number] = {"channel": reply["channel"], "seconds": round(at - since, 3), "bytes": size, "reply": reply["payload"]}
    return {"MB before": before, "MB at most": memory(process, "VmHWM"), "took": [took[number] for number in range(len(requests))]}


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--archivist", required=True)
    parser.add_argument("--log", action="append", required=True, metavar="RESOURCESxEVENTS")
    parser.add_argument("--work", type=Path, required=True)
    parser.add_argument("--runs", type=int, default=3)
    parser.add_argument("--port", type=int, default=24103)
    args = parser.parse_args()
    gateway = measure.stand_in()

    def kinds(resources, resource):
        first = (0, LIST, {"limit": 50})
        return {
            "the list, its first 50": [first],
            "the list, 50 from its middle": [(0, LIST, {"limit": 50, "offset": resources // 2})],
            "the list, twice at once": [first] * 2,
            "the list, five times at once": [first] * 5,
            "the list, and 0.1 s later one resource": [first, (0.1, ONE, {"resourceId": resource})],
            "one resource alone": [(0, ONE, {"resourceId": resource})],
        }

    rows = ["| Resources | Asked | Seconds until each reply | MB before | MB at most |", "|---:|---|---|---:|---:|"]
    for log in args.log:
        resources, events = (int(part) for part in log.split("x"))
        work = args.work / f"listing-{log}"
        shutil.rmtree(work, ignore_errors=True)
        root, state = work / "kb", work / "state"
        measure.make_log(root, resources, events)

        def while_healthy():
            process = subprocess.run(["pgrep", "-f", f"^{args.archivist} --config"], check=True, capture_output=True, text=True).stdout.split()[0]
            resource = next((root / "documents").glob("*/*.txt")).stem
            for name, requests in kinds(resources, resource).items():
                runs = [asked(process, requests) for _ in range(args.runs)]
                for run in runs:
                    for took in run["took"]:
                        reply = took.pop("reply")
                        if took["channel"] == "browse:resources-result":
                            found = reply["response"]
                            took["listed"], took["of"] = len(found["resources"]), found["total"]
                            if took["of"] != resources:
                                raise SystemExit(f"The list is of {took['of']} resources, not {resources}")
                    print(json.dumps({"log": log, "asked": name, **run}), flush=True)
                each = [statistics.median(run["took"][number]["seconds"] for run in runs) for number in range(len(requests))]
                rows.append(
                    f"| {resources:,} | {name} | {', '.join(f'{seconds:.2f}' for seconds in each)} "
                    f"| {statistics.median(run['MB before'] for run in runs):,.0f} | {max(run['MB at most'] for run in runs):,} |"
                )

        measure.start(args.archivist, work, root, state, args.port, gateway, while_healthy=while_healthy)
        shutil.rmtree(work, ignore_errors=True)
    print("\n".join(rows))


if __name__ == "__main__":
    main()
