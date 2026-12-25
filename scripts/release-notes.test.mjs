import test from 'node:test';
import assert from 'node:assert/strict';
import { mkdtempSync, rmSync, writeFileSync, readFileSync } from 'node:fs';
import { spawnSync } from 'node:child_process';
import { tmpdir } from 'node:os';
import { dirname, join, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';

import { ReleaseNotesError, releaseNotesForVersion } from './release-notes.mjs';

const repoRoot = resolve(dirname(fileURLToPath(import.meta.url)), '..');
const script = join(repoRoot, 'scripts', 'release-notes.mjs');

const SAMPLE = `# Changelog

Welcome.

## [Unreleased]

### Added

- Not shipped.

## [1.2.3] - 2026-12-22

Second release with **bold**, \`code\` and a [site](https://example.com).

### Added

**Filing**

- New filing.
- Keeps <b>literal</b> & safe.

### Known problems

- One problem.

### For developers

- Built with things.

## [1.2.2] - 2026-12-01

Old release.
`;

test('renders one version entry as Markdown with its intro, sections, groups and items', () => {
  const notes = releaseNotesForVersion(SAMPLE, '1.2.3');
  assert.equal(
    notes,
    `## Version 1.2.3 (2026-12-22)

Second release with **bold**, \`code\` and a [site](https://example.com).

### Added

**Filing**

- New filing.
- Keeps &lt;b&gt;literal&lt;/b&gt; &amp; safe.

### Known problems

- One problem.

### For developers

- Built with things.
`,
  );
});

test('keeps paragraphs in the version intro separated', () => {
  const text = `# Changelog

## [2.0.0] - 2027-01-01

First paragraph.

Second paragraph with a [link](https://example.com/a).

### Added

- One thing.
`;
  const notes = releaseNotesForVersion(text, '2.0.0');
  assert.match(notes, /First paragraph\.\n\nSecond paragraph with a \[link\]\(https:\/\/example\.com\/a\)\./);
});

test('ends the notes with the closing words of the entry', () => {
  const text = '# Changelog\n\n## [2.0.0] - 2027-01-01\n\n### Added\n\n- One thing.\n\nThank you.\n';
  assert.match(releaseNotesForVersion(text, '2.0.0'), /- One thing\.\n\nThank you\.\n$/);
});

test('refuses a version that has no entry', () => {
  assert.throws(
    () => releaseNotesForVersion(SAMPLE, '9.9.9'),
    (error) => {
      assert.ok(error instanceof ReleaseNotesError);
      assert.match(error.message, /no entry for version 9\.9\.9/);
      return true;
    },
  );
});

test('refuses a version entry with only a heading', () => {
  const text = `# Changelog

## [1.0.0] - 2026-12-22
`;
  assert.throws(
    () => releaseNotesForVersion(text, '1.0.0'),
    (error) => {
      assert.ok(error instanceof ReleaseNotesError);
      assert.match(error.message, /entry for version 1\.0\.0 is empty/);
      return true;
    },
  );
});

test('refuses a version entry whose sections have no items', () => {
  const text = `# Changelog

## [1.0.0] - 2026-12-22

### Added

### Fixed

**Filing**
`;
  assert.throws(
    () => releaseNotesForVersion(text, '1.0.0'),
    (error) => {
      assert.ok(error instanceof ReleaseNotesError);
      assert.match(error.message, /entry for version 1\.0\.0 is empty/);
      return true;
    },
  );
});

test('does not match the Unreleased section or a shorter version', () => {
  assert.throws(() => releaseNotesForVersion(SAMPLE, 'Unreleased'), ReleaseNotesError);
  assert.throws(() => releaseNotesForVersion(SAMPLE, '1.2'), ReleaseNotesError);
});

function withFixture(changelog, run) {
  const root = mkdtempSync(join(tmpdir(), 'ligpit-notes-'));
  try {
    if (changelog !== null) writeFileSync(join(root, 'CHANGELOG.md'), changelog);
    return run(root);
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
}

test('CLI writes notes for a tag to the requested file', () => {
  withFixture(SAMPLE, (root) => {
    const out = join(root, 'notes.md');
    const result = spawnSync(
      process.execPath,
      [script, '--root', root, '--tag', 'v1.2.3', '--out', out],
      { encoding: 'utf8' },
    );
    assert.equal(result.status, 0, result.stderr);
    assert.equal(readFileSync(out, 'utf8'), releaseNotesForVersion(SAMPLE, '1.2.3'));
  });
});

test('CLI stops with a non-zero exit when the tag has no changelog entry', () => {
  withFixture(SAMPLE, (root) => {
    const result = spawnSync(
      process.execPath,
      [script, '--root', root, '--tag', 'v9.9.9'],
      { encoding: 'utf8' },
    );
    assert.notEqual(result.status, 0);
    assert.match(result.stderr, /no entry for version 9\.9\.9/);
  });
});

test('CLI stops with a non-zero exit when the tag entry is empty', () => {
  withFixture('# Changelog\n\n## [1.0.0] - 2026-12-22\n', (root) => {
    const result = spawnSync(
      process.execPath,
      [script, '--root', root, '--tag', 'v1.0.0'],
      { encoding: 'utf8' },
    );
    assert.notEqual(result.status, 0);
    assert.match(result.stderr, /is empty/);
  });
});

test('CLI refuses a tag that is not a v-prefixed semantic version', () => {
  withFixture(SAMPLE, (root) => {
    for (const tag of ['1.2.3', 'v1.2', '--help']) {
      const result = spawnSync(
        process.execPath,
        [script, '--root', root, '--tag', tag],
        { encoding: 'utf8' },
      );
      assert.notEqual(result.status, 0, `expected ${tag} to fail`);
      assert.match(result.stderr, /tag/);
    }
  });
});

test('CLI writes notes to stdout when there is no output file', () => {
  withFixture(SAMPLE, (root) => {
    const result = spawnSync(
      process.execPath,
      [script, '--root', root, '--tag', 'v1.2.2'],
      { encoding: 'utf8' },
    );
    assert.equal(result.status, 0, result.stderr);
    assert.match(result.stdout, /## Version 1\.2\.2 \(2026-12-01\)/);
    assert.match(result.stdout, /Old release\./);
  });
});

test('a released 0.1.0 entry does not say there is nothing to download', () => {
  const text = `# Changelog

## [Unreleased]

**There is nothing to download yet.**

## [0.1.0] - 2027-01-01

The first version you can download.

### Added

- Filing.
`;
  const notes = releaseNotesForVersion(text, '0.1.0');
  assert.match(notes, /The first version you can download\./);
  assert.doesNotMatch(notes, /nothing to download/i);
});

test('an entry that still says there is nothing to download stops the release', () => {
  const invented = `# Changelog

## [9.9.9] - 2026-12-01

**There is nothing to download yet.** This is what already works.

### Added

- An invented feature.
`;
  assert.throws(() => releaseNotesForVersion(invented, '9.9.9'), {
    name: 'ReleaseNotesError',
    message: /nothing to download/,
  });
});
