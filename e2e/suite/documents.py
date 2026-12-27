"""The documents the specs work on, and how a spec gets one.

Each spec uploads a copy of its own. An annotation's id is worked out from
what the annotation is, so a job run again over a resource it has annotated
already may record nothing new. On a copy no one else has, what a spec finds
is its own doing, on a knowledge base that is new or one that is years old.
"""

from collections.abc import Sequence
from dataclasses import dataclass
from pathlib import Path
from typing import Final
from uuid import uuid4

from xynolog.identifiers import ResourceId
from xynolog.media_types import storage_file_name
from xynolog.media_types_table import MEDIA_TYPES
from xynolog.transport import byte_source_of
from xynolog.types import PutBinaryRequest, SupportedMediaType

from suite.sign_in import Client

__all__ = [
    "CELLULAR_RESPIRATION",
    "LEGIBLE_SCAN",
    "PHOTOSYNTHESIS",
    "QUANTUM_COMPUTING",
    "SCANNED_BARS",
    "TEXT_AND_SCAN",
    "Document",
    "proposed_path",
    "upload_copy",
]

_KEPT: Final = Path(__file__).parents[1] / "documents"


@dataclass(frozen=True)
class Document:
    """What a spec uploads."""

    name: str
    media_type: SupportedMediaType
    content: bytes


def proposed_path(folder: str, title: str, media_type: SupportedMediaType) -> str:
    """Where an app proposes to put a resource, until a person says otherwise: in `folder`, under the name the SDK makes of its title."""
    row = next(row for row in MEDIA_TYPES if row.media_type == media_type)
    return f"{folder}/{storage_file_name(title, row)}"


async def upload_copy(client: Client, document: Document, entity_types: Sequence[str] = ()) -> ResourceId:
    """Upload a copy of `document`, under a name and at a place no other copy has, and give its id."""
    name = f"{document.name} {uuid4().hex[:8]}"
    made = await client.yield_.resource(
        PutBinaryRequest(
            name=name,
            storage_uri=f"file://{proposed_path('e2e', name, document.media_type)}",
            file=byte_source_of(document.content),
            format=document.media_type,
            language="en",
            entity_types=list(entity_types),
        )
    )
    return made.resource_id


PHOTOSYNTHESIS: Final = Document("Photosynthesis Overview", "text/plain", (_KEPT / "photosynthesis.txt").read_bytes())
"""Dense in concepts, so a model asked for them reliably finds some."""

QUANTUM_COMPUTING: Final = Document("Quantum Computing Primer", "text/plain", (_KEPT / "quantum-computing.txt").read_bytes())

CELLULAR_RESPIRATION: Final = Document("Cellular Respiration PDF", "application/pdf", (_KEPT / "cellular-respiration.pdf").read_bytes())
"""A single page (612 by 792) with a text layer: an essay on cellular
respiration of some 346 words, dense in concepts. It has enough prose that a
model asked to highlight or to comment reliably finds a passage, and one asked
for entities finds many.

Its font is the standard Helvetica (Type 1), and each line of its text is one
string drawn with `Tj`, moved to by `T*`."""

LEGIBLE_SCAN: Final = Document("Legible Scan PDF", "application/pdf", (_KEPT / "legible-scan.pdf").read_bytes())
"""A single scanned page that OCR reads: the words "RECOVERED FROM / THE
PIXELS", drawn from a real typeface at 110 points and flattened to a grayscale
image. No operator of it draws text, so OCR is the only way to read it, and it
reads it reliably: measured against a live Smelter, at 95.8 % mean confidence
with no word of low confidence, "RECOVERED FROM\\nTHE PIXELS" on every ingest.

`smelter/tools/fixtures/scripts/make-legible-scan.py` writes it."""

SCANNED_BARS: Final = Document("Scanned Smoke PDF", "application/pdf", (_KEPT / "scanned-bars.pdf").read_bytes())
"""A single scanned page (612 by 792) that OCR finds nothing in: its image is
dark bars. They are no glyphs on purpose, so a job on it declines, each time.

Words in a bitmap font would not do: such a font is no typeface, and OCR
misreads it (measured: "SCANNED" came back as "SCHMNE", at confidence 0). What
this document is for is that a scan nothing can be read from declines cleanly,
and adds no made-up annotation."""

TEXT_AND_SCAN: Final = Document("Hybrid Smoke PDF", "application/pdf", (_KEPT / "text-and-scan.pdf").read_bytes())
"""A page with a text layer, and a page that is only an image: one document
that takes the Smelter down both ways of reading a page. The first page is read
by its text layer, and the second goes to OCR. The Smelter's own tests hold how
the two are put together, against a recognizer that is played
(`packages/rust/pdf-text/tests/extraction.rs`); this carries it through a stack.

The second page's image is dark bars, no glyphs, as `SCANNED_BARS` has, so
that page comes back among the unread ones: what a real scan with a page
nobody can read comes to as well.

To make it again, draw these lines on a page of 612 by 792, the first with its
baseline at y=720 and each 20 points under the last, and put a 240 by 140 RGB
PNG of three dark bars over a second page of the same size:

    Hybrid Smoke PDF

    This page carries a genuine text layer. Cedar trees grow slowly in
    dry soil, and their roots hold the bank against spring flooding.
    The county surveyed the ridge in 1987 and again after the war."""
