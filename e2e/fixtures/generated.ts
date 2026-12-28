import { expect } from '@playwright/test';
import { getPrimaryMediaType, getStorageUri } from '@xynolog/core';
import type { SupportedMediaType } from '@xynolog/core';
import type { ResourceId, XynologClient } from '@xynolog/sdk';

/**
 * Asserts that a generated resource is where its job was told to put it, in
 * the format it was told to write.
 *
 * That a job is complete proves its worker finished; it does not prove what the
 * worker wrote. A worker that makes the filename from the title and discards
 * `storageUri` completes its job too. So the resource is read back, by the id
 * the job was completed with, over another session than the one that asked.
 */
export async function expectGeneratedAt(
  reader: XynologClient,
  resourceId: ResourceId,
  storagePath: string,
  mediaType: SupportedMediaType,
): Promise<void> {
  const descriptor = await reader.browse.resource(resourceId).fresh();
  expect(
    getStorageUri(descriptor),
    'the artifact landed at the path the job was given, not one made from its title',
  ).toBe(`file://${storagePath}`);
  expect(
    getPrimaryMediaType(descriptor),
    'the descriptor states the format the job was asked for',
  ).toBe(mediaType);
}
