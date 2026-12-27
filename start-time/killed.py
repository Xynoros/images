#!/usr/bin/env python3
"""Whether requests on resources with long histories end an Archivist that is given 2 GB.

    killed.py --archivist NAME=PROGRAM[@SETTING] ... --work DIRECTORY [--resources N] [--annotations N] [--runs N] [--requests N]

It runs in a container of that much memory, with no swap. Each run is a new
start and then requests, one after the other: the first 10 events of a
resource, a job's batch of one annotation, and all its annotations.
"""

import argparse
import http.client
import itertools
import json
import os
import shutil
import time
from pathlib import Path

import long
import measure
import requests_made as made
from memory import SETTING, under


def main():
    asked = argparse.ArgumentParser()
    asked.add_argument("--archivist", action="append", required=True)
    asked.add_argument("--work", type=Path, required=True)
    asked.add_argument("--limit", default="2g")
    asked.add_argument("--resources", type=int, default=2)
    asked.add_argument("--annotations", type=int, default=50_000)
    asked.add_argument("--runs", type=int, default=8)
    asked.add_argument("--requests", type=int, default=30)
    asked.add_argument("--gap", type=float, default=0.2, help="seconds from an answer to the next request")
    asked.add_argument("--port", type=int, default=24103)
    args = asked.parse_args()
    builds = [named.split("=", 1) for named in args.archivist]
    gateway = measure.stand_in()
    template = args.work / "template"
    shutil.rmtree(args.work, ignore_errors=True)
    template.mkdir(parents=True)
    token = made.service_token(args.work, gateway)
    measure.make_log(template / "kb", 10, 5)
    keys = [f"a-long-one-{number}" for number in range(args.resources)]
    resources = [made.resource_of(key) for key in keys]

    def begin():
        for key, resource in zip(keys, resources):
            made.at_once(1, 1, args.port, lambda connection, _: made.upload(connection, token, key, key))
            made.assigned(resource, long.JOB)

    first = builds[0][1].partition("@")[0]
    measure.start(first, template, template / "kb", template / "state", args.port, gateway, while_healthy=begin)
    for resource in resources:
        long.lengthened(template / "kb", resource, args.annotations)
    # The views are made before, so that every run starts on them as they are.
    measure.start(first, template, template / "kb", template / "state", args.port, gateway)

    def annotations(resource, _):
        connection = http.client.HTTPConnection("127.0.0.1", args.port, timeout=60)
        made.answered(connection, "GET", f"/resources/{resource}/annotations", None, {"authorization": f"Bearer {token}"})

    kinds = (
        lambda resource, _: made.over_the_bus("browse:events-requested", {"resourceId": resource, "limit": 10}, 60),
        lambda resource, number: made.batch(resource, long.JOB, [f"ann-{number}"], 60),
        annotations,
    )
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
            row = {"run": run, "archivist": name, "answered": 0, "ended": "as it started"}

            def while_healthy():
                row["ended"] = "at a request"
                asks = itertools.product(range(args.requests), resources, kinds)
                for number, (_, resource, ask) in enumerate(itertools.islice(asks, args.requests)):
                    ask(resource, number)
                    row["answered"] += 1
                    time.sleep(args.gap)
                row["ended"] = None

            try:
                measure.start(program, work, work / "kb", work / "state", args.port, gateway,
                              under(args.limit, work, Path(program).parent), while_healthy=while_healthy)
            except (SystemExit, OSError, http.client.HTTPException, made.queue.Empty) as why:
                row["why"] = str(why).splitlines()[-1][:200] if str(why) else type(why).__name__
            if row["ended"] is None:
                row.pop("why", None)
            rows.append(row)
            print(json.dumps(row), flush=True)
            for _ in range(100):
                try:
                    http.client.HTTPConnection("127.0.0.1", args.port, timeout=1).connect()
                except OSError:
                    break
                time.sleep(0.2)

    print(f"| {args.resources} resources of {args.annotations:,} annotations, given {args.limit} | Killed as it started | Killed at a request | Went through all {args.requests} | Requests answered, fewest |")
    print("|---|---:|---:|---:|---:|")
    for name, _ in builds:
        of = [row for row in rows if row["archivist"] == name]
        ended = [sum(row["ended"] == how for row in of) for how in ("as it started", "at a request", None)]
        print(f"| {name} | " + " | ".join(f"{count} of {len(of)}" for count in ended) + f" | {min(row['answered'] for row in of)} |")


if __name__ == "__main__":
    main()
