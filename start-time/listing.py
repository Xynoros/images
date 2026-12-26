#!/usr/bin/env python3
"""What the lists take of a running Archivist: that of the resources, and that of a directory's files.

    listing.py --archivist NAME=PROGRAM ... --log RESOURCESxEVENTS ... --work DIRECTORY --runs N [--together]

A request comes over the bus, as a client's does, from the stand-in for the
gateway. Its time is from the frame that is sent to the reply that arrives.
With --together every file is in one directory. Last, each Archivist is started
without a rebuild.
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
FILES = "browse:directory-requested"
ONE = "browse:resource-requested"


def memory(process, what):
    status = Path(f"/proc/{process}/status").read_text()
    return next(int(line.split()[1]) // 1024 for line in status.splitlines() if line.startswith(what))


def process_of(program):
    return subprocess.run(["pgrep", "-f", f"^{program} --config"], check=True, capture_output=True, text=True).stdout.split()[0]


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
            took[number] = {"channel": reply["channel"], "seconds": round(at - since, 4), "bytes": size, "reply": reply["payload"]}
    return {"MB before": before, "MB at most": memory(process, "VmHWM"), "took": [took[number] for number in range(len(requests))]}


def checked(took, resources, files):
    """What a reply holds, once it is sure that nothing is missing from it."""
    reply = took.pop("reply")
    if took["channel"] == "browse:resources-result":
        found = reply["response"]
        took["listed"], took["of"] = len(found["resources"]), found["total"]
        if took["of"] != resources:
            raise SystemExit(f"The list is of {took['of']} resources, not {resources}")
        if found["resources"]:
            took["bytes of a description"] = round(statistics.mean(len(json.dumps(one, separators=(",", ":"))) for one in found["resources"]))
    elif took["channel"] == "browse:directory-result":
        entries = reply["response"]["entries"]
        took["tracked"] = sum(entry.get("tracked", False) for entry in entries)
        if took["tracked"] != files:
            raise SystemExit(f"{took['tracked']} files are tracked, not {files}")


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--archivist", action="append", required=True, metavar="NAME=PROGRAM")
    parser.add_argument("--log", action="append", required=True, metavar="RESOURCESxEVENTS")
    parser.add_argument("--work", type=Path, required=True)
    parser.add_argument("--runs", type=int, default=3)
    parser.add_argument("--port", type=int, default=24103)
    parser.add_argument("--together", action="store_true")
    args = parser.parse_args()
    measure.TOGETHER = args.together
    programs = dict(named.split("=", 1) for named in args.archivist)
    gateway = measure.stand_in()

    def kinds(resources, resource, directory, files):
        first = (0, LIST, {"limit": 50})
        folder = (0, FILES, {"path": directory})
        one = (0.1, ONE, {"resourceId": resource})
        return {
            "the list, its first 50": [first],
            "the list, 50 from its middle": [(0, LIST, {"limit": 50, "offset": resources // 2})],
            "the list, the first 50 not archived": [(0, LIST, {"limit": 50, "archived": False})],
            "the list, 1,000 of it": [(0, LIST, {"limit": 1000})],
            "the list, twice at once": [first] * 2,
            "the list, five times at once": [first] * 5,
            "the list, and 0.1 s later one resource": [first, one],
            f"a directory of {files:,} files": [folder],
            f"a directory of {files:,} files, and 0.1 s later one resource": [folder, one],
            "one resource alone": [(0, *one[1:])],
        }

    rows = ["| Resources of events | Asked | Archivist | Seconds until each reply | MB before | MB at most |", "|---:|---|---|---|---:|---:|"]
    starts = ["| Resources of events | A start without a rebuild | Archivist | Healthy after, s | MB then |", "|---:|---|---|---:|---:|"]
    for log in args.log:
        resources, events = (int(part) for part in log.split("x"))
        of = f"{resources:,} of {events:,}"
        work = args.work / f"listing-{log}"
        shutil.rmtree(work, ignore_errors=True)
        root = work / "kb"
        measure.make_log(root, resources, events)
        resource = next((root / "documents").glob("*/*.txt"))
        directory, files = resource.parent, len(list(resource.parent.iterdir()))
        told = {}

        for name, program in programs.items():
            state = work / f"state-{name}"

            def while_healthy():
                process = process_of(program)
                for what, requests in kinds(resources, resource.stem, str(directory.relative_to(root)), files).items():
                    runs = [asked(process, requests) for _ in range(args.runs)]
                    for run in runs:
                        for took in run["took"]:
                            checked(took, resources, files)
                        print(json.dumps({"log": log, "archivist": name, "asked": what, **run}), flush=True)
                    each = [statistics.median(run["took"][number]["seconds"] for run in runs) for number in range(len(requests))]
                    told.setdefault(what, []).append(
                        f"| {of} | {what} | {name} | {', '.join(f'{seconds:.3f}' for seconds in each)} "
                        f"| {statistics.median(run['MB before'] for run in runs):,.0f} | {max(run['MB at most'] for run in runs):,} |"
                    )

            measure.start(program, work, root, state, args.port, gateway, while_healthy=while_healthy)
        for what in told.values():
            rows.extend(what)

        for kind, before in (("files in the system's memory", measure.settle), ("nothing in the system's memory", measure.forget)):
            for name, program in programs.items():
                took, held = [], []
                for _ in range(args.runs):
                    before()
                    healthy, _, _ = measure.start(
                        program, work, root, work / f"state-{name}", args.port, gateway,
                        while_healthy=lambda: held.append(memory(process_of(program), "VmRSS")), skip_rebuild=True,
                    )
                    took.append(healthy)
                print(json.dumps({"log": log, "archivist": name, "without a rebuild": kind, "healthy": took, "MB": held}), flush=True)
                starts.append(f"| {of} | {kind} | {name} | {statistics.median(took):.2f} | {statistics.median(held):,.0f} |")
        shutil.rmtree(work, ignore_errors=True)
    print("\n".join([*rows, "", *starts]))


if __name__ == "__main__":
    main()
