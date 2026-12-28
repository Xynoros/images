"""The jobs a client delegates, and what became of one."""

from typing import Final, get_args

import pytest
from xynolog.types import JobComplete, JobDeclined, JobFilter, JobResult, MarkJobFilter, Motivation, ResourceMade

__all__ = ["JOBS", "READS_FILES", "done", "made", "named"]

JOBS: Final = frozenset({"yield.resource", *(f"mark.{motivation}" for motivation in get_args(get_args(Motivation.__value__)[0]))})
"""Every job an engine does: a `mark` job of each motivation, and the `yield` job that yields a resource."""

READS_FILES: Final = "yield.anchored-text"
"""The job that reads a file for its text, which no engine does."""


def named(jobs: JobFilter) -> str:
    """The job a worker takes, in words: `mark.<motivation>`, or `yield.<what it yields>`."""
    return f"mark.{jobs.params.motivation}" if isinstance(jobs, MarkJobFilter) else f"yield.{jobs.params.yields}"


def done(job: JobComplete) -> JobResult:
    """What a completed job did, as its worker says.

    A job that found nothing it could read completes too, with the reason: it
    did no work, and fails the test by that reason.
    """
    if job.result is None or isinstance(job.result, JobDeclined):
        pytest.fail(f"the job did no work: {job.result}")
    return job.result


def made(job: JobComplete) -> ResourceMade:
    """The resource a completed generation made, as the record has it."""
    done(job)
    if not isinstance(job.made, ResourceMade):
        pytest.fail(f"the job made no resource: {job.made}")
    return job.made
