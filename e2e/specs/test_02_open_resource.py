"""Opening a resource: all that an app shows of one is asked for together, over one session, and each is answered.

What this guards against is an answer lost to the stream. Watching a
resource's live queries takes on the resource's scope, so the stream is handed
over to a new connection while those same queries wait for their answers. When
answers fell into that gap, the entity types stayed missing from an open
resource, with no error anywhere. Here, a query whose answer is lost shows
nothing, and fails the test.
"""

import asyncio

from suite.documents import PHOTOSYNTHESIS, upload_copy
from suite.sign_in import Client
from suite.waiting import shows


async def test_its_descriptor_content_and_annotations_and_the_entity_types_are_all_answered(client: Client, other_client: Client) -> None:
    # The other session's upload, so this one has seen nothing of it.
    resource_id = await upload_copy(other_client, PHOTOSYNTHESIS)

    descriptor = client.browse.resource(resource_id)
    annotations = client.browse.annotations(resource_id)
    entity_types = client.browse.entity_types()
    async with descriptor, annotations, entity_types:
        content, *_ = await asyncio.gather(
            client.browse.resource_content(resource_id),
            shows(descriptor, lambda resource: resource.id == resource_id, "the resource"),
            shows(annotations, lambda found: found == [], "that it has no annotations"),
            shows(entity_types, lambda types: "Concept" in types, "the entity type Concept"),
        )
    assert content == PHOTOSYNTHESIS.content.decode()
