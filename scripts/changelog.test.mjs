import test from 'node:test';
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { spawnSync } from 'node:child_process';
import { dirname, join, resolve } from 'node:path';
import { fileURLToPath, pathToFileURL } from 'node:url';

import { ChangelogError, compareSemver, parseChangelog } from './changelog.mjs';

const repoRoot = resolve(dirname(fileURLToPath(import.meta.url)), '..');

const DETAILED_SAMPLE = `# What's new in Ligpit

Every change in plain words. Version numbers follow [Semantic Versioning](https://semver.org/spec/v2.0.0.html), and the layout follows [Keep a Changelog](https://keepachangelog.com/en/1.1.0/).

## [Unreleased]

**There is nothing to download yet.** This is what already works in the source code and will be in the first version, 0.1.0.

### Added

**Filing**

- One.
- Two.
- Three.
- Filed papers like \`Receipts/2026/2026-12-18_Fennel-and-Rye_receipt.png\` stay readable.
- Five.
- Six.

**Finding**

- One.
- Two.
- Three.

**Your folder**

- One.
- Two.

**The app itself**

- One.
- Two.
- Three.
- Four.

### Known problems

- One problem.
- Another problem.

### For developers

- Built with things.
- See \`docs/licenses/\`.
- Tested.

[Unreleased]: https://github.com/daydreamingprince/ligpit/commits/main
`;

const SAMPLE = `# Changelog

Welcome to the sample.

## [0.2.0] - 2026-12-20

Second release with **bold**, \`code\` and a [site](https://example.com).

### Added

**Filing**

- New filing.

**Search**

- Faster search.

### Fixed

- A plain fix.

### For developers

- Built with things.

## [0.1.0] - 2026-12-01

First release.

### Added

- Started.
`;

function lineOf(text, needle) {
  const lines = text.split(/\r?\n/);
  const index = lines.indexOf(needle);
  assert.notEqual(index, -1, `missing line ${JSON.stringify(needle)}`);
  return index + 1;
}

function assertFailsWithLine(text, line, pattern) {
  assert.throws(
    () => parseChangelog(text),
    (error) => {
      assert.ok(error instanceof ChangelogError, `expected ChangelogError, got ${error}`);
      assert.equal(error.line, line);
      assert.match(error.message, new RegExp(`line ${line}`));
      assert.match(error.message, pattern);
      return true;
    },
  );
}

function itemsOf(section) {
  return [...section.items, ...section.groups.flatMap((group) => group.items)];
}

function allTokens(changelog) {
  const tokens = [...changelog.intro];
  for (const entry of changelog.versions) {
    tokens.push(...entry.intro);
    for (const section of entry.sections) {
      for (const item of itemsOf(section)) tokens.push(...item);
    }
  }
  return tokens;
}

test('parses the real CHANGELOG.md', () => {
  const raw = readFileSync(join(repoRoot, 'CHANGELOG.md'), 'utf8');
  const changelog = parseChangelog(raw);

  assert.ok(typeof changelog.title === 'string' && changelog.title.trim().length > 0);
  assert.ok(changelog.versions.length >= 1);

  let parsedItems = 0;
  for (const entry of changelog.versions) {
    // Unreleased is empty right after a release.
    if (entry.version !== 'Unreleased') assert.ok(entry.sections.length >= 1, `${entry.version} has no sections`);
    for (const section of entry.sections) {
      const sectionItems = itemsOf(section);
      assert.ok(sectionItems.length >= 1, `${entry.version} ${section.title} has no items`);
      for (const group of section.groups) {
        assert.ok(group.items.length >= 1, `${entry.version} ${section.title} ${group.title} has no items`);
      }
      for (const item of sectionItems) {
        assert.ok(item.length >= 1, `${entry.version} ${section.title} has an empty item`);
        parsedItems += 1;
      }
      assert.equal(
        section.forDevelopers,
        section.title.toLowerCase() === 'for developers',
        `${entry.version} ${section.title} has the wrong For developers mark`,
      );
    }
  }

  const itemLines = raw
    .split(/\r?\n/)
    .filter((line) => line.trimStart().startsWith('- ')).length;
  assert.ok(itemLines >= 1);
  assert.equal(parsedItems, itemLines);

  for (const token of allTokens(changelog)) {
    assert.ok(['text', 'bold', 'code', 'link'].includes(token.type));
    if (token.type === 'link') {
      assert.ok(token.href.startsWith('https://'), `link is not https: ${token.href}`);
    }
  }
  for (const reference of changelog.references) {
    assert.ok(reference.href.startsWith('https://'), `reference is not https: ${reference.href}`);
  }
});

