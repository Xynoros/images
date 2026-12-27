import {
  getAnnotationExactText,
  getFragmentSelector,
  getPrimaryRepresentation,
  getTargetSelector,
  parseFragmentSelector,
} from '@xynolog/core';
import { extractedText, selectorsOf } from '../fixtures/anchored-text';
import { LEGIBLE_SCAN_PDF, uploadCopy } from '../fixtures/documents';
import { test, expect } from '../fixtures/test';

/**
 * A rectangle drawn on a SCANNED page quotes the text the server recovered.
 *
 * An app reads no PDF's text itself: it draws the pages, and the text under a
 * rectangle comes from the anchored text a worker makes of the file once it is
 * there — by OCR for a scan, whose characters exist only as pixels. The text is
 * one of the resource's files. The job that makes it, the upload that adds it
 * and the description that names it meet only here: the text a worker really
 * read becomes a quote, and the quote is stored.
 *
 * NOTHING IS MOCKED, and the document is one made to be read. The unreadable
 * scan, and what is answered for it, is `22-pdf-scanned-decline.spec.ts`.
 */

/**
 * What the worker's OCR returns for the document. Asserted as two
 * high-confidence WORDS rather than the exact string: the document measures at
 * 95.8% mean confidence with 0 low-confidence words, but pinning punctuation
 * and line breaks would pin the engine's formatting rather than the seam.
 */
const QUOTE_WORDS = ['RECOVERED', 'PIXELS'];

/**
 * Over both lines, with margin: the OCR'd words occupy y=543..642 and
 * x=58..450 in PDF points (measured from the text the worker adds).
 */
const RECT = { page: 1, x: 40, y: 536, width: 430, height: 112 };

test.describe('scanned PDF annotations quote the text a worker read', () => {
  test('the text is a file of the resource, and a rectangle quotes it', async ({
    client,
    otherClient,
  }) => {
    test.setTimeout(120_000);

    const resourceId = await uploadCopy(client, LEGIBLE_SCAN_PDF);
    const anchored = await extractedText(client, resourceId);
    expect(anchored.method, 'the text exists only as pixels').toBe('ocr');

    // Another session's description names the text as a file of the resource,
    // read from the bytes its display has.
    const described = await otherClient.browse.resource(resourceId).fresh();
    const display = getPrimaryRepresentation(described);
    expect(display?.checksum, 'the display states its bytes').toBeDefined();
    const files = [described.representations].flat();
    expect(files.filter(({ rel }) => rel === 'anchored-text')).toEqual([
      expect.objectContaining({
        mediaType: 'application/vnd.xynolog.anchored-text+json',
        contentChecksum: display?.checksum,
      }),
    ]);

    const { annotationId } = await client.mark.annotation({
      motivation: 'highlighting',
      target: {
        type: 'SpecificResource',
        source: resourceId,
        selector: selectorsOf(anchored, RECT),
      },
    });

    // Read the STORED annotation the way any client would, over another
    // session.
    const stored = await otherClient.browse
      .annotation(resourceId, annotationId)
      .fresh();
    const quoted = getAnnotationExactText(stored).toUpperCase();
    for (const word of QUOTE_WORDS) {
      expect(
        quoted,
        `the quote carries "${word}" — text that exists ONLY in what OCR read`,
      ).toContain(word);
    }
    const place = getFragmentSelector(getTargetSelector(stored.target));
    expect(place && parseFragmentSelector(place.value)).toEqual(RECT);
  });
});
