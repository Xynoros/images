#!/usr/bin/env node
/**
 * Every service image's NOTICE credits exactly the third-party components its
 * runtime stage ships — no fewer, no more.
 *
 * A NOTICE's component list restates, by hand, what the Dockerfile puts in the
 * image, and nothing kept the two in step. Both directions had drifted:
 * `tini` was installed by every service image and credited by none, and
 * the gateway's NOTICE kept crediting Git after the image stopped installing
 * it. Attribution that omits a shipped component is a licence obligation
 * unmet; attribution of one that is absent misdescribes the image.
 *
 * What an image ships is read from its Dockerfile's LAST stage — earlier
 * stages build and are discarded — and from the last stage of the Dockerfile
 * of the image of our own that one is FROM, built once
 * (scripts/image_arguments.py says which, from ci-images.json). A last stage
 * only copies: a RUN there could put something in the image that nothing here
 * reads, so it fails.
 *
 *   - the upstream image the runtime image is filled from: `alpine:<tag>` is
 *     Alpine Linux;
 *   - every package that image is filled with: each one named to `fill.sh` in
 *     the stage its last stage copies (shared/runtime/fill.sh, which fails the
 *     build where the image has a package that was not named);
 *   - every binary copied out of another image, `COPY --from=<stage>` where the
 *     stage is an upstream image and nothing else;
 *   - what a stage of the Dockerfile fetches, by a `fetch.sh` it runs, and the
 *     last stage copies from it (`COPY --from=<stage>`), named for that stage:
 *     the Worker's `pdfium` stage fetches PDFium (packages/rust/pdfium/fetch.sh),
 *     and its `tessdata-fast` stage Tesseract's language data
 *     (packages/rust/tesseract/fetch.sh).
 *     A `--from` naming any other build stage is not a component.
 *
 * What a NOTICE credits is its two-space-indented `<name> - <licence>` lines.
 * Names match on their first word, case-insensitively: `Typst (typesetting
 * compiler, …)` is `typst`.
 */
import { execFileSync } from 'child_process';
import { existsSync, readdirSync, readFileSync } from 'fs';
import { join, dirname } from 'path';
import { fileURLToPath } from 'url';

const ROOT = join(dirname(fileURLToPath(import.meta.url)), '..');
const IMAGES = ROOT;

const key = (name) => name.trim().toLowerCase().split(/[\s(]/)[0];

/** A Dockerfile's stages, each its text after FROM, in one line for each command. */
const stagesOf = (path) => readFileSync(join(ROOT, path), 'utf-8').replace(/\\\r?\n/g, ' ').split(/^FROM\s+/m).slice(1);

/** The name an upstream image is credited under: its repository's own. */
const creditedAs = (image) => key(image.split(':')[0].split('/').pop());

function shipped(service) {
  const { installs, base, stages: upstream } = JSON.parse(
    execFileSync('python3', ['-B', join(ROOT, 'scripts/image_arguments.py'), 'recipe', service], { encoding: 'utf-8', stdio: ['ignore', 'pipe', 'inherit'] }),
  );
  const out = new Set([creditedAs(base)]);
  for (const dockerfile of installs) {
    const stages = stagesOf(dockerfile);
    const last = stages[stages.length - 1];
    if (/^RUN\b/m.test(last)) throw new Error(`${dockerfile}'s last stage has a RUN, and what that adds to the image is read by nothing here`);
    const named = new Map(stages.flatMap((stage) => {
      const name = /^\S+\s+AS\s+([a-z][a-z0-9-]*)\s*$/m.exec(stage)?.[1];
      return name ? [[name, stage]] : [];
    }));

    for (const [, ref] of last.matchAll(/\bCOPY\s+--from=(\S+)/g)) {
      const stage = named.get(ref) ?? '';
      if (/^RUN\b.*\bfetch\.sh\b/m.test(stage)) out.add(key(ref));
      for (const [, args] of stage.matchAll(/^RUN\s+sh\s+\/fill\.sh\s+\S+([^&;\n]*)/gm)) {
        for (const word of args.trim().split(/\s+/)) out.add(key(word.replaceAll("'", '').split(':')[0]));
      }
      if (ref in upstream) out.add(creditedAs(upstream[ref]));
      if (ref.includes('/') || ref.includes(':')) out.add(creditedAs(ref));
    }
  }
  return out;
}

function credited(notice) {
  const out = new Set();
  for (const [, name] of notice.matchAll(/^ {2}(\S[^\n]*?) - [^\n]*License/gm)) out.add(key(name));
  return out;
}

const problems = [];
let checked = 0;
for (const image of readdirSync(IMAGES).sort()) {
  const dockerfile = join(IMAGES, image, 'Dockerfile');
  const notice = join(IMAGES, image, 'NOTICE');
  if (!existsSync(dockerfile) || !existsSync(notice)) continue;

  const ships = shipped(image);
  const credits = credited(readFileSync(notice, 'utf-8'));
  if (credits.size === 0) {
    problems.push(`${image}: could not read any component from its NOTICE`);
    continue;
  }
  checked++;
  for (const c of ships) if (!credits.has(c)) problems.push(`${image}/NOTICE does not credit "${c}", which the image ships`);
  for (const c of credits) if (!ships.has(c)) problems.push(`${image}/NOTICE credits "${c}", which the image does not ship`);
}

if (checked === 0) {
  console.error('✗ lint:notice — no <service>/ has both a Dockerfile and a NOTICE. Silence is not agreement.');
  process.exit(1);
}
if (problems.length > 0) {
  console.error('✗ lint:notice — a NOTICE disagrees with what its image ships:');
  for (const p of problems) console.error(`    ${p}`);
  console.error("  Credit what the last stages of the Dockerfile, and of the one it is FROM, put in the image, and nothing else.");
  process.exit(1);
}
console.log(`✓ lint:notice — ${checked} service images credit exactly what they ship`);