test('parses a detailed fixed sample with exact names, counts, tokens and references', () => {
  const changelog = parseChangelog(DETAILED_SAMPLE);

  assert.equal(changelog.title, "What's new in Ligpit");
  assert.ok(changelog.intro.some((token) => token.type === 'link' && token.href === 'https://semver.org/spec/v2.0.0.html'));
  assert.ok(changelog.intro.some((token) => token.type === 'link' && token.href === 'https://keepachangelog.com/en/1.1.0/'));

  assert.equal(changelog.versions.length, 1);
  const unreleased = changelog.versions[0];
  assert.equal(unreleased.version, 'Unreleased');
  assert.equal(unreleased.date, null);
  assert.deepEqual(unreleased.intro.slice(0, 2), [
    { type: 'bold', text: 'There is nothing to download yet.' },
    {
      type: 'text',
      text: ' This is what already works in the source code and will be in the first version, 0.1.0.',
    },
  ]);

  assert.deepEqual(
    unreleased.sections.map((section) => section.title),
    ['Added', 'Known problems', 'For developers'],
  );
  const added = unreleased.sections[0];
  assert.equal(added.forDevelopers, false);
  assert.deepEqual(added.items, []);
  assert.deepEqual(
    added.groups.map((group) => group.title),
    ['Filing', 'Finding', 'Your folder', 'The app itself'],
  );
  assert.deepEqual(
    added.groups.map((group) => group.items.length),
    [6, 3, 2, 4],
  );
  assert.ok(
    added.groups[0].items[3].some(
      (token) =>
        token.type === 'code' &&
        token.text === 'Receipts/2026/2026-12-18_Fennel-and-Rye_receipt.png',
    ),
  );

  const known = unreleased.sections[1];
  assert.equal(known.forDevelopers, false);
  assert.deepEqual(known.groups, []);
  assert.equal(known.items.length, 2);

  const developers = unreleased.sections[2];
  assert.equal(developers.forDevelopers, true);
  assert.equal(developers.items.length, 3);
  assert.ok(developers.items[1].some((token) => token.type === 'code' && token.text === 'docs/licenses/'));

  assert.deepEqual(changelog.references, [
    { label: 'Unreleased', href: 'https://github.com/daydreamingprince/ligpit/commits/main' },
  ]);
});

test('parses a sample with 0.1.0 and 0.2.0 into typed data', () => {
  const changelog = parseChangelog(SAMPLE);

  assert.equal(changelog.title, 'Changelog');
  assert.deepEqual(changelog.intro, [{ type: 'text', text: 'Welcome to the sample.' }]);
  assert.deepEqual(
    changelog.versions.map((entry) => ({
      version: entry.version,
      date: entry.date,
    })),
    [
      { version: '0.2.0', date: '2026-12-20' },
      { version: '0.1.0', date: '2026-12-01' },
    ],
  );

  const [newest, oldest] = changelog.versions;
  assert.deepEqual(newest.intro, [
    { type: 'text', text: 'Second release with ' },
    { type: 'bold', text: 'bold' },
    { type: 'text', text: ', ' },
    { type: 'code', text: 'code' },
    { type: 'text', text: ' and a ' },
    { type: 'link', text: 'site', href: 'https://example.com' },
    { type: 'text', text: '.' },
  ]);
  assert.deepEqual(newest.sections, [
    {
      title: 'Added',
      forDevelopers: false,
      items: [],
      groups: [
        { title: 'Filing', items: [[{ type: 'text', text: 'New filing.' }]] },
        { title: 'Search', items: [[{ type: 'text', text: 'Faster search.' }]] },
      ],
    },
    {
      title: 'Fixed',
      forDevelopers: false,
      items: [[{ type: 'text', text: 'A plain fix.' }]],
      groups: [],
    },
    {
      title: 'For developers',
      forDevelopers: true,
      items: [[{ type: 'text', text: 'Built with things.' }]],
      groups: [],
    },
  ]);
  assert.deepEqual(oldest.intro, [{ type: 'text', text: 'First release.' }]);
  assert.deepEqual(oldest.sections, [
    {
      title: 'Added',
      forDevelopers: false,
      items: [[{ type: 'text', text: 'Started.' }]],
      groups: [],
    },
  ]);
});

test('handles Windows line endings exactly like Unix line endings', () => {
  const unix = parseChangelog(SAMPLE);
  const windows = parseChangelog(SAMPLE.replace(/\n/g, '\r\n'));
  assert.deepEqual(windows, unix);
  assert.ok(!JSON.stringify(windows).includes('\\r'));
});

test('keeps HTML in the text as plain text tokens', () => {
  const text = `# Changelog

## [0.1.0] - 2026-12-01

### Added

- Use <b>bold</b> & <script>alert("x")</script> faithfully.
`;
  const changelog = parseChangelog(text);
  const item = changelog.versions[0].sections[0].items[0];
  assert.deepEqual(item, [
    { type: 'text', text: 'Use <b>bold</b> & <script>alert("x")</script> faithfully.' },
  ]);
  assert.ok(item.every((token) => ['text', 'bold', 'code', 'link'].includes(token.type)));
  assert.ok(!('html' in item[0]));
});

test('refuses a javascript: link with its line number', () => {
  const text = `# Changelog

## [0.1.0] - 2026-12-01

### Added

- Try [this](javascript:alert(1)).
`;
  assertFailsWithLine(text, 7, /https/i);
});

