"""What the stack did while a test ran, kept with the test's results.

The spans every service of the stack sent to Jaeger are written beside a
summary, to the test's own directory under `test-results/`: the trace of one
piece of work across the gateway, the worker that did it and the smelter. A
trace names no test, so a test's traces are those of its window of time.

`docs/jaeger.md` says what is written, and what `JAEGER_QUERY_URL`,
`JAEGER_SERVICES` and `JAEGER_ATTACH` set.
"""

import json
import os
import re
from datetime import datetime, timedelta
from pathlib import Path
from typing import Final

import httpx
from pydantic import BaseModel, ValidationError

__all__ = ["RESULTS", "is_wanted", "keep"]

RESULTS: Final = Path(__file__).parents[1] / "test-results"
"""Where a run's results are, a directory for each test that has any."""

_JAEGER: Final = os.environ.get("JAEGER_QUERY_URL", "http://localhost:16686")
_SERVICES: Final = [
    name.strip()
    for name in os.environ.get("JAEGER_SERVICES", "xynolog-gateway,xynolog-worker-*,xynolog-smelter").split(",")
    if name.strip()
]
"""The services asked for. One that ends in `*` is each whose name begins so, as every worker's does."""

_SLACK: Final = timedelta(seconds=5)
"""How far the window reaches past the test on each side: a service sends its spans after they end."""


class _Trace(BaseModel, extra="allow"):
    """A trace as Jaeger tells it: its id, and whatever else it says."""

    traceID: str


class _Traces(BaseModel):
    """What `/api/traces` answers."""

    data: list[_Trace]


class _Services(BaseModel):
    """What `/api/services` answers: the services Jaeger holds spans of, `null` when it holds none."""

    data: list[str] | None


def is_wanted(*, failed: bool) -> bool:
    """Whether a test's evidence is kept: of one that failed, unless `JAEGER_ATTACH` says always, or off."""
    match os.environ.get("JAEGER_ATTACH", "failure"):
        case "failure":
            return failed
        case "always":
            return True
        case "off":
            return False
        case other:
            raise ValueError(f"JAEGER_ATTACH is failure, always or off, and not {other}")


def keep(test: str, *, failed: bool, began: datetime, ended: datetime) -> Path:
    """Write the evidence of a test that ran from `began` to `ended`, and give the directory it is in."""
    traces: dict[str, list[_Trace]] = {}
    unanswered: dict[str, str] = {}
    services: list[str] = []
    for name in _SERVICES:
        try:
            services += _services_named(name)
        except (httpx.HTTPError, ValidationError) as why:
            unanswered[name] = f"{type(why).__name__}: {why}"
    for service in services:
        try:
            traces[service] = _traces_of(service, began - _SLACK, ended + _SLACK)
        except (httpx.HTTPError, ValidationError) as why:
            unanswered[service] = f"{type(why).__name__}: {why}"
    found = [trace for of_service in traces.values() for trace in of_service]

    directory = RESULTS / re.sub(r"[^\w.-]+", "-", test).strip("-")
    directory.mkdir(parents=True, exist_ok=True)
    # scripts/slice-container-logs.py reads the window here, to cut the containers' logs to it.
    _write(
        directory / "jaeger-summary.json",
        {
            "test": test,
            "status": "failed" if failed else "passed",
            "startedAtIso": began.isoformat(),
            "endedAtIso": ended.isoformat(),
            "durationMs": round((ended - began).total_seconds() * 1000),
            "jaegerQueryUrl": _JAEGER,
            "servicesQueried": services,
            "servicesUnanswered": unanswered,
            "windowTraceCount": len(found),
        },
    )
    if found:
        _write(
            directory / "jaeger-window-traces.json",
            [{"service": service, "traces": [trace.model_dump() for trace in of]} for service, of in traces.items() if of],
        )
        (directory / "jaeger-trace-links.txt").write_text("".join(f"{_JAEGER}/trace/{trace.traceID}\n" for trace in found))
    return directory


def _services_named(name: str) -> list[str]:
    """The services `name` stands for: itself, or those Jaeger holds whose names begin as it does before its `*`."""
    if not name.endswith("*"):
        return [name]
    answer = httpx.get(f"{_JAEGER}/api/services", timeout=10)
    held = _Services.model_validate_json(answer.raise_for_status().content).data or []
    return sorted(service for service in held if service.startswith(name[:-1]))


def _traces_of(service: str, since: datetime, until: datetime) -> list[_Trace]:
    """The traces with a span of `service` in that time. Jaeger takes microseconds, and asks for a `lookback` it then ignores."""
    answer = httpx.get(
        f"{_JAEGER}/api/traces",
        params={
            "service": service,
            "start": round(since.timestamp() * 1_000_000),
            "end": round(until.timestamp() * 1_000_000),
            "limit": 500,
            "lookback": "custom",
        },
        timeout=10,
    )
    return _Traces.model_validate_json(answer.raise_for_status().content).data


def _write(path: Path, value: object) -> None:
    path.write_text(json.dumps(value, indent=2, ensure_ascii=False) + "\n", encoding="utf-8")
