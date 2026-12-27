"""The entity types of a knowledge base: those it begins with, and one a session adds.

- A default missing, or all of them: the Archivist did not seed the vocabulary
  at its start, or what it recorded did not reach the view that answers.
- The added type never shown: `frame:entity-type-added` does not reach the
  other session.
- The adding refused or not answered: the Archivist's own doing.

The added type stays in the knowledge base. It is named for the time, so that
a later run adds another.
"""

import time

from suite.sign_in import Client
from suite.vocabulary import DEFAULT_ENTITY_TYPES
from suite.waiting import shows


async def test_the_defaults_are_there_and_a_type_one_session_adds_reaches_anothers_open_query(client: Client, other_client: Client) -> None:
    entity_types = client.browse.entity_types()
    async with entity_types:
        await shows(entity_types, lambda types: set(DEFAULT_ENTITY_TYPES) <= set(types), f"all of {DEFAULT_ENTITY_TYPES}")

        added = f"E2E-{time.time_ns()}"
        await other_client.frame.add_entity_type(added)
        await shows(entity_types, lambda types: added in types, added)
