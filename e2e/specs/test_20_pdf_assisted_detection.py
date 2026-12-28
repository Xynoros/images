"""What a job finds in a PDF is stored at its place on the page, with the words that are there.

The worker reads the PDF's text, the model finds passages in it, and the
worker makes rectangles on the page of each (`FragmentSelector`, RFC 3778).

Two motivations, for the two shapes of body a detection makes: a comment, and
an entity type. The anchoring is the same (`annotation_of_span`), and what each
is in detail is held without a model: by the worker's conformance suite (its
`pdf` cases) and by the SDK's tests.

The model is a real one, so this asserts where a passage is, and never which
ones were found or how many.
"""

from collections.abc import Sequence

import pytest
from xynolog.annotations import annotation_exact_text, comment_text, entity_types
from xynolog.types import Annotation, CommentingJobParams, LinkingJobParams

from suite.anchored_text import extracted_text, rectangles_of
from suite.documents import CELLULAR_RESPIRATION, upload_copy
from suite.jobs import done
from suite.sign_in import Client

WIDTH, HEIGHT = 612, 792
"""The document's one page, in PDF points."""


def assert_anchored(annotations: Sequence[Annotation], text: str) -> None:
    """There are annotations, and each is on the page and quotes words the document has."""
    assert annotations, "the job stored annotations"
    for annotation in annotations:
        rectangles = rectangles_of(annotation)
        assert rectangles, f"{annotation.id} has a rectangle"
        for rectangle in rectangles:
            assert rectangle.page == 1
            assert rectangle.x >= 0
            assert rectangle.y >= 0
            assert rectangle.x + rectangle.width <= WIDTH
            assert rectangle.y + rectangle.height <= HEIGHT
        quoted = annotation_exact_text(annotation)
        assert quoted, f"{annotation.id} quotes its words"
        assert quoted in text


@pytest.mark.model
@pytest.mark.limit(150)
async def test_comments_on_a_pdf_are_stored_at_their_place_on_its_page(client: Client, other_client: Client) -> None:
    resource_id = await upload_copy(client, CELLULAR_RESPIRATION)
    anchored = await extracted_text(client, resource_id)

    # No density: a number for each 2000 words comes to nearly none of a document of 346. Without one the prompt lets the passage decide.
    done(await client.mark.delegate(resource_id, CommentingJobParams(motivation="commenting")))

    stored = await other_client.browse.annotations(resource_id).fresh()
    assert_anchored(stored, anchored.text)
    for annotation in stored:
        assert annotation.motivation == "commenting"
        assert comment_text(annotation)


@pytest.mark.model
@pytest.mark.limit(150)
async def test_references_in_a_pdf_are_stored_at_their_place_on_its_page(client: Client, other_client: Client) -> None:
    resource_id = await upload_copy(client, CELLULAR_RESPIRATION)
    anchored = await extracted_text(client, resource_id)

    # The document is dense in concepts (glucose, ATP, mitochondria), so an extraction reliably finds some.
    done(await client.mark.delegate(resource_id, LinkingJobParams(motivation="linking", entity_types=["Concept"])))

    stored = await other_client.browse.annotations(resource_id).fresh()
    assert_anchored(stored, anchored.text)
    for annotation in stored:
        assert annotation.motivation == "linking"
        assert entity_types(annotation) == ["Concept"]
