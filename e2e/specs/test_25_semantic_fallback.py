"""A search that finds nothing by its words is answered by meaning, and says so.

Lexical search never reads a body: each term must be in a resource's name, its
storage URI or its entity types (`packages/rust/graph/src/listing.rs`, which
Neo4j states in Cypher). So a phrase of a body whose words are in none of
those finds nothing by its words, and any answer to it is the vector index's.
The index is only asked to find a passage that has the phrase in it. A test of
how well a model knows a paraphrase would hold the model, and fail with the
next one.

What only a stack shows: that a real embedding provider's vectors find
anything, that the store's passages come back as one entry for each resource,
and that the answer, its passage and its label cross the whole wire.

Not here, on purpose:

- that a search that finds something by its words embeds nothing is that
  nothing happens, which the Librarian's own tests see and a stack doesn't
  show;
- how similar is similar enough is tuned, and a test that held a number would
  change each time.
"""

from collections.abc import AsyncGenerator
from dataclasses import dataclass

import pytest
from xynolog.identifiers import ResourceId
from xynolog.types import MatchResourcesResponse

from suite.documents import Document, upload_copy
from suite.sign_in import Client, gateway, person, signed_in
from suite.waiting import eventually

INDEXED_WITHIN = 120
"""The Smelter cuts and embeds a resource after it is made, in its own time. No search finds it before."""

pytestmark = pytest.mark.limit(INDEXED_WITHIN + 60)

PHRASE = "chlorophyll absorbs light within the thylakoid membrane"
"""In the body as it stands here. No word of it is in the resource's name or in its storage URI, which is made from the name."""

BODY = (
    # So long an opening that a preview of the first 200 characters is none of the passage below.
    "This record is filed for archival purposes. The remainder of this document is organized as follows. Section headings are retained "
    "from the original filing and carry no substantive content. Routine administrative notes follow, and are of no analytical interest to "
    "the reader. "
    "Photosynthesis converts light energy into chemical energy. "
    f"In the light-dependent reactions, {PHRASE}, exciting electrons that enter the transport chain. "
    "The resulting gradient drives ATP synthase. Carbon fixation then proceeds in the stroma, independent of direct illumination."
)


@dataclass(frozen=True)
class Seeded:
    """The resource the tests of this module look for."""

    client: Client
    resource_id: ResourceId
    name: str

    async def found_by(self, text: str) -> MatchResourcesResponse:
        """What a search for `text` answers, once this resource is in it.

        And not once anything is: the index gives its best for any text, so
        the first answer has something in it, before the Smelter has read
        this resource at all.
        """
        return await eventually(
            self.client.match.resources(text).fresh,
            lambda answer: self.resource_id in [resource.id for resource in answer.resources],
            f"a search for {text!r} finds {self.resource_id}",
            seconds=INDEXED_WITHIN,
        )


@pytest.fixture(scope="module")
async def seeded() -> AsyncGenerator[Seeded]:
    async with signed_in(gateway(), person()) as client:
        resource_id = await upload_copy(client, Document("Ledger Entry", "text/plain", BODY.encode()))
        yield Seeded(client, resource_id, (await client.browse.resource(resource_id).fresh()).name)


async def test_a_search_for_its_name_finds_it(seeded: Seeded) -> None:
    """First, because it tells the rest apart: if this fails, the resource never arrived, and nothing is known of the fallback."""
    await seeded.found_by(seeded.name)


async def test_a_phrase_of_its_body_alone_finds_it(seeded: Seeded) -> None:
    await seeded.found_by(PHRASE)


async def test_its_entry_holds_the_passage_that_matched_and_not_its_opening(seeded: Seeded) -> None:
    answer = await seeded.found_by(PHRASE)
    found = next(resource for resource in answer.resources if resource.id == seeded.resource_id)
    passage = (found.model_extra or {}).get("content")
    assert isinstance(passage, str), "the entry has the passage that matched"
    assert passage != BODY[:200]
    assert "thylakoid" in passage or "Photosynthesis" in passage


async def test_each_answer_says_how_it_was_found(seeded: Seeded) -> None:
    """Both ways: one alone would pass where every answer is said to be by meaning."""
    assert (await seeded.found_by(PHRASE)).match_kind == "semantic"
    assert (await seeded.found_by(seeded.name)).match_kind == "lexical"
