"""Delegated linking finds the references of a text, and they are stored.

A job's word is not enough: one completes for a worker that drops every entity
it extracted, as one that reads the model's answer as an empty list does. So
the annotations are read back, and by the other session. The worker's own
tests hold what it makes of an answer it can't read (`parser-cases` of
Protocol's `specs/src/worker`); this carries it through a stack.

The document is dense in concepts, so an extraction of Concept reliably finds
some. It may find no person or place there, and be right.
"""

from collections.abc import Sequence

import pytest
from xynolog.annotations import entity_types
from xynolog.types import Annotation, LinkingJobParams

from suite.documents import PHOTOSYNTHESIS, upload_copy
from suite.jobs import done
from suite.sign_in import Client
from suite.waiting import shows


def ids(annotations: Sequence[Annotation]) -> list[str]:
    return sorted(annotation.id for annotation in annotations)


@pytest.mark.model
@pytest.mark.limit(120)
async def test_references_of_the_entity_type_asked_for_are_stored_and_reach_an_open_query(client: Client, other_client: Client) -> None:
    resource_id = await upload_copy(client, PHOTOSYNTHESIS)
    annotations = client.browse.annotations(resource_id)
    async with annotations:
        await shows(annotations, lambda found: found == [], "that it has no annotations")

        done(await client.mark.delegate(resource_id, LinkingJobParams(motivation="linking", entity_types=["Concept"])))

        stored = await other_client.browse.annotations(resource_id).fresh()
        assert stored, "the job stored references"
        for annotation in stored:
            assert annotation.motivation == "linking"
            assert entity_types(annotation) == ["Concept"]
        # The query was open all along, and the job's events refreshed it.
        await shows(annotations, lambda found: ids(found) == ids(stored), "the references that were stored")
