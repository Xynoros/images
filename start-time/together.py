#!/usr/bin/env python3
"""What several requests at the same time, on resources with long histories, take of an Archivist's memory.

    together.py --archivist NAME=PROGRAM[@SETTING] ... --work DIRECTORY [--limit 2g] [--asked reads|mixed] [--at-once 1,2,3,4,8] [--rounds N] [--runs N]

With --limit it runs in a container of that much memory, with no swap, and what
is told is whether it was killed. Without, it is the most memory it had. Each
run is a new start on a copy of the same knowledge base. So many clients then
each ask one thing after the other, with no pause: all annotations of a
resource (reads), or that, a job's batch of one annotation and one annotation's
history in turn (mixed).
"""

import argparse
import http.client
import json
import os
import queue
import shutil
import statistics
import threading
import time
from pathlib import Path

import long
import measure
import requests_made as made
from memory import SETTING, under


class Gone(Exception):
    """The Archivist does not answer any more."""


class Bus:
    """Requests over the bus from several threads, each given the reply to its own."""

    def __init__(self, port):
        self.port = port
        self.waiting = {}
        self.over = threading.Event()
        self.thread = threading.Thread(target=self.sort, daemon=True)
        self.thread.start()

    def sort(self):
        while not self.over.is_set():
            try:
                _, reply, _ = measure.StandIn.replies.get(timeout=0.2)
            except queue.Empty:
                continue
            if reply["correlationId"] in self.waiting:
                self.waiting[reply["correlationId"]].put(reply)

    def ask(self, channel, payload):
        correlation = f"{threading.get_ident()}-{time.monotonic_ns()}"
        own = self.waiting[correlation] = queue.Queue()
        measure.StandIn.ask(channel, payload, correlation)
        while True:
            try:
                reply = own.get(timeout=1)
            except queue.Empty:
                connection = http.client.HTTPConnection("127.0.0.1", self.port, timeout=30)
                try:
                    made.answered(connection, "GET", "/health", None, {})
                except (OSError, http.client.HTTPException) as why:
                    raise Gone(str(why)) from why
                continue
            del self.waiting[correlation]
            if reply["channel"].endswith("-failed"):
                raise RuntimeError(f"{channel} was refused: {json.dumps(reply)[:500]}")
            return reply["payload"]

    def end(self):
        self.over.set()
        self.thread.join()


