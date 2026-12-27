"""The knowledge base's engines: each listed once, each job with one, and the one a worker's work names among them.

An app that lets a person choose who does a job asks for these. An engine is a
provider and a model, and nothing more: it is no principal, and has no
identity.

The Inference document gives each job one engine, and the list has each engine
once, so each job a claim can name is on exactly one entry. An entry with no
jobs is an engine that only the Librarian's actors ask.

The last part closes the loop. After a real job, each annotation it made names
its generator, the agent that did the work, and what the agent did it with: an
engine, which must be one of those listed. An engine that is used and not
listed is the difference between what is stated and what is done that this
looks for. The list is of the engines of the knowledge base's own worker,
`local`, and any other worker has its own: so `local` has to be the one worker
that is on here.

The suite's one user is an administrator. Nothing here asks for one: the
Archivist consults no roles.
"""

from collections import Counter

import pytest
from xynolog.operations import BROWSE_ENGINES_REQUESTED, LIMITS_OPERATIONS
from xynolog.transport import Frame
from xynolog.types import AgentSoftware, Annotation, FrameRefusal, HighlightingJobParams

from suite.documents import Document, upload_copy
from suite.jobs import JOBS, done, named
from suite.sign_in import Client
from suite.waiting import eventually


def by_agent(annotation: Annotation) -> bool:
    """Whether software made it, as a job's work is made."""
    return isinstance(annotation.generator, AgentSoftware)


@pytest.mark.model
@pytest.mark.limit(120)
async def test_each_engine_is_listed_once_and_the_one_a_workers_work_names_is_among_them(client: Client) -> None:
    # Everything the knowledge base answers with, as it came: the SDK leaves out of what it gives any member it doesn't know.
    said: list[Frame | FrameRefusal] = []
    readers = [client.transport.frames(asking.result.name) for asking in (BROWSE_ENGINES_REQUESTED, *LIMITS_OPERATIONS)]
    for reader in readers:
        reader.relay(said.append)
    entries = await client.browse.engines().fresh()
    assert BROWSE_ENGINES_REQUESTED.result.name in {frame.channel for frame in said}
    assert "apiKey" not in str(said), "no answer holds a provider's credentials"

    assert entries, "the Inference document states engines"
    for entry in entries:
        assert entry.engine.provider, "an engine names its provider"
        assert entry.engine.model, "an engine names its model"
    engines = {(entry.engine.provider, entry.engine.model) for entry in entries}
    assert len(engines) == len(entries), "each engine is listed once"
    assert Counter(named(jobs) for entry in entries for jobs in entry.jobs or []) == dict.fromkeys(JOBS, 1), "each job has one engine"

    resource_id = await upload_copy(
        client,
        Document(
            "Engine Attribution",
            "text/plain",
            b"Photosynthesis converts sunlight into chemical energy. "
            b"The Calvin cycle fixes carbon dioxide into glucose. "
            b"Chlorophyll absorbs red and blue light most strongly.",
        ),
    )
    done(await client.mark.delegate(resource_id, HighlightingJobParams(motivation="highlighting", source_language="en")))
    annotations = await eventually(
        client.browse.annotations(resource_id).fresh,
        lambda served: any(map(by_agent, served)),
        "an annotation that an agent made is served",
        seconds=30,
    )
    for annotation in annotations:
        if not isinstance(annotation.generator, AgentSoftware):
            continue
        assert ":agents:" in annotation.generator.id, "the generator is the agent that did the work"
        assert annotation.instrument is not None
        (used,) = annotation.instrument
        assert (used.provider, used.name) in engines, (
            "the work was done with one of the knowledge base's engines, unless another worker than its own did it: "
            f"{annotation.generator.id} did, and `xynolog worker list` shows which are on here"
        )
