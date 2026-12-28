"""How a run of the specs behaves, tried on specs of these tests' own: with their conftests, without a stack."""

import json
import os
import shutil
import subprocess
import sys
from collections.abc import Generator
from datetime import datetime, timedelta
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path
from threading import Thread
from typing import Final, override
from urllib.parse import parse_qs, urlsplit

import pytest
from pydantic import BaseModel

pytest_plugins = ["pytester"]

SUITE: Final = Path(__file__).parents[1]

TWO_SPECS: Final = """
import asyncio

async def test_the_first() -> None:
    await asyncio.sleep(0)

async def test_the_second() -> None:
    raise AssertionError("as it should")
"""


class Summary(BaseModel):
    """What the tests read of a `jaeger-summary.json`."""

    test: str
    status: str
    startedAtIso: datetime
    endedAtIso: datetime
    servicesQueried: list[str]
    servicesUnanswered: dict[str, str]
    windowTraceCount: int


@pytest.fixture
def specs(pytester: pytest.Pytester, monkeypatch: pytest.MonkeyPatch) -> pytest.Pytester:
    """A suite with no specs as yet. Whatever the run around these tests was told of a stack or of Jaeger, it is told nothing."""
    for told in ("E2E_EMAIL", "E2E_PASSWORD", "E2E_GATEWAY_URL", "JAEGER_QUERY_URL", "JAEGER_SERVICES", "JAEGER_ATTACH"):
        monkeypatch.delenv(told, raising=False)
    (pytester.path / "specs").mkdir()
    for kept in ("pyproject.toml", "conftest.py", "specs/conftest.py"):
        shutil.copyfile(SUITE / kept, pytester.path / kept)
    (pytester.path / "suite").symlink_to(SUITE / "suite")
    return pytester


def written(specs: pytest.Pytester, source: str) -> None:
    (specs.path / "specs/test_01_tried.py").write_text(source)


def run(specs: pytest.Pytester, *arguments: str) -> pytest.RunResult:
    # A process of its own: the suite is imported here already, from where it really is.
    return specs.runpytest_subprocess(*(arguments or ("specs",)))


@pytest.fixture
def jaeger(monkeypatch: pytest.MonkeyPatch) -> Generator[list[dict[str, list[str]]]]:
    """A Jaeger of a machine with two workers that holds one trace, of the gateway: the queries for traces it was asked."""
    asked: list[dict[str, list[str]]] = []

    class Handler(BaseHTTPRequestHandler):
        @override
        def log_message(self, format: str, *args: object) -> None:
            pass

        def do_GET(self) -> None:
            url = urlsplit(self.path)
            held: list[object] = []
            if url.path == "/api/services":
                held += ["xynolog-worker-local", "xynolog-smelter", "xynolog-worker-cloud", "xynolog-gateway"]
            else:
                assert url.path == "/api/traces"
                asked.append(parse_qs(url.query))
                if asked[-1]["service"] == ["xynolog-gateway"]:
                    held.append({"traceID": "4bf92f35", "spans": [{"operationName": "emit"}]})
            self.send_response(200)
            self.end_headers()
            self.wfile.write(json.dumps({"data": held, "total": 0}).encode())

    with ThreadingHTTPServer(("127.0.0.1", 0), Handler) as server:
        monkeypatch.setenv("JAEGER_QUERY_URL", f"http://127.0.0.1:{server.server_port}")
        Thread(target=server.serve_forever, daemon=True).start()
        yield asked
        server.shutdown()


def summary_of(directory: Path) -> Summary:
    return Summary.model_validate_json((directory / "jaeger-summary.json").read_bytes())


def test_a_spec_over_its_limit_fails_saying_so_and_the_next_runs(specs: pytest.Pytester) -> None:
    written(
        specs,
        """
import asyncio
import pytest

@pytest.mark.limit(0.05)
async def test_slower_than_it_may_be() -> None:
    await asyncio.sleep(60)

async def test_the_next() -> None:
    await asyncio.sleep(0)
""",
    )
    ran = run(specs)
    ran.assert_outcomes(passed=1, failed=1)
    ran.stdout.fnmatch_lines(["*Failed: the test is not over after 0.05 s*"])


