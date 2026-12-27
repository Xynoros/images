"""The jobs a claim can name, and what is made of a job that did no work."""

import pytest
from xynolog.identifiers import JobId, ResourceId
from xynolog.types import (
    AnchoredTextJobDone,
    JobDeclined,
    MarkJobCompleteCommand,
    MarkJobDone,
    MarkJobFilter,
    MarkJobFilterParams,
    YieldJobCompleteCommand,
    YieldJobDone,
    YieldJobFilter,
    YieldJobFilterParams,
)

from suite.jobs import JOBS, READS_FILES, done, made, named


def completed(result: MarkJobDone | JobDeclined | None) -> MarkJobCompleteCommand:
    return MarkJobCompleteCommand(job_id=JobId("job-1"), job_type="mark", resource_id=ResourceId("r"), result=result)


def test_a_claims_filter_is_named_as_one_of_the_jobs() -> None:
    assert named(YieldJobFilter(job_type="yield", params=YieldJobFilterParams(yields="resource"))) == "yield.resource"
    reads = YieldJobFilterParams(yields="anchored-text", media_type="application/pdf")
    assert named(YieldJobFilter(job_type="yield", params=reads)) == READS_FILES
    assert named(MarkJobFilter(job_type="mark", params=MarkJobFilterParams(motivation="tagging"))) == "mark.tagging"
    assert {"yield.resource", "mark.tagging"} < JOBS


def test_a_job_that_did_its_work_gives_what_it_did() -> None:
    did = MarkJobDone(found=3, persisted=2)
    assert done(completed(did)) is did


@pytest.mark.parametrize("result", [None, JobDeclined(declined=True, reason="no-text-layer")])
def test_a_job_that_did_no_work_fails_the_test(result: JobDeclined | None) -> None:
    with pytest.raises(pytest.fail.Exception, match="the job did no work"):
        done(completed(result))


def yielded(result: YieldJobDone | AnchoredTextJobDone) -> YieldJobCompleteCommand:
    return YieldJobCompleteCommand(job_id=JobId("job-1"), job_type="yield", resource_id=ResourceId("r"), result=result)


def test_a_generation_gives_the_resource_it_made() -> None:
    resource = YieldJobDone(resource_id=ResourceId("made"), resource_name="A title", truncated=False, citations=0, citations_dropped=0)
    assert made(yielded(resource)) is resource


def test_a_job_that_yielded_a_text_made_no_resource() -> None:
    with pytest.raises(AssertionError, match="the job yielded no resource"):
        made(yielded(AnchoredTextJobDone(anchored_text="added")))
