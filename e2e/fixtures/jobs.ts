import { MARK_MOTIVATIONS } from '@xynolog/core';
import type {
  JobComplete,
  JobFilter,
  JobResult,
  ResourceMade,
} from '@xynolog/core';

/**
 * What a completed job did, as its worker says. A job that found nothing it
 * could read completes too, with the reason: it did no work, and fails the
 * test by that reason.
 */
export function doneBy({ result }: JobComplete): JobResult {
  if (result === undefined || 'declined' in result) {
    throw new Error(`the job did no work: ${JSON.stringify(result)}`);
  }
  return result;
}

/** The resource a completed job made, as the record has it. */
export function resourceMadeBy(job: JobComplete): ResourceMade {
  doneBy(job);
  if (job.made === undefined || !('resourceName' in job.made)) {
    throw new Error(`the job made no resource: ${JSON.stringify(job.made)}`);
  }
  return job.made;
}

/** A job a worker takes, in words: `mark.<motivation>`, or `yield.<yields>`. */
export const named = (filter: JobFilter): string =>
  filter.jobType === 'mark'
    ? `mark.${filter.params.motivation}`
    : `yield.${filter.params.yields}`;

/** Every job that is done with a model, as [`named`] says it. */
export const MODEL_JOBS = [
  ...MARK_MOTIVATIONS.map((motivation) => `mark.${motivation}`),
  'yield.resource',
];

/** Every job there is, as [`named`] says it: a file's text is read with no model. */
export const JOBS = [...MODEL_JOBS, 'yield.anchored-text'];
