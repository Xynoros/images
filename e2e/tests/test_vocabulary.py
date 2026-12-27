"""The vocabulary a knowledge base begins with, held to Protocol's."""

from pathlib import Path

from xynolog.types import ArchivistDefaultEntityTypes

from suite.vocabulary import DEFAULT_ENTITY_TYPES

TABLE = Path(__file__).parents[2] / "protocol/specs/src/archivist/default-entity-types.json"


def test_the_default_entity_types_are_protocols() -> None:
    assert list(DEFAULT_ENTITY_TYPES) == ArchivistDefaultEntityTypes.model_validate_json(TABLE.read_bytes()).entity_types
