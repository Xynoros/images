#!/usr/bin/env python3
"""What a request on a resource with a very long history takes, in time and memory.

    long.py --archivist NAME=PROGRAM[@SETTING] ... --work DIRECTORY [--annotations N] [--runs N]

The memory a request takes is seen where the allocator gives back at once what
is let go: otherwise a request is given what the one before it left.
"""

import argparse
import http.client
import json
import os
import random
import shutil
import statistics
import time
from pathlib import Path

import measure
import requests_made as made
from memory import SETTING

KEY = "the-long-one"
JOB = "a-job"


def lengthened(root, resource, annotations):
    """Add so many annotations to the resource's log, as if they had been made one by one. Answers one from its middle."""
    directory = root / ".xynolog" / "events" / measure.shard(resource) / resource
    held = (directory / "events-000001.jsonl").read_text().splitlines()
    sequence = json.loads(held[-1])["metadata"]["sequenceNumber"]
    chance = random.Random(1)
    # The first of these events is another resource's beginning, and is left out.
    added = list(measure.events_of(chance, resource, sequence + annotations))[sequence:]
    lines = held + added
    for number, first in enumerate(range(0, len(lines), measure.EVENTS_PER_FILE), start=1):
        (directory / f"events-{number:06}.jsonl").write_text("\n".join(lines[first:first + measure.EVENTS_PER_FILE]) + "\n")
    return json.loads(added[annotations // 2])["payload"]["annotation"]["id"]


def main():
    asked = argparse.ArgumentParser()
    asked.add_argument("--archivist", action="append", required=True)
    asked.add_argument("--work", type=Path, required=True)
    asked.add_argument("--annotations", type=int, default=50_000)
    asked.add_argument("--runs", type=int, default=5)
    asked.add_argument("--port", type=int, default=24103)
    args = asked.parse_args()
    builds = [named.split("=", 1) for named in args.archivist]
    gateway = measure.stand_in()
    template = args.work / "template"
    shutil.rmtree(args.work, ignore_errors=True)
    template.mkdir(parents=True)
    token = made.service_token(args.work, gateway)
    measure.make_log(template / "kb", 10, 5)

    def begin():
        connection = http.client.HTTPConnection("127.0.0.1", args.port, timeout=600)
        made.assigned(made.upload(connection, token, "A long one", KEY), JOB)

    measure.start(builds[0][1].partition("@")[0], template, template / "kb", template / "state", args.port, gateway, while_healthy=begin)
    resource = made.resource_of(KEY)
    annotation = lengthened(template / "kb", resource, args.annotations)

    def kinds(run):
        def again():
            made.upload(http.client.HTTPConnection("127.0.0.1", args.port, timeout=600), token, "A long one", KEY)

        def ten():
            return made.over_the_bus("browse:events-requested", {"resourceId": resource, "limit": 10})["response"]["total"]

        def history():
            return made.over_the_bus("browse:annotation-history-requested", {"resourceId": resource, "annotationId": annotation})["response"]["total"]

        def committed():
            return made.batch(resource, JOB, [f"ann-{run}-{number}" for number in range(10)])["response"]["persisted"]

        def read(path, member):
            connection = http.client.HTTPConnection("127.0.0.1", args.port, timeout=600)
            said = made.answered(connection, "GET", f"/resources/{resource}/{path}", None, {"authorization": f"Bearer {token}"})
            return len(json.loads(said)[member]) >= args.annotations

        def one():
            return made.over_the_bus("browse:annotation-requested", {"resourceId": resource, "annotationId": annotation})["response"]["annotation"]["id"]

        return {
            "all its annotations": (lambda: read("annotations", "annotations"), True),
            "it and its annotations": (lambda: read("jsonld", "annotations"), True),
            "one annotation": (one, annotation),
            "the first 10 of its events": (ten, 10),
            "one annotation's history": (history, 1),
            "a job's batch of 10 annotations": (committed, 10),
            "its upload, sent again": (again, None),
        }

    rows = []
    for name, asked_for in builds:
        program, _, setting = asked_for.partition("@")
        os.environ.pop(SETTING, None)
        if setting:
            os.environ[SETTING] = setting
        work = args.work / name
        shutil.copytree(template, work)

        def while_healthy():
            process = made.process_of(program)
            for run in range(args.runs):
                for what, (send, expected) in kinds(run).items():
                    time.sleep(2)
                    # The allocator gives back what it kept once something is asked for.
                    for _ in range(3):
                        made.answered(http.client.HTTPConnection("127.0.0.1", args.port, timeout=60), "GET", "/health", None, {})
                        time.sleep(0.2)
                    before = made.begun(process)
                    began = time.monotonic()
                    answer = send()
                    took = time.monotonic() - began
                    if answer != expected:
                        raise SystemExit(f"{what}: {answer}, not {expected}")
                    row = {"archivist": name, "asked": what, "seconds": round(took, 3), "MB before": before, "MB at most": made.memory(process, "VmHWM")}
                    rows.append(row)
                    print(json.dumps(row), flush=True)

        measure.start(program, work, work / "kb", work / "state", args.port, gateway, while_healthy=while_healthy)
        shutil.rmtree(work)

    print(f"| Asked of a resource with {args.annotations:,} annotations | Archivist | Seconds, median | longest | MB before | MB at most, median | most |")
    print("|---|---|---:|---:|---:|---:|---:|")
    for what in kinds(0):
        for name, _ in builds:
            of = [row for row in rows if row["archivist"] == name and row["asked"] == what]
            seconds = [row["seconds"] for row in of]
            more = [row["MB at most"] for row in of]
            print(f"| {what} | {name} | {statistics.median(seconds):.2f} | {max(seconds):.2f} | {statistics.median(row['MB before'] for row in of):,.0f} | {statistics.median(more):,.0f} | {max(more):,} |")


if __name__ == "__main__":
    main()
