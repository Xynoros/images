"""The format a generation is asked for is the format of what it makes.

The other generations of the suite ask for none, and get Markdown. A plain
text that is really Markdown reads well enough, so only its descriptor tells.
A PDF is compiled by the worker from what the model wrote, and written again
when it doesn't compile: nowhere else does the suite do that.
"""

import time

import pytest
from xynolog.identifiers import ResourceId
from xynolog.types import GenerationJobParams, SupportedMediaType

from suite.documents import PHOTOSYNTHESIS, upload_copy
from suite.generated import assert_generated_at
from suite.jobs import resource_made_by
from suite.sign_in import Client


async def generated(client: Client, path: str, media_type: SupportedMediaType) -> ResourceId:
    """Have a resource made at `path`, in the format asked for."""
    context = await client.gather.resource(await upload_copy(client, PHOTOSYNTHESIS))
    params = GenerationJobParams(
        yields="resource", context=context, title="e2e-spec-26", storage_uri=f"file://{path}", output_media_type=media_type
    )
    return resource_made_by(await client.yield_.delegate(params)).resource_id


@pytest.mark.model
@pytest.mark.limit(180)
async def test_plain_text_is_made_as_plain_text_at_the_path_given(client: Client, other_client: Client) -> None:
    path = f"generated/e2e-26-{time.time_ns()}.txt"
    made = await generated(client, path, "text/plain")
    await assert_generated_at(other_client, made, path, "text/plain")


@pytest.mark.model
# Longer: a compilation comes after the model's answer, and another answer when it fails.
@pytest.mark.limit(240)
async def test_a_pdf_is_made_as_a_pdf_at_the_path_given(client: Client, other_client: Client) -> None:
    path = f"generated/e2e-26-{time.time_ns()}.pdf"
    made = await generated(client, path, "application/pdf")
    await assert_generated_at(other_client, made, path, "application/pdf")
    representation = await other_client.browse.resource_representation(made)
    assert representation.data.startswith(b"%PDF-"), "its bytes are a PDF, and not what one is compiled from"
