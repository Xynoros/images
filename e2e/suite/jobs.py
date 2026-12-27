"""The jobs a client delegates, and what became of one."""

from typing import Final, get_args

import pytest
from xynolog.types import JobComplete, JobDeclined, JobFilter, JobResult, MarkJobFilter, Motivation, ResourceMade

__all__ = ["JOBS", "MODEL_JOBS", "done", "named", "resource_made_by"]

MODEL_JOBS: Final = frozenset({"yield.resource", *(f"mark.{motivation}" for motivation in get_args(get_args(Motivation.__value__)[0]))})
"""Every job that is done with a model: a `mark` job of each motivation, and the making of a resource."""

JOBS: Final = MODEL_JOBS | {"yield.anchored-text"}
"""Every job there is: a file's text is read with no model."""


def named(jobs: JobFilter) -> str:
    """The job a worker takes, in words: `mark.<motivation>`, or `yield.<yields>`."""
    return f"mark.{jobs.params.motivation}" if isinstance(jobs, MarkJobFilter) else f"yield.{jobs.params.yields}"


def done(job: JobComplete) -> JobResult:
    """What a completed job did, as its worker says.

    A job that found nothing it could read completes too, with the reason: it
    did no work, and fails the test by that reason.
    """
    if job.result is None or isinstance(job.result, JobDeclined):
        pytest.fail(f"the job did no work: {job.result}")
    return job.result


def resource_made_by(job: JobComplete) -> ResourceMade:
    """The resource a completed job made, as the record has it."""
    done(job)
    if not isinstance(job.made, ResourceMade):
        pytest.fail(f"the job made no resource: {job.made}")
    return job.made
