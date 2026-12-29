"""Two workers at one knowledge base: each does what is asked of it, and one that is gone gives back what it held.

A job is its holder's alone to end, and no clock takes one back. So a worker
that dies holds its job until it is there again, or until the launcher
switches it off: that gives the job back, in the worker's name, before its
account is locked. No test here can switch a worker off or kill one. Each is
run by itself, by name, and what comes before it is done from outside, in this
order:

1. A second worker is switched on beside `local`, with another model:
   `test_each_of_two_workers_does_the_job_asked_of_it`.
2. `local` is switched off: `test_the_second_takes_a_job_and_holds_it`.
3. The second is killed, and then switched off:
   `test_the_job_of_a_worker_switched_off_waits_again`.
4. `local` is switched on: `test_local_does_the_job_that_was_given_back`.

The knowledge base has no other job that is not over.
"""

from collections.abc import Sequence

import pytest
from xynolog.identifiers import ResourceId, UserId
from xynolog.types import (
    AgentSoftware,
    Annotation,
    AnnotationsMade,
    HighlightingJobParams,
    Job,
    JobComplete,
    JobListRequest,
    JobPending,
    JobRunning,
    JobWorker,
    LinkingJobParams,
    MarkJobDescription,
)

from suite.documents import Document, upload_copy
from suite.jobs import done
from suite.large_document import large_document
from suite.sign_in import Client
from suite.waiting import eventually
from suite.workers import local_worker

pytestmark = pytest.mark.workers


async def with_engines(client: Client) -> dict[UserId, list[JobWorker]]:
    """Each account here whose workers do jobs with a model, with those workers."""
    accounts = await client.job.workers()
    each = {account.account: [worker for worker in account.workers if worker.engine is not None] for account in accounts}
    return {account: workers for account, workers in each.items() if workers}


async def made_by(client: Client, resource_id: ResourceId, job: JobComplete) -> Sequence[Annotation]:
    """The annotations of a resource, once there are as many as the record says `job` made."""
    count = job.made.annotations if isinstance(job.made, AnnotationsMade) else 0
    return await eventually(
        client.browse.annotations(resource_id).fresh,
        lambda served: len(served) >= count,
        f"the job's {count} annotations are served",
        seconds=30,
    )


async def unfinished(client: Client) -> Job:
    """The one job here that waits or is held."""
    jobs: list[Job] = []
    page = await client.job.list(JobListRequest(limit=100))
    jobs += page.jobs
    while page.next is not None:
        page = await client.job.list(JobListRequest(limit=100, after=page.next))
        jobs += page.jobs
    (job,) = [job for job in jobs if isinstance(job, JobPending | JobRunning)]
    return job


@pytest.mark.limit(300)
async def test_each_of_two_workers_does_the_job_asked_of_it(client: Client) -> None:
    workers = await with_engines(client)
    assert len(workers) == 2, workers
    assert await local_worker(client) in workers
    engines = {
        account: {(worker.engine.provider, worker.engine.model) for worker in each if worker.engine is not None}
        for account, each in workers.items()
    }
    first, second = engines.values()
    assert not first & second, "each has a model of its own, so that what did a job is seen"

    for account in workers:
        resource_id = await upload_copy(
            client,
            Document(
                "Asked By Name",
                "text/plain",
                b"Photosynthesis converts sunlight into chemical energy. "
                b"The Calvin cycle fixes carbon dioxide into glucose. "
                b"Chlorophyll absorbs red and blue light most strongly.",
            ),
        )
        highlighting = HighlightingJobParams(motivation="highlighting", source_language="en")
        job = await client.mark.delegate(resource_id, highlighting, asked_of=account)
        done(job)
        assert job.holder == account
        # A small model may find nothing, and the job is done all the same.
        for annotation in await made_by(client, resource_id, job):
            assert isinstance(annotation.generator, AgentSoftware)
            assert annotation.generator.id == account
            assert annotation.instrument is not None
            (used,) = annotation.instrument
            assert (used.provider, used.name) in engines[account]


@pytest.mark.limit(120)
async def test_the_second_takes_a_job_and_holds_it(client: Client) -> None:
    (second,) = await with_engines(client)
    # Many pieces, so that the worker still has it when it is killed.
    resource_id = await upload_copy(client, Document("Given Back", "text/plain", large_document(400_000).encode()))
    linking = LinkingJobParams(motivation="linking", entity_types=["Concept"])
    asked = await client.job.create(MarkJobDescription(job_type="mark", resource_id=resource_id, params=linking))
    held = await eventually(
        lambda: client.job.status(asked.metadata.id),
        lambda job: isinstance(job, JobRunning),
        "somebody holds the job",
        seconds=60,
    )
    assert isinstance(held, JobRunning)
    assert held.holder == second


async def test_the_job_of_a_worker_switched_off_waits_again(client: Client) -> None:
    assert await with_engines(client) == {}, "neither worker takes jobs here"
    job = await unfinished(client)
    assert isinstance(job, JobPending), job
    assert job.last_attempt is not None
    assert job.last_attempt.error is None, "it was given back, and did not fail"


@pytest.mark.limit(2700)
async def test_local_does_the_job_that_was_given_back(client: Client) -> None:
    local = await local_worker(client)
    given_back = await unfinished(client)
    ended = await eventually(
        lambda: client.job.status(given_back.metadata.id),
        lambda job: not isinstance(job, JobPending | JobRunning),
        "the job is over",
        seconds=2640,
    )
    assert isinstance(ended, JobComplete), ended
    done(ended)
    assert ended.holder == local
