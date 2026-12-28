"""What a rectangle drawn on a page selects, and where an annotation is said to be."""

import pytest
from xynolog.annotations import annotation_exact_text
from xynolog.identifiers import AnnotationId, ResourceId
from xynolog.types import AnchoredText, Annotation, AnnotationTarget, FragmentSelector, PdfCoordinate, PdfTextItem, Selector

from suite.anchored_text import rectangles_of, selectors_at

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
