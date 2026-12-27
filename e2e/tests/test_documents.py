"""The documents the specs upload, and where a copy goes."""

from collections.abc import Sequence
from pathlib import Path
from typing import Final

from pydantic import BaseModel

from suite import documents
from suite.documents import LEGIBLE_SCAN, Document, proposed_path

PROTOCOL: Final = Path(__file__).parents[2] / "protocol"


class _HeldBeside(BaseModel):
    legibleScan: str


class _ExtractionTable(BaseModel):
    """What this reads of the table of what a PDF's text comes to: where its documents are, and the name of one."""

    fixtures: str
    heldBeside: _HeldBeside


def every_document() -> Sequence[Document]:
    return [held for held in vars(documents).values() if isinstance(held, Document)]


def test_the_legible_scan_is_the_one_protocol_holds() -> None:
    table = _ExtractionTable.model_validate_json((PROTOCOL / "specs/src/smelter/extraction-cases.json").read_bytes())
    assert LEGIBLE_SCAN.content == (PROTOCOL / table.fixtures / table.heldBeside.legibleScan).read_bytes()


def test_every_document_kept_is_one_a_spec_can_upload() -> None:
    kept = sorted(path.read_bytes() for path in (Path(__file__).parents[1] / "documents").iterdir())
    assert sorted(document.content for document in every_document()) == kept
    for document in every_document():
        assert document.content.startswith(b"%PDF-") == (document.media_type == "application/pdf"), document.name


def test_the_path_proposed_is_named_for_the_title_and_the_format() -> None:
    assert proposed_path("generated", "Notes & Queries, no. 27", "text/markdown") == "generated/notes-queries-no-27.md"
