"""What refers to a resource is answered each time it is asked, in the seconds after an annotation is recorded on it.

In those seconds the record has just changed under each of its readers. So this
asks again and again, after each of several annotations. They differ: an
annotation's id is made from what it says, so one like another would record
nothing, and change nothing.
"""

import asyncio
from time import monotonic

import pytest
from xynolog.errors import XynologError
from xynolog.types import AnnotationTarget, CreateAnnotationRequest, TextualBody

from suite.documents import Document, upload_copy
from suite.sign_in import Client
from suite.waiting import eventually

ANNOTATIONS = 3
ASKED_EVERY = 0.05
ASKED_FOR = 2.5


@pytest.mark.limit(90)
async def test_it_is_answered_each_time_it_is_asked_after_each_annotation(client: Client) -> None:
    text = b"A resource whose view grows with each annotation recorded on it."
    resource_id = await upload_copy(client, Document("Referenced-by Doc", "text/plain", text))
    referring = client.gather.referenced_by(resource_id)

    # Answered once before there is any annotation: the view is there, and the Librarian has read it at its first length.
    async def answer() -> str:
        try:
            await referring.fresh()
        except XynologError as why:
            return str(why)
        return "answered"

    await eventually(answer, lambda said: said == "answered", "what refers to the resource is answered", seconds=30)

    for n in range(1, ANNOTATIONS + 1):
        await client.mark.annotation(
            CreateAnnotationRequest(
                motivation="commenting",
                target=AnnotationTarget(source=resource_id),
                body=[TextualBody(type="TextualBody", value=f"Comment {n} of {ANNOTATIONS}.", purpose="commenting")],
            )
        )
        recorded = monotonic()
        while (since := monotonic() - recorded) < ASKED_FOR:
            try:
                await referring.fresh()
            except XynologError as why:
                why.add_note(f"asked {since:.2f} s after annotation {n} was recorded")
                raise
            await asyncio.sleep(ASKED_EVERY)