test('refuses an http link', () => {
  const text = `# Changelog

## [0.1.0] - 2026-12-01

### Added

- Visit [this](http://example.com).
`;
  assertFailsWithLine(text, 7, /https/i);
});

test('refuses a release without a date', () => {
  const text = `# Changelog

## [0.1.0]

### Added

- Started.
`;
  assertFailsWithLine(text, 3, /date/i);
});

test('refuses an Unreleased entry with a date', () => {
  const text = `# Changelog

## [Unreleased] - 2026-12-01

### Added

- Started.
`;
  assertFailsWithLine(text, 3, /Unreleased/i);
});

test('fails on an unknown line with its line number', () => {
  const text = `# Changelog

## [0.1.0] - 2026-12-01

### Added

> A quote is not understood.
`;
  assertFailsWithLine(text, 7, /not supported|unrecognized|unexpected/i);
});

test('keeps a paragraph after the last list as the closing words', () => {
  const text = `# Changelog

## [0.1.0] - 2026-12-01

### Added

- One.

Thank you.
`;
  assert.deepEqual(parseChangelog(text).versions[0].outro, [{ type: 'text', text: 'Thank you.' }]);
  assertFailsWithLine(`${text}\n- Two.\n`, 11, /outside a section/i);
  assertFailsWithLine(text.replace('\n\nThank', '\nThank'), 8, /unrecognized/i);
});

test('fails on an unknown heading with its line number', () => {
  const text = `# Changelog

## [0.1.0] - 2026-12-01

### Added

#### Details

- Started.
`;
  assertFailsWithLine(text, 7, /heading|not supported|unrecognized|unexpected/i);
});

test('fails on a duplicate version with its line number', () => {
  const text = `# Changelog

## [0.2.0] - 2026-12-20

### Added

- One.

## [0.2.0] - 2026-12-01

### Added

- Two.
`;
  assertFailsWithLine(text, lineOf(text, '## [0.2.0] - 2026-12-01'), /duplicate/i);
});

test('fails on an impossible date with its line number', () => {
  const text = `# Changelog

## [0.2.0] - 2026-02-30

### Added

- One.
`;
  assertFailsWithLine(text, 3, /date/i);
});

test('fails on a badly formatted date with its line number', () => {
  const text = `# Changelog

## [0.2.0] - 12/20/2026

### Added

- One.
`;
  assertFailsWithLine(text, 3, /date/i);
});

test('fails on versions out of order with the later line number', () => {
  const text = `# Changelog

## [0.1.0] - 2026-12-01

### Added

- Old.

## [0.2.0] - 2026-12-20

### Added

- New.
`;
  assertFailsWithLine(text, lineOf(text, '## [0.2.0] - 2026-12-20'), /order|newer/i);
});

test('fails when Unreleased is not the newest entry', () => {
  const text = `# Changelog

## [0.1.0] - 2026-12-01

### Added

- Old.

## [Unreleased]

### Added

- New.
`;
  assertFailsWithLine(text, lineOf(text, '## [Unreleased]'), /order|newer/i);
});

test('never drops a stray prose line inside a section', () => {
  const text = `# Changelog

## [0.1.0] - 2026-12-01

### Added

A sentence that would be dropped if ignored.
`;
  assertFailsWithLine(text, 7, /not supported|unrecognized|unexpected/i);
});

test('fails on an unclosed inline marker with its line number', () => {
  const text = `# Changelog

## [0.1.0] - 2026-12-01

### Added

- This \`code is not closed.
`;
  assertFailsWithLine(text, 7, /code|closed|unterminated/i);
});

test('compares semantic versions including prereleases', () => {
  assert.equal(compareSemver('1.0.0', '1.0.0'), 0);
  assert.equal(compareSemver('1.0.0', '0.9.9'), 1);
  assert.equal(compareSemver('0.1.0', '0.2.0'), -1);
  assert.equal(compareSemver('1.0.0', '1.0.0-rc.1'), 1);
  assert.equal(compareSemver('1.0.0-rc.1', '1.0.0-alpha.2'), 1);
  assert.equal(compareSemver('1.0.0-rc.2', '1.0.0-rc.10'), -1);
  assert.equal(compareSemver('1.0.0-alpha', '1.0.0-alpha.1'), -1);
  assert.equal(compareSemver('1.0.0+build.1', '1.0.0+build.2'), 0);
});

test('the parser can be imported by a plain Node script from site/', () => {
  const url = pathToFileURL(join(repoRoot, 'scripts', 'changelog.mjs')).href;
  const result = spawnSync(
    process.execPath,
    [
      '--input-type=module',
      '--eval',
      `import { parseChangelog } from ${JSON.stringify(url)};
       const data = parseChangelog('# Changelog\\n\\n## [0.1.0] - 2026-12-01\\n\\n### Added\\n\\n- Started.\\n');
       console.log(data.versions[0].version);`,
    ],
    { cwd: join(repoRoot, 'site'), encoding: 'utf8' },
  );
  assert.equal(result.status, 0, result.stderr);
  assert.equal(result.stdout.trim(), '0.1.0');
});
