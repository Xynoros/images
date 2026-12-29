#!/usr/bin/env node
/**
 * The broker stays replaceable: the code that talks to NATS is the code that
 * implements an interface in front of it, and nothing else.
 *
 * The gateway reaches the broker through its signal plane (`SignalPlane` and
 * `SharedTable`, packages/rust/gateway-signal/src/lib.rs); the dispatcher's
 * handlers through `JobQueue` (packages/rust/dispatcher-handlers/src/queue.rs).
 * A module that used the NATS client beside them would tie the rest to the
 * broker, and nothing would say so. So the `async_nats` crate is named only in
 * the gateway's NATS plane, in the dispatcher's JetStream queue, and in
 * xynolog-core's broker helpers (its `nats` feature, which a crate must ask
 * for). packages/rust/scripts/check-dependency-boundaries.sh holds the crates
 * that must not link it, and that the gateway's binary alone links its plane.
 *
 * Production code only: a test may name the broker, and the conformance
 * suite's harness starts one. Each allowed file must still use it, so an entry
 * cannot outlive the implementation it was for.
 */
import { readFileSync } from 'node:fs';
import { join } from 'node:path';
import { fileURLToPath } from 'node:url';
import { repositoryFiles } from '../.github/scripts/checks/repository-files.mjs';
import { withoutComments } from '../.github/scripts/checks/source-text.mjs';

const ROOT = fileURLToPath(new URL('..', import.meta.url));

const rustSource = (file) => /^(?:[^/]+\/)+src\/.*\.rs$/.test(file);

const CLIENT = /\basync_nats\b/;
const ALLOWED = ['packages/rust/gateway-nats/src/lib.rs', 'packages/rust/dispatcher-jetstream/src/lib.rs', 'packages/rust/core/src/nats.rs'];

const tracked = repositoryFiles(ROOT);
const names = (file) => CLIENT.test(withoutComments(readFileSync(join(ROOT, file), 'utf8')));

const problems = [];
for (const file of tracked) {
  if (rustSource(file) && !ALLOWED.includes(file) && names(file)) problems.push(`${file} uses the async_nats crate, which only ${ALLOWED.join(' and ')} may`);
}
for (const file of ALLOWED) {
  if (!tracked.includes(file)) problems.push(`${file} is allowed the async_nats crate, and is gone`);
  else if (!names(file)) problems.push(`${file} is allowed the async_nats crate, and no longer uses it: drop it from the rule`);
}

if (problems.length > 0) {
  console.error('✗ lint:broker-boundary — the broker is reached around its interface:');
  for (const p of problems) console.error(`    ${p}`);
  console.error('  Reach the broker through SignalPlane/SharedTable (the gateway) or JobQueue (the dispatcher).');
  process.exit(1);
}
console.log('✓ lint:broker-boundary — async_nats only in the gateway\'s NATS plane, the dispatcher\'s JetStream queue and xynolog-core\'s broker helpers');
