"""A PDF of a typed page and a scanned one: the page nobody can read is named, and the typed one can be annotated.

Only here do a text layer and OCR share a document, so only here do offsets
have to be moved: what OCR reads is put after the text of the text layers, and
each word of those must still be where it was. When they move, every annotation
of the typed page quotes other words.

The reader's own tests hold how the two are put together
(`packages/rust/pdf-text/tests/extraction.rs`), against a recognizer that is
played, which is what lets them say what it read. This takes such a document
through a stack: read by a worker, added to its resource, annotated.

The scanned page is dark bars, so it is a page OCR finds nothing on, as a real
scan with a page nobody can read has. Nothing is asserted of what OCR reads:
words in a bitmap font would be misread, each time in another way.
"""

from typing import Final

import pytest
from xynolog.annotations import annotation_exact_text
from xynolog.types import AnnotationTarget, MarkAnnotationRequest, PdfCoordinate

from suite.anchored_text import extracted_text, selectors_at
from suite.documents import TEXT_AND_SCAN, upload_copy
from suite.sign_in import Client

DRAWN: Final = PdfCoordinate(page=1, x=60, y=622, width=480, height=110)
"""Well over the typed page's text, whose lines have their baselines at y 720 down to 640."""


@pytest.mark.limit(120)
async def test_the_scanned_page_is_named_as_unread_and_the_typed_one_can_be_annotated(client: Client, other_client: Client) -> None:
    resource_id = await upload_copy(client, TEXT_AND_SCAN)
    anchored = await extracted_text(client, resource_id)

    # Page 2 is named as one that nothing was read from, and all the text is page 1's.
    assert anchored.unread_pages == [2]
    assert {item.page for item in anchored.items} == {1}

    made = await client.mark.annotation(
        MarkAnnotationRequest(
            motivation="highlighting", target=AnnotationTarget(source=resource_id, selector=selectors_at(anchored, DRAWN))
        )
    )

    # Had the offsets moved, the quote would be other words, or none, with the rectangle still in its place.
    stored = await other_client.browse.annotation(resource_id, made.annotation_id).fresh()
    assert "genuine text layer" in annotation_exact_text(stored)
