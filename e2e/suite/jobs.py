"""The jobs a client delegates, and what became of one."""

from typing import Final, Protocol, get_args

import pytest
from xynolog.types import JobDeclined, JobFilter, MarkJobFilter, Motivation

__all__ = ["JOBS", "done", "named"]

JOBS: Final = frozenset({"yield", *(f"mark.{motivation}" for motivation in get_args(get_args(Motivation.__value__)[0]))})
"""Every job a claim can name: a `mark` job of each motivation, and a `yield` job."""


def named(jobs: JobFilter) -> str:
    """The job a claim names, in words: `mark.<motivation>`, or `yield`."""
    return f"mark.{jobs.params.motivation}" if isinstance(jobs, MarkJobFilter) else jobs.job_type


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
