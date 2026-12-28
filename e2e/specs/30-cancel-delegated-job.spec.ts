import { JobCancelledError } from '@xynolog/sdk';
import type { JobId, JobReply } from '@xynolog/core';
import { uploadCopy } from '../fixtures/documents';
import { buildLargeDocument } from '../fixtures/large-document';
import { test, expect } from '../fixtures/test';

/**
 * Cancelling a delegated job, end to end: the queue takes the request to stop
 * a running job, the job stops, and the delegation ends as cancelled.
 *
 * A running `mark` job stops after the piece it is working on, and its worker
 * then gives it back. The dispatcher announces the job, cancelled, which ends
 * the delegation. So between the request and the cancelled ending there is one
 * model call.
 *
 * ── DEFAULT OFF (@slow) ────────────────────────────────────────────────────
 *
 * Tagged `@slow`, so `npm test` leaves it out. Run it deliberately:
 *
 *     npm run test:slow -- -g "cancelling a delegated job"
 *
 * Why: the job must still be running when it is cancelled, so the
 * document is spec 21's chunk-forcing one (~400 KB, many pieces, about eight
 * minutes to annotate whole), and the job is cancelled after its first
 * report. A small document can finish before the cancellation takes effect,
 * and then the spec would prove nothing.
 */

test.describe('cancelling a delegated job', () => {
  test(
    'a running mark job is cancelled, and its delegation ends as cancelled',
    { tag: ['@slow'] },
    async ({ client }) => {
      test.setTimeout(900_000);

      const resourceId = await uploadCopy(client, {
        name: 'Cancel Doc',
        format: 'text/plain',
        bytes: Buffer.from(buildLargeDocument(400_000), 'utf-8'),
      });

      let jobId: JobId | undefined;
      let asked: Promise<JobReply> | undefined;
      const delegation = client.mark
        .delegate(resourceId, {
          motivation: 'linking',
          entityTypes: ['Concept'],
        })
        .run((job) => {
          jobId = job.metadata.id;
          // Its first report says it is on the first of many pieces.
          if (job.status === 'running' && 'percentage' in job.progress)
            asked ??= client.job.cancel(job.metadata.id);
        });

      await expect(delegation).rejects.toThrow(JobCancelledError);
      expect(await asked, 'the queue took the request').toMatchObject({
        accepted: true,
      });
      expect(await client.job.status(jobId!)).toMatchObject({
        status: 'cancelled',
      });
    },
  );
});
