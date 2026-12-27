"""A generation to the path an app proposes lands there.

The other generations of the suite make up a path, in letters no working tree
could mind. An app proposes one, until a person writes another: beside the
source, named for the title as the person wrote it. No worker falls back on
another place, so a proposal the knowledge base refuses would fail each
generation a person leaves as proposed, and no other test would see it.
"""

import time
from pathlib import PurePosixPath

import pytest
from xynolog.resources import primary_representation
from xynolog.types import GenerationJobParams

from suite.documents import PHOTOSYNTHESIS, proposed_path, upload_copy
from suite.generated import assert_generated_at
from suite.jobs import resource_made_by
from suite.sign_in import Client


@pytest.mark.model
@pytest.mark.limit(180)
async def test_a_title_as_a_person_writes_one_proposes_a_path_and_the_resource_is_there(client: Client, other_client: Client) -> None:
    source = await upload_copy(client, PHOTOSYNTHESIS)
    display = primary_representation(await client.browse.resource(source).fresh())
    assert display is not None
    assert display.storage_uri is not None
    folder = PurePosixPath(display.storage_uri.removeprefix("file://")).parent
    title = f"Où va l'énergie ? Notes & Queries, no. 27 ({time.time_ns()})"
    proposed = proposed_path(str(folder), title, "text/plain")

    context = await client.gather.resource(source)
    params = GenerationJobParams(
        yields="resource", context=context, title=title, storage_uri=f"file://{proposed}", output_media_type="text/plain"
    )
    made = resource_made_by(await client.yield_.delegate(params))

    assert made.resource_name == title, "the title is kept as it was written"
    await assert_generated_at(other_client, made.resource_id, proposed, "text/plain")
