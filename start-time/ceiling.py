#!/usr/bin/env python3
"""Whether the Archivist starts in a container with a limit on its memory.

    ceiling.py --archivist NAME=PROGRAM ... --log RESOURCESxEVENTS --memory 2G --work DIRECTORY --runs N

Each start is an ordinary restart: the log is flushed, and the views of an
earlier start are there. One is made as the launcher makes it, with a limit on
memory alone, where Docker lets a container swap as much again if the machine
has swap. The other may not swap.
"""

import argparse
import json
import os
import subprocess
import time
import urllib.request
from pathlib import Path

import measure

NAME = "archivist-under-a-limit"


def docker(*arguments):
    return subprocess.run(["docker", *arguments], check=True, capture_output=True, text=True).stdout.strip()


def under(program, work, document, port, limits, image):
    """Start it in a container, and say how that went."""
    subprocess.run(["docker", "rm", "--force", NAME], capture_output=True)
    began = time.monotonic()
    docker(
        "run", "--detach", "--name", NAME, "--network", "host", "--user", f"{os.getuid()}:{os.getgid()}", *limits,
        "--volume", f"{work}:{work}", "--volume", f"{program}:/archivist:ro", "--volume", "/etc/ssl:/etc/ssl:ro",
        "--env", "XYNOLOG_OIDC_CLIENT_ID=archivist", "--env", "XYNOLOG_OIDC_CLIENT_SECRET=made-up",
        image, "/archivist", "--config", str(document),
    )
    process = json.loads(docker("inspect", NAME))[0]["State"]["Pid"]
    healthy, most = None, 0
    while healthy is None:
        state = json.loads(docker("inspect", NAME))[0]["State"]
        if not state["Running"]:
            break
        try:
            status = Path(f"/proc/{process}/status").read_text()
            most = max([most, *(int(line.split()[1]) // 1024 for line in status.splitlines() if line.startswith("VmHWM"))])
        except OSError:
            pass
        try:
            with urllib.request.urlopen(f"http://127.0.0.1:{port}/health", timeout=5) as answer:
                healthy = time.monotonic() - began if answer.status == 200 else None
        except OSError:
            time.sleep(0.05)
    ended = time.monotonic() - began
    if healthy is not None:
        docker("stop", NAME)
    state = json.loads(docker("inspect", NAME))[0]["State"]
    said = subprocess.run(["docker", "logs", NAME], capture_output=True, text=True)
    lines = (said.stdout + said.stderr).splitlines()
    docker("rm", NAME)
    return {
        "healthy": healthy and round(healthy, 2),
        "ended after": None if healthy else round(ended, 2),
        "ended by the system for its memory": state["OOMKilled"],
        "exit code": None if healthy else state["ExitCode"],
        "megabytes at most": most,
        "last said": lines[-1][:300] if lines and healthy is None else None,
    }


def main():
    asked = argparse.ArgumentParser()
    asked.add_argument("--archivist", action="append", required=True, metavar="NAME=PROGRAM")
    asked.add_argument("--log", required=True, metavar="RESOURCESxEVENTS")
    asked.add_argument("--memory", required=True)
    asked.add_argument("--work", type=Path, required=True)
    asked.add_argument("--runs", type=int, default=2)
    asked.add_argument("--image", default="ubuntu:24.04")
    asked.add_argument("--port", type=int, default=24103)
    args = asked.parse_args()
    archivists = dict(named.split("=", 1) for named in args.archivist)
    resources, events = (int(part) for part in args.log.split("x"))
    work = args.work / "ceiling"
    root, state = work / "kb", work / "state"
    work.mkdir(parents=True)
    docker("pull", "--quiet", args.image)
    measure.make_log(root, resources, events)
    gateway = measure.stand_in()
    healthy, _, _ = measure.start(next(iter(archivists.values())), work, root, state, args.port, gateway)
    print(f"With no limit, and no views there yet, it was healthy after {healthy:.1f} s", flush=True)
    document = measure.configured(work, root, state, args.port, gateway)
    limits = {
        "as the launcher sets it": ["--memory", args.memory],
        "and no swap": ["--memory", args.memory, "--memory-swap", args.memory],
    }
    rows = ["| Resources | Archivist | Limit | Healthy after, s | Ended by the system | Exit code | Ended after, s | MB at most |", "|---:|---|---|---:|---|---:|---:|---:|"]
    for _ in range(args.runs):
        for how, limit in limits.items():
            for name, program in archivists.items():
                measure.settle()
                went = under(program, work, document, args.port, limit, args.image)
                print(json.dumps({"archivist": name, "limit": how, **went}), flush=True)
                shown = lambda value: "" if value is None else value
                rows.append(
                    f"| {resources:,} | {name} | {args.memory} {how} | {shown(went['healthy'])} | {'yes' if went['ended by the system for its memory'] else 'no'} "
                    f"| {shown(went['exit code'])} | {shown(went['ended after'])} | {went['megabytes at most']:,} |"
                )
    print("\n".join(rows))


if __name__ == "__main__":
    main()
