"""Delegated annotating reads the whole of a large document.

A detection that sends a whole document in one call, under a fixed cap on what
the model writes, fails on any document with more to find than the cap holds,
and with nothing stored at all. A real one that did is a RFC of 170 KB
(`rfc793`). `test_06_assisted_reference` is the same work on a small document.

What a run walks depends on the provider. Each call is sized by the budget a
detection opens with (Protocol's `contract/WORKER-SERVICE.md`, D3 and D21;
`derive_detection_budget` in `packages/rust/worker-jobs/src/chunk_plan.rs`):

- a call's output is capped at what the provider writes in half the worker's
  ten minutes for a call: at the published rate where there is one (Anthropic,
  128,000 tokens an hour: 10,666 tokens), and at an assumed 108,000 an hour
  where there is none (Ollama: 9,000 tokens);
- its input is at first no more than half as much: at most some 21 KB on
  Anthropic and 18 KB on Ollama;
- each later piece is sized by what the ones before it came to.

Both documents of the linking tests are many times the first piece on either
provider. How many pieces there are is the document's and the model's matter,
and nothing here asks.

Each piece is a call of its own, one after another, so these take many
minutes: measured, 1.4 to 8 for 170 KB, and 7.8 for 400 KB. They run when
`-m slow` names them. A job reports at the end of each piece and while a call
is under way, and each report is logged: a job that hangs is seen to.
"""

import logging
import re
from collections.abc import Sequence

import pytest
from xynolog.annotations import target_selector
from xynolog.identifiers import ResourceId
from xynolog.namespaces.follow import Delegation
from xynolog.types import (
    Annotation,
    AssessingJobParams,
    CommentingJobParams,
    HighlightingJobParams,
    JobEventComplete,
    JobEventProgress,
    JobProgress,
    LinkingJobParams,
    MarkJobCompleteCommand,
    TextPositionSelector,
)

from suite.documents import Document, upload_copy
from suite.jobs import done
from suite.large_document import large_document
from suite.sign_in import Client
from suite.waiting import eventually

log = logging.getLogger(__name__)

pytestmark = [pytest.mark.slow, pytest.mark.limit(2700)]

CONCEPTS = LinkingJobParams(motivation="linking", entity_types=["Concept"])


async def followed(job: Delegation[MarkJobCompleteCommand]) -> list[JobProgress]:
    """What a job reported on its way to doing its work, each report logged as it comes."""
    reports: list[JobProgress] = []
    async for event in job:
        match event:
            case JobEventProgress(data=report):
                log.info("%s", report.model_dump_json(exclude_none=True))
                reports.append(report)
            case JobEventComplete(data=completion):
                log.info("done: %s", done(completion))
            case _:
                pass
    return reports


async def stored(client: Client, resource_id: ResourceId) -> Sequence[Annotation]:
    """The annotations of a resource, once it has any."""
    annotations = await eventually(client.browse.annotations(resource_id).fresh, bool, "annotations are stored", seconds=60)
    log.info("%d annotations stored", len(annotations))
    return annotations


async def test_linking_a_document_of_170_kb_stores_annotations(client: Client) -> None:
    text = large_document(170_000)
    assert len(text) >= 170_000, "the size of the document that failed"
    # Each place a concept is named is a span of its own, so how many there are is how much the model writes: fewer
    # would fit in one answer, and more is what no real document asks for.
    occurrences = len(re.findall(r"Section \d+\. Teams working on", text))
    log.info("%d characters name a concept %d times", len(text), occurrences)
    assert 150 < occurrences < 1000

    resource_id = await upload_copy(client, Document("Large Doc Linking", "text/plain", text.encode()))
    assert await client.browse.annotations(resource_id).fresh() == [], "a new resource has no annotations"

    await followed(client.mark.delegate(resource_id, CONCEPTS))

    assert "linking" in {annotation.motivation for annotation in await stored(client, resource_id)}


async def test_a_document_of_400_kb_is_read_in_more_than_one_piece(client: Client) -> None:
    # About twenty times the first piece on either provider.
    text = large_document(400_000)
    resource_id = await upload_copy(client, Document("Chunk Forcing Doc", "text/plain", text.encode()))

    reports = await followed(client.mark.delegate(resource_id, CONCEPTS))

    # The percentage counts entity types, of which there is one. What is found is a sum over the pieces, told after
    # each is stored: a single value would mean one piece.
    tallies = {report.entities_found for report in reports if report.entities_found}
    assert len(tallies) > 1, "more than one piece stored what it found"
    assert await stored(client, resource_id)


CLIPPED_AT = 8_000
"""How much of a document a prompt once held, for the three motivations below. The linking tests can't tell: their prompt is another."""

CLAIMS = (
    "Write amplification is the ratio of bytes physically written to bytes logically written; it is the single most important number "
    "when sizing an LSM tree.",
    "A read-your-writes guarantee is strictly weaker than linearizability, and conflating the two is the most common source of "
    "correctness bugs in replicated stores.",
    "Backpressure is not rate limiting: rate limiting sheds load at the edge, whereas backpressure propagates scarcity upstream so "
    "producers slow down.",
    "The cost of a cache miss is not the miss itself but the tail latency it introduces once the miss rate exceeds the downstream "
    "service's headroom.",
    "Idempotency keys must be scoped to the operation AND the actor; a globally scoped key silently collapses distinct requests from "
    "different callers.",
    "Compaction debt accumulates invisibly: a store can appear healthy for weeks and then degrade sharply once the merge scheduler "
    "falls behind arrivals.",
)


def barren_then_substantial() -> tuple[str, int]:
    """A text whose beginning has nothing worth annotating, and where its substance begins: past what a clipped prompt would hold."""
    text = ""
    section = 0
    while len(text) < 10_000:
        section += 1
        text += (
            f"The remainder of this document is organized as follows. Section {section} restates the structure described in the preceding "
            "section and introduces no new material. Readers already familiar with the organization of this document may proceed. "
            f"Section {section + 1} continues in the same manner.\n\n"
        )
    substance = len(text)
    for finding in range(24):
        text += (
            f"Finding {finding + 1}. {CLAIMS[finding % len(CLAIMS)]} This matters in practice because systems that ignore it fail in ways "
            "their dashboards do not show.\n\n"
        )
    return text, substance


def start_of(annotation: Annotation) -> int | None:
    """Where in the whole document an annotation's target begins."""
    selector = target_selector(annotation.target)
    selectors = selector if isinstance(selector, list) else [selector]
    return next((each.start for each in selectors if isinstance(each, TextPositionSelector)), None)


async def test_highlighting_commenting_and_assessing_read_past_the_first_8000_characters(client: Client) -> None:
    text, substance = barren_then_substantial()
    assert substance > CLIPPED_AT, "a prompt clipped there holds nothing worth annotating, so it would give nothing, and not only less"
    resource_id = await upload_copy(client, Document("Clip Boundary Doc", "text/plain", text.encode()))

    for job in (
        HighlightingJobParams(motivation="highlighting", source_language="en"),
        CommentingJobParams(motivation="commenting", source_language="en"),
        AssessingJobParams(motivation="assessing", source_language="en"),
    ):
        await followed(client.mark.delegate(resource_id, job))
        annotations = await client.browse.annotations(resource_id).fresh()
        starts = [start for each in annotations if each.motivation == job.motivation and (start := start_of(each)) is not None]
        log.info("%s: %d annotations, at %s", job.motivation, len(starts), sorted(starts))
        assert any(start > CLIPPED_AT for start in starts), f"{job.motivation} anchors where the substance is, past {substance}"
