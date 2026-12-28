"""The worker's `/health`: what it says of each knowledge base and each engine, and that a job moves it.

A health answer that says `ok` whether or not the claims are moving makes a
hung worker invisible. Those who read it are no part of the worker: the image's
health check, `xynolog start`, and whoever asks it by hand. So its own tests
can't tell what a running stack serves, and this holds that to Protocol's
`WorkerHealth`. The shape is closed: nothing of the configuration beside which
the vitals are made, a provider's key among it, can be in an answer that is one.

Times are compared with the worker's own and never with this machine's: the
clocks of containers differ.

The worker asked is `local`, the knowledge base's own. A machine runs any
number of workers, and whichever is quickest takes a job, so `local` has to be
the one worker that is on here. When another did the job, this says so.

Which engine each job has is `test_18_engines`' matter.
"""

import re
from datetime import datetime

import httpx
import pytest
from xynolog.identity import kb_did
from xynolog.required import read_as, said
from xynolog.types import AgentSoftware, Engine, Fault, HighlightingJobParams, WorkerEngineHealth, WorkerHealth, WorkerKnowledgeBaseHealth

from suite.documents import Document, upload_copy
from suite.jobs import JOBS, READS_FILES, done, named
from suite.sign_in import Client, gateway
from suite.waiting import eventually


async def health_of(domain: str) -> WorkerKnowledgeBaseHealth:
    """What the worker `local` says of the knowledge base at `domain`, where it is working.

    It is at port 24100 of the gateway's host, where the launcher publishes it.
    """
    url = f"{gateway().protocol}://{gateway().host}:24100/health"
    async with httpx.AsyncClient() as http:
        answer = (await http.get(url)).raise_for_status()
    health = read_as(WorkerHealth, answer.content, WorkerHealth.model_validate)
    assert not isinstance(health, Fault), f"{url} is not a WorkerHealth: {said(health)}"
    (served,) = [each for each in health.knowledge_bases if each.domain == domain]
    assert served.state == "working", served
    return served


def by_engine(served: WorkerKnowledgeBaseHealth) -> dict[Engine, WorkerEngineHealth]:
    """The vitals of each engine, which is listed once."""
    assert served.engines is not None, "a worker that is working names its engines"
    listed = [(vitals.engine, vitals) for vitals in served.engines if vitals.engine is not None]
    engines = dict(listed)
    assert len(engines) == len(listed), "each engine is listed once"
    return engines


def at(time: str | None) -> datetime:
    assert time is not None
    return datetime.fromisoformat(time)


@pytest.mark.model
@pytest.mark.limit(120)
async def test_the_answer_is_the_contracts_and_one_real_job_moves_its_engines_vitals(client: Client) -> None:
    domain = (await client.browse.kb()).domain
    served = await health_of(domain)
    assert served.did is not None
    assert re.fullmatch(f"{re.escape(kb_did(domain))}:agents:[^:]+", served.did), "the worker is one agent of the knowledge base"
    for vitals in served.engines or []:
        does = {READS_FILES} if vitals.engine is None else JOBS
        assert {named(jobs) for jobs in vitals.jobs} <= does, f"{vitals.engine or 'what reads files'} claims jobs of its own kind"
    before = by_engine(served)
    highlighter, *_ = [engine for engine, vitals in before.items() if "mark.highlighting" in map(named, vitals.jobs)]

    resource_id = await upload_copy(
        client,
        Document(
            "Worker Vitals Lifecycle",
            "text/plain",
            b"Mitochondria generate ATP through oxidative phosphorylation. "
            b"The electron transport chain pumps protons across the inner membrane. "
            b"ATP synthase converts the proton gradient into chemical energy.",
        ),
    )
    outcome = done(await client.mark.delegate(resource_id, HighlightingJobParams(motivation="highlighting", source_language="en")))
    annotations = await eventually(
        client.browse.annotations(resource_id).fresh,
        lambda listed: len(listed) >= outcome.persisted,
        f"the job's {outcome.persisted} annotations are served",
        seconds=30,
    )
    for annotation in annotations:
        assert isinstance(annotation.generator, AgentSoftware)
        assert annotation.generator.id == served.did, (
            "another worker than `local` did the job, so its vitals say nothing of it: `xynolog worker list` shows the others, "
            "and `xynolog worker kb remove --worker <name>` switches one off here"
        )

    # The client hears that the job is complete at about the time the worker writes it down, in no order.
    async def vitals_now() -> dict[Engine, WorkerEngineHealth]:
        return by_engine(await health_of(domain))

    after = await eventually(
        vitals_now,
        lambda now: now[highlighter].jobs_completed > before[highlighter].jobs_completed and now[highlighter].active_job is None,
        f"{highlighter} has completed more than {before[highlighter].jobs_completed} jobs and holds none",
        seconds=30,
    )
    moved = after[highlighter]
    assert at(moved.last_finished_at) >= at(moved.last_claim_at), "the job was claimed, and then it was finished"
    if before[highlighter].last_finished_at is not None:
        assert at(moved.last_finished_at) > at(before[highlighter].last_finished_at)
    assert moved.last_activity_at is not None
    assert moved.last_queued_event_at is not None, "a claim follows the announcement of a job that waits"

    for engine in after.keys() & before.keys():
        assert after[engine].jobs_completed >= before[engine].jobs_completed, f"{engine}: a count since the worker started only grows"
