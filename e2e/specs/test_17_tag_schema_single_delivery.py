"""What every client is told is told once to a client that holds a resource.

A client's stream names the channels every client hears, and, for each
resource it holds, the channels of that resource's scope. A channel among both
would be subscribed to twice on one connection, once for everyone and once in
the scope, and its frames would have two ids, so the client could not know one
for a copy of the other. So `frame:tag-schema-added` must be on no resource's
scope. It would be delivered twice on any stream of a client that holds a
resource, and not only while a stream is handed over: what holds that is the
gateway's suite in Protocol, and the SDK's own tests.
"""

import asyncio
import time
from contextlib import suppress

from xynolog.bus import heard
from xynolog.channels import FRAME_TAG_SCHEMA_ADDED, MARK_ADDED
from xynolog.transport import Frame
from xynolog.types import AnnotationTarget, CreateAnnotationRequest, FrameRefusal, TagCategory, TagSchema, TextualBody

from suite.documents import PHOTOSYNTHESIS, upload_copy
from suite.sign_in import Client
from suite.waiting import within


def schema_called(name: str) -> TagSchema:
    """A schema that is registered and never used. Its id is new: one registered already changes nothing, and nothing is told."""
    return TagSchema(
        id=f"e2e-delivery-{name}-{time.time_ns()}",
        name=f"E2E Delivery Schema ({name})",
        description="Registered by the e2e suite to have one frame:tag-schema-added sent, and to count how often it is delivered.",
        domain="test",
        tags=[TagCategory(name="Marker", description="A placeholder: this schema is never applied, only registered.", examples=["n/a"])],
    )


def subject(frame: Frame | FrameRefusal) -> str:
    """The id of the schema or the annotation a frame tells of. One that was refused is in its place, as its refusal."""
    if frame.channel == FRAME_TAG_SCHEMA_ADDED.name:
        schema = heard(FRAME_TAG_SCHEMA_ADDED, frame)
        return str(schema) if isinstance(schema, FrameRefusal) else FRAME_TAG_SCHEMA_ADDED.event(schema.payload).schema_.id
    annotation = heard(MARK_ADDED, frame)
    return str(annotation) if isinstance(annotation, FrameRefusal) else MARK_ADDED.event(annotation.payload).annotation.id


async def test_a_client_that_holds_a_resource_is_told_once_of_a_new_tag_schema(client: Client, other_client: Client) -> None:
    resource_id = await upload_copy(client, PHOTOSYNTHESIS)

    async def comment(value: str) -> str:
        made = await other_client.mark.annotation(
            CreateAnnotationRequest(
                motivation="commenting",
                target=AnnotationTarget(source=resource_id),
                body=[TextualBody(type="TextualBody", value=value, purpose="commenting")],
            )
        )
        return made.annotation_id

    told: list[str] = []
    both = client.bus.frames_among({FRAME_TAG_SCHEMA_ADDED.name, MARK_ADDED.name})
    # An open query of the resource holds its scope, as an app that shows the resource does.
    async with client.browse.annotations(resource_id), both as frames:
        # The scope is on the stream once a comment is heard on it. One recorded before that is never sent on it, so
        # each ask records another.
        asked: set[str] = set()
        async with within(15, lambda: f"none of the comments {asked} is heard on the resource's scope"):
            while asked.isdisjoint(told):
                asked.add(await comment(f"Is the scope on the stream? ({len(asked) + 1})"))
                with suppress(TimeoutError):
                    async with asyncio.timeout(0.5):
                        while asked.isdisjoint(told):
                            told.append(subject(await anext(frames)))

        # One broadcast, then something later for everyone, and something later on the scope. Each keeps its own order
        # on the stream, so by then every copy of what is counted has been heard, and nothing need be waited out.
        counted, later = schema_called("counted"), schema_called("later")
        await other_client.frame.add_tag_schema(counted)
        await other_client.frame.add_tag_schema(later)
        last = {later.id, await comment("Later than the broadcast.")}
        async with within(15, lambda: f"of {last}, not all is heard: {told}"):
            while not last <= set(told):
                told.append(subject(await anext(frames)))

    assert told.count(counted.id) == 1, (
        "frame:tag-schema-added is delivered once to a client that holds a resource: never, when no client is told of it, "
        "and twice when it is on the resource's scope as well"
    )
