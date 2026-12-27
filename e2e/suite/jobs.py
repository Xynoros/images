"""The jobs a client delegates, and what became of one."""

from typing import Final, Protocol, get_args

import pytest
from xynolog.types import JobDeclined, JobFilter, MarkJobFilter, Motivation, YieldJobCompleteCommand, YieldJobDone

__all__ = ["JOBS", "READS_FILES", "done", "made", "named"]

JOBS: Final = frozenset({"yield.resource", *(f"mark.{motivation}" for motivation in get_args(get_args(Motivation.__value__)[0]))})
"""Every job an engine does: a `mark` job of each motivation, and the `yield` job that yields a resource."""

READS_FILES: Final = "yield.anchored-text"
"""The job that reads a file for its text, which no engine does."""


def named(jobs: JobFilter) -> str:
    """The job a claim names, in words: `mark.<motivation>`, or `yield.<what it yields>`."""
    return f"mark.{jobs.params.motivation}" if isinstance(jobs, MarkJobFilter) else f"yield.{jobs.params.yields}"


class _Completion[Done](Protocol):
    """How a job completed: a `mark` job's completion, or a `yield` job's."""

    @property
    def result(self) -> Done | JobDeclined | None: ...


def done[Done](completion: _Completion[Done]) -> Done:
    """What a completed job did.

    A job that found nothing it could read completes too, with the reason: it
    did no work, and fails the test by that reason.
    """
    if completion.result is None or isinstance(completion.result, JobDeclined):
        pytest.fail(f"the job did no work: {completion.result}")
    return completion.result


def made(completion: YieldJobCompleteCommand) -> YieldJobDone:
    """The resource a completed generation made."""
    did = done(completion)
    assert isinstance(did, YieldJobDone), f"the job yielded no resource: {did}"
    return did
