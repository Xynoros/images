"""The jobs a worker takes, and what is made of a job that did no work or made no resource."""

import pytest
from xynolog.identifiers import ResourceId
from xynolog.types import (
    AnnotationsMade,
    JobComplete,
    JobDeclined,
    JobMade,
    JobResult,
    MarkJobDone,
    MarkJobFilter,
    MarkJobFilterParams,
    ResourceMade,
    YieldJobFilter,
    YieldJobFilterParams,
)

from suite.jobs import JOBS, READS_FILES, done, made, named


def completed(result: JobResult | None, made: JobMade | None = None) -> JobComplete:
    at = "2026-01-01T00:00:00Z"
    job = JobComplete.model_validate(
        {
            "status": "complete",
            "metadata": {
                "id": f"job-{0:032x}",
                "type": "mark",
                "userId": "did:web:kb.example:users:alice",
                "created": at,
                "revision": 3,
                "retryCount": 0,
                "maxRetries": 1,
            },
            "params": {"resourceId": "r", "motivation": "highlighting"},
            "attempt": 1,
            "holder": "did:web:kb.example:agents:worker",
            "startedAt": at,
            "progress": {},
            "completedAt": at,
        }
    )
    return job.model_copy(update={"result": result, "made": made})


def test_a_workers_filter_is_named_as_one_of_the_jobs() -> None:
    assert named(YieldJobFilter(job_type="yield", params=YieldJobFilterParams(yields="resource"))) == "yield.resource"
    reads = YieldJobFilterParams(yields="anchored-text", media_type="application/pdf")
    assert named(YieldJobFilter(job_type="yield", params=reads)) == READS_FILES
    assert named(MarkJobFilter(job_type="mark", params=MarkJobFilterParams(motivation="tagging"))) == "mark.tagging"
    assert {"yield.resource", "mark.tagging"} < JOBS


def test_a_job_that_did_its_work_gives_what_it_did() -> None:
    did = MarkJobDone(found=3)
    assert done(completed(did)) is did


@pytest.mark.parametrize("result", [None, JobDeclined(declined=True, reason="no-text-layer")])
def test_a_job_that_did_no_work_fails_the_test(result: JobDeclined | None) -> None:
    with pytest.raises(pytest.fail.Exception, match="the job did no work"):
        done(completed(result))


def test_a_generation_gives_the_resource_the_record_says_it_made() -> None:
    did = MarkJobDone(found=3)
    resource = ResourceMade(resource_id=ResourceId("made"), resource_name="Summary")
    assert made(completed(did, resource)) is resource
    for other in (None, AnnotationsMade(annotations=2)):
        with pytest.raises(pytest.fail.Exception, match="the job made no resource"):
            made(completed(did, other))
