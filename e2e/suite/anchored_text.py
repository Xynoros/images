"""A PDF's anchored text: what a worker read of it, and what a rectangle on one of its pages selects."""

import pytest
from xynolog.anchored_text import text_under
from xynolog.annotations import pdf_fragment, pdf_rectangle, target_selector
from xynolog.client import XynologClient
from xynolog.identifiers import ResourceId
from xynolog.transport import Transport
from xynolog.types import (
    AnchoredText,
    AnchoredTextAbsent,
    AnchoredTextAnswer,
    Annotation,
    CacheStateFailed,
    CacheStateReady,
    ExtractedText,
    FragmentSelector,
    PdfCoordinate,
    Selector,
    TextQuoteSelector,
)

from suite.sign_in import Client
from suite.waiting import within

__all__ = ["extracted_text", "rectangles_of", "selectors_at", "settled_text"]


async def settled_text(client: XynologClient[Transport], resource_id: ResourceId) -> AnchoredTextAnswer:
    """What a worker made of a PDF, once it has read it: its text, or why it has none.

    The text is one of the resource's files, so an event changes the resource's
    description as a worker adds it. It is asked for as the description is
    first shown and at each change, and never in between. A job that finds none
    yet waits for it, so a spec that limits how long one takes on a PDF it has
    just uploaded asks for this first.
    """
    not_yet = AnchoredTextAbsent(kind="not-yet")
    async with within(90, lambda: "after 90 s no worker has read the PDF"), client.browse.resource(resource_id) as descriptions:
        async for description in descriptions:
            match description:
                case CacheStateReady():
                    answer = await client.browse.resource_anchored_text(resource_id)
                    if answer != not_yet:
                        return answer
                case CacheStateFailed(error=error):
                    raise error
                case _:
                    pass
    pytest.fail("the client closed before a worker had read the PDF")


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
