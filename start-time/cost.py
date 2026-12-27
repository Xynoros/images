#!/usr/bin/env python3
"""What requests and uploads take of one Archivist with several settings of its allocator.

    cost.py --archivist NAME=PROGRAM[@SETTING] ... --work DIRECTORY [--runs N]

Each run is a new process on a copy of the same knowledge base, and the
settings take turns. Beside the time each request takes from outside, the
processor time the Archivist itself had for it is told, and how often the
system gave it a page.
"""

import argparse
import json
import os
import shutil
import statistics
import time
from pathlib import Path

import long
import measure
import requests_made as made
from memory import SETTING

LONG = "a-long-one"
SHORT = 1_000


def main():
    asked = argparse.ArgumentParser()
    asked.add_argument("--archivist", action="append", required=True)
    asked.add_argument("--work", type=Path, required=True)
    asked.add_argument("--runs", type=int, default=5)
    asked.add_argument("--port", type=int, default=24103)
    args = asked.parse_args()
    builds = [named.split("=", 1) for named in args.archivist]
    gateway = measure.stand_in()
    shutil.rmtree(args.work, ignore_errors=True)
    template = args.work / "template"
    template.mkdir(parents=True)
    token = made.service_token(args.work, gateway)
    service = {"authorization": f"Bearer {token}"}
    measure.make_log(template / "kb", SHORT, 51)
    short = sorted(path.name for path in (template / "kb" / ".xynolog" / "events").glob("*/*/*"))

    def begin():
        made.at_once(1, 1, args.port, lambda connection, _: made.upload(connection, token, "A long one", LONG))
        made.assigned(made.resource_of(LONG), long.JOB)
        for resource in short[:20]:
            made.assigned(resource, long.JOB)

    measure.start(builds[0][1].partition("@")[0], template, template / "kb", template / "state", args.port, gateway, while_healthy=begin)
    large = made.resource_of(LONG)
    long.lengthened(template / "kb", large, 50_000)

    def got(path):
        return lambda connection, number: made.answered(connection, "GET", path(number), None, service)

    def uploaded(what, size):
        return lambda connection, number: made.upload(connection, token, f"Upload {number}", f"{what}-{number}", size)

    def committed(what, resources):
        return lambda _, number: made.batch(resources[number % len(resources)], long.JOB, [f"{what}-{number}"])

    # What is asked, by how many at once, and how often.
    kinds = {
        "an upload of 2 KB": (1, 600, uploaded("small", 2_000)),
        "an upload of 2 KB, 8 at once": (8, 1_600, uploaded("small-8", 2_000)),
        "an upload of 5 MB": (1, 60, uploaded("large", 5_000_000)),
        "an upload of 5 MB, 4 at once": (4, 120, uploaded("large-4", 5_000_000)),
        "50 annotations": (1, 2_000, got(lambda number: f"/resources/{short[number % SHORT]}/annotations")),
        "50 annotations, 8 at once": (8, 4_000, got(lambda number: f"/resources/{short[number % SHORT]}/annotations")),
        "51 events": (1, 2_000, got(lambda number: f"/events/resources/{short[number % SHORT]}?fromSequence=1")),
        "51 events, 8 at once": (8, 4_000, got(lambda number: f"/events/resources/{short[number % SHORT]}?fromSequence=1")),
        "one annotation added to 50": (1, 400, committed("added", short[:20])),
        "50,000 annotations": (1, 10, got(lambda _: f"/resources/{large}/annotations")),
        "one annotation added to 50,000": (1, 10, committed("added-long", [large])),
    }
    rows = []
    for run in range(args.runs):
        for name, asked_for in builds[run % len(builds):] + builds[:run % len(builds)]:
            program, _, setting = asked_for.partition("@")
            os.environ.pop(SETTING, None)
            if setting:
                os.environ[SETTING] = setting
            work = args.work / "run"
            shutil.rmtree(work, ignore_errors=True)
            shutil.copytree(template, work)
            measure.settle()

            def while_healthy():
                process = made.process_of(program)
                for what, (senders, count, ask) in kinds.items():
                    made.begun(process)
                    time_before, pages_before = made.spent(process)
                    took, whole = made.at_once(senders, count, args.port, ask)
                    time_after, pages_after = made.spent(process)
                    row = {
                        "run": run, "archivist": name, "asked": what, "a second": round(count / whole, 1),
                        "median, ms": round(statistics.median(took) * 1000, 2), "p95, ms": round(took[int(len(took) * 0.95)] * 1000, 2),
                        "processor, ms each": round((time_after - time_before) / count, 3), "pages each": round((pages_after - pages_before) / count, 1),
                        "MB at most": made.memory(process, "VmHWM"),
                    }
                    rows.append(row)
                    print(json.dumps(row), flush=True)
                time.sleep(12)
                made.at_once(1, 1, args.port, lambda connection, _: made.answered(connection, "GET", "/health", None, {}))
                rows.append({"run": run, "archivist": name, "MB after it all": made.memory(process, "VmRSS")})
                print(json.dumps(rows[-1]), flush=True)

            measure.start(program, work, work / "kb", work / "state", args.port, gateway, while_healthy=while_healthy)
            shutil.rmtree(work)

    shown = ("a second", "median, ms", "p95, ms", "processor, ms each", "pages each", "MB at most")
    print("| Asked | Archivist | " + " | ".join(shown) + " |")
    print("|---|---|" + "---:|" * len(shown))
    for what in kinds:
        for name, _ in builds:
            of = [row for row in rows if row["archivist"] == name and row.get("asked") == what]
            print(f"| {what} | {name} | " + " | ".join(f"{statistics.median(row[one] for row in of):,.4g}" for one in shown) + " |")
    print()
    print("| Archivist | MB once nothing was asked for 12 s |")
    print("|---|---:|")
    for name, _ in builds:
        print(f"| {name} | {statistics.median(row['MB after it all'] for row in rows if row['archivist'] == name and 'MB after it all' in row):,.0f} |")


if __name__ == "__main__":
    main()