def main():
    asked = argparse.ArgumentParser()
    asked.add_argument("--archivist", action="append", required=True)
    asked.add_argument("--work", type=Path, required=True)
    asked.add_argument("--limit")
    asked.add_argument("--asked", choices=("reads", "mixed"), default="reads")
    asked.add_argument("--at-once", default="1,2,3,4,8")
    asked.add_argument("--resources", type=int, default=4)
    asked.add_argument("--annotations", type=int, default=50_000)
    asked.add_argument("--rounds", type=int, default=6)
    asked.add_argument("--runs", type=int, default=6)
    asked.add_argument("--port", type=int, default=24103)
    args = asked.parse_args()
    builds = [named.split("=", 1) for named in args.archivist]
    levels = [int(level) for level in args.at_once.split(",")]
    gateway = measure.stand_in()
    template = args.work / "template"
    shutil.rmtree(args.work, ignore_errors=True)
    template.mkdir(parents=True)
    token = made.service_token(args.work, gateway)
    service = {"authorization": f"Bearer {token}"}
    measure.make_log(template / "kb", 10, 5)
    keys = [f"a-long-one-{number}" for number in range(args.resources)]
    resources = [made.resource_of(key) for key in keys]

    def begin():
        for key, resource in zip(keys, resources):
            made.at_once(1, 1, args.port, lambda connection, _: made.upload(connection, token, key, key))
            made.assigned(resource, long.JOB)

    first = builds[0][1].partition("@")[0]
    measure.start(first, template, template / "kb", template / "state", args.port, gateway, while_healthy=begin)
    middle = {resource: long.lengthened(template / "kb", resource, args.annotations) for resource in resources}
    # The views are made before, so that every run starts on them as they are.
    measure.start(first, template, template / "kb", template / "state", args.port, gateway)

    def annotations(bus, connection, resource, _):
        made.answered(connection, "GET", f"/resources/{resource}/annotations", None, service)

    def batch(bus, connection, resource, name):
        bus.ask("mark:commit", {**made.WORKER, "resourceId": resource, "jobId": long.JOB, "annotations": [made.annotation(resource, name)]})

    def history(bus, connection, resource, _):
        said = bus.ask("browse:annotation-history-requested", {"resourceId": resource, "annotationId": middle[resource]})
        assert said["response"]["total"] == 1, said

    kinds = {"reads": (annotations,), "mixed": (annotations, batch, history)}[args.asked]
    rows = []
    turn = 0
    for run in range(args.runs):
        for level in levels:
            turn += 1
            for name, asked_for in builds[turn % len(builds):] + builds[:turn % len(builds)]:
                program, _, setting = asked_for.partition("@")
                os.environ.pop(SETTING, None)
                if setting:
                    os.environ[SETTING] = setting
                work = args.work / "run"
                shutil.rmtree(work, ignore_errors=True)
                shutil.copytree(template, work)
                measure.settle()
                row = {"run": run, "archivist": name, "at once": level, "answered": 0, "ended": "as it started"}
                took, gone, failed = [], [], []

                def client(bus, own):
                    connection = http.client.HTTPConnection("127.0.0.1", args.port, timeout=300)
                    try:
                        for number in range(args.rounds):
                            began = time.monotonic()
                            kinds[(own + number) % len(kinds)](bus, connection, resources[(own + number) % len(resources)], f"ann-{own}-{number}")
                            took.append(time.monotonic() - began)
                    except (OSError, http.client.HTTPException, Gone) as why:
                        gone.append(f"{type(why).__name__}: {why}")
                    except Exception as why:
                        failed.append(f"{type(why).__name__}: {why}")

                def while_healthy():
                    row["ended"] = "at a request"
                    process = None if args.limit else made.process_of(program)
                    if process:
                        row["MB before"] = made.begun(process)
                    bus = Bus(args.port)
                    clients = [threading.Thread(target=client, args=(bus, own)) for own in range(level)]
                    for one in clients:
                        one.start()
                    for one in clients:
                        one.join()
                    bus.end()
                    row["answered"] = len(took)
                    if failed:
                        raise RuntimeError(f"A request failed, and the Archivist was there: {failed[:3]}")
                    if gone:
                        raise SystemExit(gone[0])
                    if process:
                        row["MB at most"] = made.memory(process, "VmHWM")
                    row["ended"] = None

                try:
                    measure.start(program, work, work / "kb", work / "state", args.port, gateway,
                                  under(args.limit, work, Path(program).parent), while_healthy=while_healthy)
                except SystemExit as why:
                    row["why"] = str(why).splitlines()[-1][:200]
                if took:
                    row["median, s"] = round(statistics.median(took), 2)
                rows.append(row)
                print(json.dumps(row), flush=True)
                for _ in range(100):
                    try:
                        http.client.HTTPConnection("127.0.0.1", args.port, timeout=1).connect()
                    except OSError:
                        break
                    time.sleep(0.2)

    given = f"given {args.limit}" if args.limit else "with memory enough"
    print(f"| {args.asked} at once, {args.annotations:,} annotations each, {given} | Archivist | " + ("Killed, of" if args.limit else "MB at most: median | highest") + " | Seconds each, median |")
    print("|---:|---|---:|---:|" + ("" if args.limit else "---:|"))
    for level in levels:
        for name, _ in builds:
            of = [row for row in rows if (row["archivist"], row["at once"]) == (name, level)]
            well = [row for row in of if row["ended"] is None]
            seconds = f"{statistics.median(row['median, s'] for row in well):.2f}" if well else "-"
            if args.limit:
                said = f"{len(of) - len(well)} of {len(of)}"
            else:
                most = [row["MB at most"] for row in well]
                said = f"{statistics.median(most):,.0f} | {max(most):,}"
            print(f"| {level} | {name} | {said} | {seconds} |")


if __name__ == "__main__":
    main()
