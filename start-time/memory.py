#!/usr/bin/env python3
"""What the Archivist holds in memory while it starts on long histories.

    memory.py --archivist NAME=PROGRAM[@SETTING] ... --work DIRECTORY --log RESOURCESxEVENTS ... [--runs N] [--limit 2g]

Its builds log what is in memory at each step of a large stream's rebuild. A
start finds the views either right (restart) or not there (first). With --limit
the Archivist runs in a container that is given so much memory, and no swap. A
SETTING is jemalloc's own, as its manual has them: it is given in the variable
jemalloc reads.
"""

import argparse
import json
import os
import platform
import shutil
import statistics
from pathlib import Path

import measure

STATES = ("restart", "first")
SETTING = "_RJEM_MALLOC_CONF"


def under(limit, work, programs):
    if not limit:
        return ()
    return (
        "docker", "run", "--rm", "--network", "host", "--memory", limit, "--memory-swap", limit,
        "--user", f"{os.getuid()}:{os.getgid()}", "--env", "XYNOLOG_OIDC_CLIENT_ID", "--env", "XYNOLOG_OIDC_CLIENT_SECRET",
        *(("--env", SETTING) if SETTING in os.environ else ()), "--volume", f"{work}:{work}", "--volume", f"{programs}:{programs}:ro", "--volume", "/etc/ssl/certs:/etc/ssl/certs:ro",
        f"ubuntu:{platform.freedesktop_os_release()['VERSION_ID']}",
    )


def main():
    asked = argparse.ArgumentParser()
    asked.add_argument("--archivist", action="append", required=True)
    asked.add_argument("--work", type=Path, required=True)
    asked.add_argument("--log", action="append", required=True)
    asked.add_argument("--runs", type=int, default=6)
    asked.add_argument("--limit")
    asked.add_argument("--port", type=int, default=24103)
    args = asked.parse_args()
    builds = [named.split("=", 1) for named in args.archivist]
    gateway = measure.stand_in()
    rows = []
    for log in args.log:
        resources, events = map(int, log.split("x"))
        work = args.work / log
        shutil.rmtree(work, ignore_errors=True)
        work.mkdir(parents=True)
        root, state = work / "kb", work / "state"
        measure.make_log(root, resources, events)
        measure.start(builds[0][1].partition("@")[0], work, root, state, args.port, gateway)
        outcomes = set()
        for run in range(args.runs):
            turned = builds[run % len(builds):] + builds[:run % len(builds)]
            for kind in STATES:
                for name, asked_for in turned:
                    program, _, setting = asked_for.partition("@")
                    os.environ.pop(SETTING, None)
                    if setting:
                        os.environ[SETTING] = setting
                    into = state if kind == "restart" else work / "first-state"
                    if kind == "first":
                        shutil.rmtree(into, ignore_errors=True)
                    measure.settle()
                    row = {"log": log, "state": kind, "archivist": name}
                    try:
                        healthy, said, lines = measure.start(
                            program, work, root, into, args.port, gateway, under(args.limit, work, Path(program).parent))
                    except SystemExit as why:
                        row.update(ended=True, last=str(why).splitlines()[-1][:300])
                    else:
                        told = [json.loads(line) for line in lines if '"message":"Memory"' in line]
                        rebuilt = said["Views rebuilt"][1]
                        assert (rebuilt["views"], rebuilt["failed"]) == (resources, 0), rebuilt
                        row.update(healthy=round(healthy, 2), most=max((one["most"] for one in told), default=0) or said["memory"][0],
                                   steps=[{key: one[key] for key in ("when", "allocated", "active", "resident", "most")} for one in told])
                        outcomes.add(measure.outcome_of(into))
                        assert len(outcomes) == 1, "the builds do not leave the same"
                    rows.append(row)
                    print(json.dumps(row), flush=True)
        shutil.rmtree(work)

    print("| Log | Start | Archivist | Healthy after | MB at most: median | least | highest | Ended, of |")
    print("|---|---|---|---:|---:|---:|---:|---:|")
    for log in args.log:
        for kind in STATES:
            for name, _ in builds:
                of = [row for row in rows if (row["log"], row["state"], row["archivist"]) == (log, kind, name)]
                well = [row for row in of if "ended" not in row]
                numbers = ("-",) * 4 if not well else (
                    f"{statistics.median(row['healthy'] for row in well):.1f}",
                    *(f"{one(row['most'] for row in well):,.0f}" for one in (statistics.median, min, max)))
                print(f"| {log} | {kind} | {name} | " + " | ".join(numbers) + f" | {len(of) - len(well)} of {len(of)} |")
    print()
    print("| Log | Start | Archivist | Stream | Step | allocated | active | resident | most so far |")
    print("|---|---|---|---:|---|---:|---:|---:|---:|")
    for log in args.log:
        for kind in STATES:
            for name, _ in builds:
                row = next((row for row in rows if (row["log"], row["state"], row["archivist"]) == (log, kind, name) and row.get("steps")), None)
                stream = 0
                for step in row["steps"] if row else ():
                    stream += step["when"].startswith("before")
                    print(f"| {log} | {kind} | {name} | {stream} | {step['when']} | {step['allocated']:,} | {step['active']:,} | {step['resident']:,} | {step['most']:,} |")


if __name__ == "__main__":
    main()
