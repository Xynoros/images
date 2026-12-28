"""A PDF's anchored text: what a worker read of it, and what a rectangle on one of its pages selects."""

import pytest
from xynolog.anchored_text import anchored_text_checksum, text_under
from xynolog.annotations import pdf_fragment, pdf_rectangle, target_selector
from xynolog.identifiers import ResourceId
from xynolog.types import (
    AnchoredText,
    AnchoredTextAnswer,
    Annotation,
    ExtractedText,
    FragmentSelector,
    PdfCoordinate,
    Selector,
    TextQuoteSelector,
)

from suite.sign_in import Client
from suite.waiting import shows

__all__ = ["extracted_text", "rectangles_of", "selectors_at", "settled_text"]


async def settled_text(client: Client, resource_id: ResourceId) -> AnchoredTextAnswer:
    """What a worker made of a PDF, once it has read it: its text, or why it has none.

    The resource's description says when one is there, and an event brings it
    to a client that shows the resource. A job that finds none yet waits for
    it, so a spec that limits how long one takes on a PDF it has just uploaded
    asks for this first.
    """
    await shows(
        client.browse.resource(resource_id),
        lambda described: isinstance(anchored_text_checksum(described), str),
        "what a worker read of its PDF",
        seconds=90,
    )
    return await client.browse.resource_anchored_text(resource_id)


async def extracted_text(client: Client, resource_id: ResourceId) -> ExtractedText:
    """The text of a PDF that has one, with the place of each word."""
    answer = await settled_text(client, resource_id)
    if not isinstance(answer, ExtractedText):
        pytest.fail(f"the PDF has no text: {answer}")
    return answer


def selectors_at(anchored: AnchoredText, rectangle: PdfCoordinate) -> list[Selector]:
    """The selectors an app gives an annotation that a person draws on a page: the rectangle, and the words under it."""
    return [pdf_fragment(rectangle), TextQuoteSelector(type="TextQuoteSelector", exact=text_under(anchored, rectangle))]


def rectangles_of(annotation: Annotation) -> list[PdfCoordinate]:
    """Where an annotation is on the pages of a PDF. One that names no place there fails the test."""
    selector = target_selector(annotation.target)
    rectangles: list[PdfCoordinate] = []
    for each in selector if isinstance(selector, list) else [selector]:
        if isinstance(each, FragmentSelector):
            rectangle = pdf_rectangle(each)
            assert rectangle is not None, f"{annotation.id} names no place on a page: {each.value}"
            rectangles.append(rectangle)
    return rectangles
