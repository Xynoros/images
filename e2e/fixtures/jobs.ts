import type { components } from '@xynolog/core';

/**
 * What a completed job did. A job that found nothing it could read completes
 * too, with the reason: it did no work, and fails the test by that reason.
 */
export function doneBy<Done extends object>({
  result,
}: {
  result?: Done | components['schemas']['JobDeclined'];
}): Done {
  if (result === undefined || 'declined' in result) {
    throw new Error(`the job did no work: ${JSON.stringify(result)}`);
  }
  return result;
}

/** The resource a completed generation made. */
export function madeBy(
  completion: components['schemas']['YieldJobCompleteCommand'],
): components['schemas']['YieldJobDone'] {
  const done = doneBy(completion);
  if (!('resourceId' in done)) {
    throw new Error(`the job yielded no resource: ${JSON.stringify(done)}`);
  }
  return done;
}
