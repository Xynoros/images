"""A running job that is cancelled stops, and its delegation ends as cancelled.

A `mark` job stops before its next piece, and its worker then cancels it. The
dispatcher says so on `job:conclude`, which ends the delegation. The job is
cancelled at its first report, which comes before its first piece. So the end
comes at once, or after that piece when the job had got to it.

The job must still be running when it is cancelled, so the document is the
400 KB of `test_21_large_document`: many pieces, and about eight minutes for
the whole. A small one can be done before the cancellation takes hold, and the
test would prove nothing.
"""

import pytest
from xynolog.errors import JobError
from xynolog.types import JobEventCreated, JobEventProgress, LinkingJobParams

from suite.documents import Document, upload_copy
from suite.large_document import large_document
from suite.sign_in import Client


@pytest.mark.slow
@pytest.mark.limit(900)
async def test_a_running_mark_job_is_cancelled_and_its_delegation_ends_as_cancelled(client: Client) -> None:
    resource_id = await upload_copy(client, Document("Cancel Doc", "text/plain", large_document(400_000).encode()))
    events = aiter(client.mark.delegate(resource_id, LinkingJobParams(motivation="linking", entity_types=["Concept"])))
    created = await anext(events)
    assert isinstance(created, JobEventCreated), "the queue names the job first"
    job_id = created.data.job_id

    accepted: list[bool] = []

    async def cancelled_at_its_first_report() -> None:
        async for event in events:
            # The report says it is running, with its many pieces ahead.
            if isinstance(event, JobEventProgress) and not accepted:
                accepted.append(await client.job.cancel(job_id))

    with pytest.raises(JobError) as ended:
        await cancelled_at_its_first_report()
    assert ended.value.code == "job.cancelled"
    assert accepted == [True], "the queue took the cancellation"
    assert (await client.job.status(job_id)).status == "cancelled"
