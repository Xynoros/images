"""A generation from a whole resource, whose context leaves out an entity type.

What only a stack shows: that recall reads a real vector index, that a gather
crosses a real bus, and that the resource made is recorded as what it is.
"""

import time

import pytest
from xynolog.annotations import body_source, target_selector
from xynolog.identifiers import ResourceId
from xynolog.types import GatheredContext, GenerationJobParams

from suite.documents import QUANTUM_COMPUTING, Document, upload_copy
from suite.generated import assert_generated_at
from suite.jobs import resource_made_by
from suite.sign_in import Client
from suite.waiting import eventually

EXCLUDED = "Event"
"""One of the default entity types, and what one of the copies below is tagged with."""


def recalled(context: GatheredContext) -> set[ResourceId]:
    """The resources a context recalls as similar to its focus."""
    return set() if context.semantic_context is None else {match.resource_id for match in context.semantic_context.similar}


@pytest.mark.model
@pytest.mark.limit(180)
async def test_a_gather_leaves_out_an_excluded_entity_type_and_a_resource_is_made_of_it(client: Client, other_client: Client) -> None:
    run = time.time_ns()
    # Three copies of one text, which names this run. Nothing is more similar to a text than the same text, so the
    # source recalls the other two before the copies earlier runs left, whatever the embedding model.
    text = Document(
        QUANTUM_COMPUTING.name,
        QUANTUM_COMPUTING.media_type,
        QUANTUM_COMPUTING.content + f"\nThis copy was made in run {run}.\n".encode(),
    )
    source = await upload_copy(client, text)
    plain = await upload_copy(client, text)
    tagged = await upload_copy(client, text, [EXCLUDED])

    # Both are recalled before anything is excluded: the Smelter has indexed them, so the one that is missing below
    # is missing because it was excluded.
    await eventually(
        lambda: client.gather.resource(source),
        lambda context: {plain, tagged} <= recalled(context),
        f"the source recalls {plain} and {tagged}",
        seconds=60,
    )

    context = await client.gather.resource(source, exclude_entity_types=[EXCLUDED])
    assert plain in recalled(context), "a resource of no excluded type"
    assert tagged not in recalled(context), "a resource of an excluded type"
    assert context.semantic_context is not None
    assert context.semantic_context.excluded_entity_types == [EXCLUDED], "the context says what was left out of it"

    path = f"generated/e2e-16-{run}.md"
    made = resource_made_by(
        await client.yield_.delegate(
            GenerationJobParams(yields="resource", context=context, title=f"e2e-spec-16-{run}", storage_uri=f"file://{path}")
        )
    )
    await assert_generated_at(other_client, made.resource_id, path, "text/markdown")

    # What the knowledge base records of where it came from: one link, from the source as a whole to what was made of it.
    (link,) = await other_client.browse.annotations(source).fresh()
    assert link.motivation == "linking"
    assert target_selector(link.target) is None
    assert body_source(link.body) == made.resource_id
