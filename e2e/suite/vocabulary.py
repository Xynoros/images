"""What a knowledge base's vocabulary holds from its first start."""

from typing import Final

__all__ = ["DEFAULT_ENTITY_TYPES"]

DEFAULT_ENTITY_TYPES: Final = (
    "Person",
    "Organization",
    "Location",
    "Event",
    "Concept",
    "Product",
    "Technology",
    "Date",
    "Author",
)
"""The entity types the Archivist seeds: Protocol's `specs/src/archivist/default-entity-types.json`, which `tests/test_vocabulary.py`
holds these to."""
