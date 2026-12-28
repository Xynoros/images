"""A job on a scan nothing can be read from says so, and stores nothing.

A scan is read by OCR, and this is what comes of it when that finds nothing:

1. The job completes. It doesn't fail: nothing broke.
2. It says why, by a code an app words for its reader, and not as a job that
   did its work and found nothing.
3. No annotation is stored: none is made up over a text nobody read. This is
   the one that matters.

The scan is dark bars, which are no glyphs, so OCR finds nothing in it each
time. No model is asked: a job with nothing to read asks none.

This can't tell OCR that found nothing from OCR that never ran: the decline is
`no-text-layer` for both. A reader that can't decode a JPEG would decline every
real scan that way, and this would pass. That the engine runs is held by the
reader's own tests (`packages/rust/pdf-text/tests/extraction.rs`), and by
`test_23_pdf_anchored_text`, whose scan can be read.
"""

import pytest
from xynolog.types import CommentingJobParams, ExtractionDeclined, JobDeclined

from suite.anchored_text import settled_text
from suite.documents import SCANNED_BARS, upload_copy
from suite.sign_in import Client


@pytest.mark.limit(120)
async def test_the_job_completes_with_the_reason_and_stores_no_annotation(client: Client, other_client: Client) -> None:
    resource_id = await upload_copy(client, SCANNED_BARS)
    assert await settled_text(client, resource_id) == ExtractionDeclined(kind="declined", declined="no-text-layer")

    completion = await client.mark.delegate(resource_id, CommentingJobParams(motivation="commenting"))
    assert completion.result == JobDeclined(declined=True, reason="no-text-layer")

    assert await other_client.browse.annotations(resource_id).fresh() == []