def test_a_failed_spec_keeps_what_the_stack_did_meanwhile(specs: pytest.Pytester, jaeger: list[dict[str, list[str]]]) -> None:
    (specs.path / "test-results/test_01_tried.test_of_an_earlier_run").mkdir(parents=True)
    written(specs, TWO_SPECS)
    run(specs).stdout.fnmatch_lines(["*what the stack did meanwhile*", "test-results/test_01_tried.test_the_second"])

    (kept,) = (specs.path / "test-results").iterdir()
    assert kept.name == "test_01_tried.test_the_second", "of the test that failed, and of nothing else"
    summary = summary_of(kept)
    assert (summary.test, summary.status) == ("test_01_tried.test_the_second", "failed")
    assert (summary.windowTraceCount, summary.servicesUnanswered) == (1, {})
    assert json.loads((kept / "jaeger-window-traces.json").read_bytes()) == [
        {"service": "xynolog-gateway", "traces": [{"traceID": "4bf92f35", "spans": [{"operationName": "emit"}]}]}
    ]
    assert (kept / "jaeger-trace-links.txt").read_text() == f"{os.environ['JAEGER_QUERY_URL']}/trace/4bf92f35\n"

    services = ["xynolog-gateway", "xynolog-worker-cloud", "xynolog-worker-local", "xynolog-smelter"]
    assert [asking["service"] for asking in jaeger] == [[service] for service in services], "each worker is a service of its own"
    assert summary.servicesQueried == services
    # Microseconds, and five seconds more on each side.
    five = timedelta(seconds=5)
    window = [round(at.timestamp() * 1_000_000) for at in (summary.startedAtIso - five, summary.endedAtIso + five)]
    assert [[int(asking["start"][0]), int(asking["end"][0])] for asking in jaeger] == [window] * len(services)


def test_a_spec_whose_fixture_fails_keeps_it_too(specs: pytest.Pytester, jaeger: list[dict[str, list[str]]]) -> None:
    written(
        specs,
        """
import pytest

@pytest.fixture
async def seeded() -> None:
    raise ConnectionRefusedError("no gateway")

async def test_what_is_seeded(seeded: None) -> None: ...
""",
    )
    run(specs).assert_outcomes(errors=1)
    assert summary_of(specs.path / "test-results/test_01_tried.test_what_is_seeded").status == "failed"
    assert len(jaeger) == 4


@pytest.mark.parametrize(("attach", "of"), [("always", ["test_the_first", "test_the_second"]), ("off", [])])
def test_what_is_kept_is_what_the_run_was_told(
    specs: pytest.Pytester, jaeger: list[dict[str, list[str]]], monkeypatch: pytest.MonkeyPatch, attach: str, of: list[str]
) -> None:
    monkeypatch.setenv("JAEGER_ATTACH", attach)
    written(specs, TWO_SPECS)
    run(specs).assert_outcomes(passed=1, failed=1)
    assert sorted(kept.name for kept in specs.path.glob("test-results/*")) == [f"test_01_tried.{test}" for test in of]
    assert len(jaeger) == 4 * len(of)


def test_a_spec_that_is_repeated_keeps_it_of_each_time(
    specs: pytest.Pytester, jaeger: list[dict[str, list[str]]], monkeypatch: pytest.MonkeyPatch
) -> None:
    monkeypatch.setenv("JAEGER_ATTACH", "always")
    written(specs, "def test_repeated() -> None: ...")
    run(specs, "specs", "--count=2").assert_outcomes(passed=2)
    kept = sorted(kept.name for kept in specs.path.glob("test-results/*"))
    assert kept == ["test_01_tried.test_repeated-1-2", "test_01_tried.test_repeated-2-2"]
    assert len(jaeger) == 4 * 2


def test_a_jaeger_that_does_not_answer_is_said_to_have_not(specs: pytest.Pytester, monkeypatch: pytest.MonkeyPatch) -> None:
    monkeypatch.setenv("JAEGER_QUERY_URL", "http://127.0.0.1:1")
    monkeypatch.setenv("JAEGER_SERVICES", "xynolog-gateway,xynolog-worker-*")
    written(specs, TWO_SPECS)
    run(specs).assert_outcomes(passed=1, failed=1)
    kept = specs.path / "test-results/test_01_tried.test_the_second"
    assert set(summary_of(kept).servicesUnanswered) == {"xynolog-gateway", "xynolog-worker-*"}
    assert [file.name for file in kept.iterdir()] == ["jaeger-summary.json"]


