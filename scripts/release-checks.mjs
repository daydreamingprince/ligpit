#!/usr/bin/env node
// Stops a release unless every needed check succeeded on the tagged commit.
// Reads check runs from stdin, one JSON object per line. The newest run of
// each check counts, and only GitHub Actions runs are looked at.

import { resolve } from 'node:path';
import { fileURLToPath } from 'node:url';
import process from 'node:process';
import { text } from 'node:stream/consumers';

export const REQUIRED_CHECKS = [
  'version',
  'macos',
  'windows',
  'cargo-deny',
  'cargo-deny-advisories',
  'notices',
];

/** Returns one line for each check that stops the release. */
export function failedChecks(runs) {
  const problems = [];
  for (const name of REQUIRED_CHECKS) {
    let newest = null;
    for (const run of runs) {
      if (run.name !== name || run.app?.slug !== 'github-actions') continue;
      if (newest === null || run.id > newest.id) newest = run;
    }
    if (newest === null) problems.push(`${name}: missing`);
    else if (newest.status !== 'completed') problems.push(`${name}: not finished`);
    else if (newest.conclusion !== 'success') problems.push(`${name}: ${newest.conclusion}`);
  }
  return problems;
}

async function main() {
  // Read as a stream: a synchronous read of a slow pipe fails with EAGAIN.
  const runs = (await text(process.stdin))
    .split('\n')
    .filter((line) => line.trim() !== '')
    .map((line) => JSON.parse(line));
  const problems = failedChecks(runs);
  if (problems.length > 0) {
    for (const problem of problems) console.error(`Release stopped: ${problem}`);
    process.exit(1);
  }
  console.log('All needed checks succeeded.');
}

if (process.argv[1] && resolve(process.argv[1]) === fileURLToPath(import.meta.url)) {
  await main();
}
