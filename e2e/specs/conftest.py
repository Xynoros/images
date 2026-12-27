"""What a spec of a booted stack is given, and what is kept of one that fails."""

import logging
import shutil
from collections.abc import AsyncGenerator, Generator
from datetime import UTC, datetime
from typing import Final

import pytest

from suite import evidence
from suite.sign_in import Client, gateway, person, signed_in

# It says each request it makes. XYNOLOG_BUS_LOG says more of them, when that is wanted.
logging.getLogger("httpx").setLevel(logging.WARNING)

FAILED: Final = pytest.StashKey[bool]()
"""Whether any part of a test failed: its fixtures, the test, or its clearing up."""

KEPT: Final = pytest.StashKey[list[str]]()
"""Where the run's evidence is, for its last lines to say."""


@pytest.fixture
async def client() -> AsyncGenerator[Client]:
    """A client of the knowledge base, signed in for this test alone."""
    async with signed_in(gateway(), person()) as opened:
        yield opened


@pytest.fixture
async def other_client() -> AsyncGenerator[Client]:
    """A second sign-in of the same person.

    What it reads comes from the knowledge base, never from what `client`
    holds, and what `client` hears of its doing came over the wire.
    """
    async with signed_in(gateway(), person()) as opened:
        yield opened


def pytest_sessionstart(session: pytest.Session) -> None:
    """The results are this run's alone: what an earlier one left goes."""
    session.config.stash[KEPT] = []
    if not session.config.option.collectonly:
        shutil.rmtree(evidence.RESULTS, ignore_errors=True)


@pytest.hookimpl(wrapper=True)
def pytest_runtest_makereport(item: pytest.Item) -> Generator[None, pytest.TestReport, pytest.TestReport]:
    report = yield
    item.stash[FAILED] = item.stash.get(FAILED, False) or report.failed
    return report


@pytest.hookimpl(wrapper=True)
def pytest_runtest_protocol(item: pytest.Item) -> Generator[None, object, object]:
    """Keep what the stack did while the test ran, its sign-in with it, when that is wanted."""
    began = datetime.now(UTC)
    over = yield
    failed = item.stash[FAILED]
    if evidence.is_wanted(failed=failed):
        kept = evidence.keep(f"{item.path.stem}.{item.name}", failed=failed, began=began, ended=datetime.now(UTC))
        item.config.stash[KEPT].append(str(kept.relative_to(item.config.rootpath)))
    return over


def pytest_terminal_summary(terminalreporter: pytest.TerminalReporter, config: pytest.Config) -> None:
    if config.stash[KEPT]:
        terminalreporter.section("what the stack did meanwhile")
        for kept in config.stash[KEPT]:
            terminalreporter.line(kept)