def test_a_containers_log_is_cut_to_the_window_kept(specs: pytest.Pytester, monkeypatch: pytest.MonkeyPatch) -> None:
    monkeypatch.setenv("JAEGER_QUERY_URL", "http://127.0.0.1:1")
    written(specs, TWO_SPECS)
    run(specs)
    kept = specs.path / "test-results/test_01_tried.test_the_second"
    during = json.dumps({"timestamp": summary_of(kept).startedAtIso.isoformat(), "message": "during"})
    before = json.dumps({"timestamp": "2026-01-01T00:00:00Z", "message": "before"})
    # Stands in for Apple's `container`, which the slicer asks for a container's log.
    container = specs.path / "bin/container"
    container.parent.mkdir()
    container.write_text(f"#!/bin/sh\ncat <<'EOF'\n{before}\n{during}\nEOF\n")
    container.chmod(0o755)

    subprocess.run(
        [
            sys.executable,
            SUITE / "scripts/slice-container-logs.py",
            "--results-dir",
            specs.path / "test-results",
            "--containers",
            "xynolog-a-gateway",
        ],
        check=True,
        env={**os.environ, "PATH": f"{container.parent}{os.pathsep}{os.environ['PATH']}"},
    )

    assert (kept / "xynolog-a-gateway.log").read_text() == during + "\n"


@pytest.mark.parametrize("untold", ["E2E_GATEWAY_URL", "E2E_EMAIL", "E2E_PASSWORD"])
def test_a_run_that_is_not_told_its_stack_and_whom_to_sign_in_as_ends_there(
    specs: pytest.Pytester, monkeypatch: pytest.MonkeyPatch, untold: str
) -> None:
    for name, value in {"E2E_GATEWAY_URL": "http://localhost:1", "E2E_EMAIL": "e2e@example.com", "E2E_PASSWORD": "of no account"}.items():
        if name != untold:
            monkeypatch.setenv(name, value)
    written(specs, "async def test_of_a_stack(client: object) -> None: ...")
    ran = run(specs)
    assert ran.ret == pytest.ExitCode.USAGE_ERROR
    ran.stdout.fnmatch_lines([f"*Exit: {untold} is not set*"])


EACH_KIND: Final = """
import pytest

def test_of_every_run() -> None: ...

@pytest.mark.model
def test_of_the_model() -> None: ...

@pytest.mark.slow
def test_of_many_minutes() -> None: ...

@pytest.mark.workers
def test_of_two_workers() -> None: ...
"""


@pytest.mark.parametrize(
    ("asked", "of"),
    [
        ([], {"test_of_every_run", "test_of_the_model", "test_of_another_file"}),
        (["-m", "not slow and not model and not workers"], {"test_of_every_run", "test_of_another_file"}),
        (["-m", "not slow and not model and not workers", "-m", "slow"], {"test_of_many_minutes"}),
        (["-m", "not slow and not model and not workers", "specs/test_01_tried.py"], {"test_of_every_run"}),
        (["-m", "workers", "specs/test_01_tried.py::test_of_two_workers"], {"test_of_two_workers"}),
    ],
)
def test_a_spec_that_is_slow_or_needs_two_workers_runs_only_when_asked_for_and_the_last_that_asks_is_heeded(
    specs: pytest.Pytester, asked: list[str], of: set[str]
) -> None:
    written(specs, EACH_KIND)
    (specs.path / "specs/test_02_beside_it.py").write_text("def test_of_another_file() -> None: ...")
    # As run.sh runs them: every spec, unless a path is named.
    ran = run(specs, "-o", "testpaths=specs", *asked)
    assert {line.split()[0].rpartition("::")[2] for line in ran.outlines if " PASSED" in line} == of


def test_the_specs_of_the_suite_are_found_without_a_stack(specs: pytest.Pytester) -> None:
    listed = specs.runpytest_subprocess("--collect-only", "--quiet", "-m", "", "--rootdir", str(SUITE), str(SUITE / "specs"))
    assert listed.ret == pytest.ExitCode.OK, "every spec can be imported"
    files = {line.partition("::")[0] for line in listed.outlines if "::" in line}
    assert {Path(file).name for file in files} == {spec.name for spec in (SUITE / "specs").glob("test_*.py")}, "and each holds a test"
