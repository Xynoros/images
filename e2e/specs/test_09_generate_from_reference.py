"""A generation from a reference that links to nothing yet makes a resource, and the reference then links to it.

What usually breaks a generation comes after it is dispatched: when the worker
uploads what the model wrote. So the test waits for the job to complete, which
takes a model's whole answer, and a job that fails for good fails the test with
its own error. If the knowledge base's inference provider doesn't answer, the
test runs over its limit: the stack is broken, and not the test.
"""

import time

import pytest
from xynolog.annotations import body_source
from xynolog.types import (
    AnnotationTarget,
    GenerationJobParams,
    MarkAnnotationRequest,
    TextPositionSelector,
    TextQuoteSelector,
    TextualBody,
)

from suite.documents import PHOTOSYNTHESIS, upload_copy
from suite.generated import assert_generated_at
from suite.jobs import resource_made_by
from suite.sign_in import Client

QUOTED = "Calvin cycle"
"""What the reference quotes. The document has it once."""


@pytest.mark.model
@pytest.mark.limit(120)
async def test_it_makes_a_resource_at_the_path_given_and_the_reference_links_to_it(client: Client, other_client: Client) -> None:
    # A reference that links to nothing yet.
    resource_id = await upload_copy(client, PHOTOSYNTHESIS)
    start = PHOTOSYNTHESIS.content.decode().index(QUOTED)
    marked = await client.mark.annotation(
        MarkAnnotationRequest(
            motivation="linking",
            target=AnnotationTarget(
                type="SpecificResource",
                source=resource_id,
                selector=[
                    TextPositionSelector(type="TextPositionSelector", start=start, end=start + len(QUOTED)),
                    TextQuoteSelector(type="TextQuoteSelector", exact=QUOTED),
                ],
            ),
            body=[TextualBody(type="TextualBody", value="Concept", purpose="tagging")],
        )
    )

    # Its context, and a generation from it.
    gathered = await client.gather.annotation(resource_id, marked.annotation_id)
    run = time.time_ns()
    path = f"generated/e2e-09-{run}.md"
    made = resource_made_by(
        await client.yield_.delegate(
            GenerationJobParams(yields="resource", context=gathered.response, title=f"e2e-spec-09-{run}", storage_uri=f"file://{path}")
        )
    )
    await assert_generated_at(other_client, made.resource_id, path, "text/markdown")

    # The upload names the reference, and the Archivist records the reference's link before it answers the upload.
    # So once the job is complete there is nothing left to wait for.
    reference = await other_client.browse.annotation(resource_id, marked.annotation_id).fresh()
    assert body_source(reference.body) == made.resource_id, "the reference links to what was generated from it"
