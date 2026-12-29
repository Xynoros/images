"""When a PDF's text is asked for, what a rectangle drawn on a page selects, and where an annotation is said to be."""

import asyncio
from collections.abc import Iterator, Mapping

import pytest
from pydantic import JsonValue
from xynolog.annotations import annotation_exact_text
from xynolog.channels import BRIDGED_CHANNELS
from xynolog.identifiers import AnnotationId, ResourceId
from xynolog.testing import FaultyTransport, GetAnchoredText, create_test_client
from xynolog.timing import ClientTiming
from xynolog.types import (
    AnchoredText,
    AnchoredTextAbsent,
    Annotation,
    AnnotationTarget,
    ExtractionDeclined,
    FragmentSelector,
    PdfCoordinate,
    PdfTextItem,
    Selector,
)

from suite.anchored_text import rectangles_of, selectors_at, settled_text
from suite.waiting import eventually

PDF = ResourceId("r1")

TWO_LINES = AnchoredText(
    text="Cedar trees\ngrow slowly",
    items=[
        PdfTextItem(start=0, end=5, page=1, x=72, y=700, width=30, height=12),
        PdfTextItem(start=6, end=11, page=1, x=106, y=700, width=28, height=12),
        PdfTextItem(start=12, end=16, page=1, x=72, y=680, width=26, height=12),
        PdfTextItem(start=17, end=23, page=1, x=102, y=680, width=36, height=12),
    ],
)


def annotation(selector: Selector | list[Selector] | None) -> Annotation:
    return Annotation(
        context="http://www.w3.org/ns/anno.jsonld",
        type="Annotation",
        id=AnnotationId("a1"),
        motivation="highlighting",
        target=AnnotationTarget(source=ResourceId("r1"), selector=selector),
        created="2026-12-27T00:00:00.000Z",
    )


async def test_the_text_of_a_pdf_is_asked_for_again_once_its_description_has_changed() -> None:
    names: Iterator[str] = iter(["Just uploaded", "Read by a worker"])

    def described(operation: str, _asked: Mapping[str, JsonValue]) -> JsonValue:
        assert operation == "browse:resource-requested"
        resource: JsonValue = {"@context": "https://schema.org/", "@id": PDF, "name": next(names), "representations": []}
        return {"resource": resource, "lastSequence": 1}

    async def times_asked() -> int:
        return len(made.content.calls)

    made = create_test_client(timing=ClientTiming(), transport=FaultyTransport(channels=BRIDGED_CHANNELS, make_response=described))
    made.content.seed_anchored_text(PDF, AnchoredTextAbsent(kind="not-yet"))
    async with made.client as client:
        reading = asyncio.create_task(settled_text(client, PDF))
        await eventually(times_asked, lambda times: times == 1, "the text is asked for", seconds=5)
        nothing_to_read = ExtractionDeclined(kind="declined", declined="no-text-layer")
        made.content.seed_anchored_text(PDF, nothing_to_read)
        client.browse.resource(PDF).invalidate()
        assert await reading == nothing_to_read
    assert made.content.calls == [GetAnchoredText(PDF)] * 2


def test_an_annotation_drawn_on_a_page_is_where_it_was_drawn_and_quotes_the_words_there() -> None:
    drawn = PdfCoordinate(page=1, x=70, y=698, width=66.5, height=16)
    made = annotation(selectors_at(TWO_LINES, drawn))
    assert rectangles_of(made) == [drawn]
    assert annotation_exact_text(made) == "Cedar trees"


def test_an_annotation_of_a_whole_resource_is_at_no_place_on_a_page() -> None:
    assert rectangles_of(annotation(None)) == []


def test_an_annotation_that_names_no_place_on_a_page_fails_the_test() -> None:
    recording = FragmentSelector(type="FragmentSelector", value="t=12.5,17")
    with pytest.raises(AssertionError, match=r"a1 names no place on a page: t=12\.5,17"):
        rectangles_of(annotation(recording))
