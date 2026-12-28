"""A running job that is cancelled stops, and its delegation ends as cancelled.

A `mark` job stops before its next piece, and its worker then gives it back.
The dispatcher announces the job, cancelled, which ends the delegation. The stop
is asked for at the job's first report, which comes before its first piece. So
the end comes at once, or after that piece when the job had got to it.

The job must still be running when it is cancelled, so the document is the
400 KB of `test_21_large_document`: many pieces, and about eight minutes for
the whole. A small one can be done before the cancellation takes hold, and the
test would prove nothing.
"""

import pytest
from xynolog.errors import JobError
from xynolog.types import JobProgress, JobReply, JobRunning, LinkingJobParams

from suite.documents import Document, upload_copy
from suite.large_document import large_document
from suite.sign_in import Client


@pytest.mark.slow
@pytest.mark.limit(900)
async def test_a_running_mark_job_is_cancelled_and_its_delegation_ends_as_cancelled(client: Client) -> None:
    resource_id = await upload_copy(client, Document("Cancel Doc", "text/plain", large_document(400_000).encode()))
    replies: list[JobReply] = []

    async def cancelled_at_its_first_report() -> None:
        async for job in client.mark.delegate(resource_id, LinkingJobParams(motivation="linking", entity_types=["Concept"])):
            # The report says it is running, with its many pieces ahead.
            if isinstance(job, JobRunning) and isinstance(job.progress, JobProgress) and not replies:
                replies.append(await client.job.cancel(job.metadata.id))

    with pytest.raises(JobError) as ended:
        await cancelled_at_its_first_report()
    assert ended.value.code == "job.cancelled"
    (reply,) = replies
    assert reply.accepted, "the queue took the request"
    assert (await client.job.status(reply.job.metadata.id)).status == "cancelled"
