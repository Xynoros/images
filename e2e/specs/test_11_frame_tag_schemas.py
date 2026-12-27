"""A knowledge base's tag schemas are registered while it runs, and tag with what was registered.

One test walks the whole of it, and each part tells of another:

- The schema is missing from a fresh read: the Archivist did not write its
  view of the schemas.
- A fresh read has it and the other session's open query never does:
  `frame:tag-schema-added` does not reach that session.
- A job for a schema nobody registered is taken: the dispatcher, which looks
  the schema up when it makes the job, hides that it found none, or asks
  something else than the knowledge base. No worker has a schema of its own to
  fall back on.
- The tags name another schema, or none: the dispatcher did not hand the
  worker the schema it found, or the worker did not use it. A tag names its
  schema in one body and its category in another.

The schema stays registered. Its id is named for the time: a schema equal to
the one registered under its id changes nothing, and nothing would be told.

The tagging takes a model's whole answer. If the knowledge base's inference
provider doesn't answer, the test runs over its limit: the stack is broken,
and not the test.
"""

import re
import time

import pytest
from xynolog.annotations import tag_category, tag_schema_id
from xynolog.errors import BusRequestError
from xynolog.service_texts import dispatcher_messages_refusals_tag_schema_not_registered
from xynolog.types import TagCategory, TaggingJobParams, TagSchema

from suite.documents import QUANTUM_COMPUTING, upload_copy
from suite.jobs import done
from suite.sign_in import Client
from suite.waiting import shows


@pytest.mark.model
@pytest.mark.limit(120)
async def test_a_schema_is_registered_told_of_and_tagged_with_and_an_unknown_one_is_refused(client: Client, other_client: Client) -> None:
    schema = TagSchema(
        id=f"e2e-test-schema-{time.time_ns()}",
        name="E2E Test Schema",
        description=(
            "Schema registered + applied by the e2e suite to exercise the runtime registration round-trip. Categories chosen to match "
            'the content of its "Quantum Computing Primer" so the LLM has something to tag.'
        ),
        domain="test",
        tags=[
            TagCategory(
                name="Concept",
                description="A core theoretical idea introduced or defined in the text.",
                examples=[
                    "a qubit is the quantum analogue of a bit",
                    "superposition allows multiple states until measured",
                    "entanglement links the joint state of two qubits",
                ],
            ),
            TagCategory(
                name="Mechanism",
                description="A described physical process, operation, or measurement procedure.",
                examples=[
                    "measurement collapses the qubit to a basis state",
                    "operations on one entangled qubit affect the others",
                ],
            ),
        ],
    )
    categories = [category.name for category in schema.tags]

    schemas = other_client.browse.tag_schemas()
    async with schemas:
        # Answered before the registration, so what it shows after that it was told of.
        await shows(schemas, lambda registered: schema not in registered, "the schemas there were before")
        await client.frame.add_tag_schema(schema)
        assert schema in await client.browse.tag_schemas().fresh()
        await shows(schemas, lambda registered: schema in registered, "the schema that was added")

    resource_id = await upload_copy(client, QUANTUM_COMPUTING)
    unknown = "definitely-not-registered-schema-id"
    with pytest.raises(BusRequestError, match=re.escape(dispatcher_messages_refusals_tag_schema_not_registered(schema_id=unknown))):
        await client.mark.delegate(resource_id, TaggingJobParams(motivation="tagging", schema_id=unknown, categories=categories))

    done(await client.mark.delegate(resource_id, TaggingJobParams(motivation="tagging", schema_id=schema.id, categories=categories)))
    stored = await other_client.browse.annotations(resource_id).fresh()
    assert stored, "the job stored tags"
    for annotation in stored:
        assert annotation.motivation == "tagging"
        assert tag_schema_id(annotation) == schema.id
        assert tag_category(annotation) in categories
