import { changelog, entriesForVersion, parseChangelog } from './changelog';

const SAMPLE = `# Changelog

## [Unreleased]

### Added

- Work in progress.

## [1.0.0] - 2026-12-20

### Added

- Final release.

### For developers

- Build note.

## [1.0.0-rc.1] - 2026-12-10

### Added

- Release candidate.

## [1.0.0-beta.2] - 2026-12-05

### Added

- Beta two.

## [1.0.0-alpha.1] - 2026-12-01

### Added

- Alpha one.

## [0.9.0] - 2026-11-20

### Added

- Older release.
`;

describe('changelog data', () => {
  it('loads the real CHANGELOG.md into the app bundle', () => {
    expect(typeof changelog.title).toBe('string');
    expect(changelog.title.trim().length).toBeGreaterThan(0);
    expect(changelog.versions.length).toBeGreaterThan(0);
  });

  it('returns the running version and older releases, newest first', () => {
    const parsed = parseChangelog(SAMPLE);
    expect(
      entriesForVersion('1.0.0-beta.2', { changelog: parsed, includeUnreleased: false }).map(
        (entry) => entry.version,
      ),
    ).toEqual(['1.0.0-beta.2', '1.0.0-alpha.1', '0.9.0']);
  });

  it('returns pre-release versions only when they are not newer than the running version', () => {
    const parsed = parseChangelog(SAMPLE);
    expect(
      entriesForVersion('1.0.0-rc.1', { changelog: parsed, includeUnreleased: false }).map(
        (entry) => entry.version,
      ),
    ).toEqual(['1.0.0-rc.1', '1.0.0-beta.2', '1.0.0-alpha.1', '0.9.0']);
    expect(
      entriesForVersion('1.0.0', { changelog: parsed, includeUnreleased: false }).map(
        (entry) => entry.version,
      ),
    ).toEqual([
      '1.0.0',
      '1.0.0-rc.1',
      '1.0.0-beta.2',
      '1.0.0-alpha.1',
      '0.9.0',
    ]);
  });

  it('shows Unreleased only in development builds', () => {
    const parsed = parseChangelog(SAMPLE);
    expect(
      entriesForVersion('1.0.0', { changelog: parsed, includeUnreleased: false }).map(
        (entry) => entry.version,
      ),
    ).not.toContain('Unreleased');
    expect(
      entriesForVersion('1.0.0', { changelog: parsed, includeUnreleased: true }).map(
        (entry) => entry.version,
      ),
    ).toEqual([
      'Unreleased',
      '1.0.0',
      '1.0.0-rc.1',
      '1.0.0-beta.2',
      '1.0.0-alpha.1',
      '0.9.0',
    ]);
  });

  it('keeps the For developers mark so a screen can fold or hide it', () => {
    const parsed = parseChangelog(SAMPLE);
    const entries = entriesForVersion('1.0.0', { changelog: parsed, includeUnreleased: false });
    const final = entries[0];
    expect(final.sections.map((section) => [section.title, section.forDevelopers])).toEqual([
      ['Added', false],
      ['For developers', true],
    ]);
  });

  it('returns no releases when the running version is older than every entry', () => {
    const parsed = parseChangelog(SAMPLE);
    expect(
      entriesForVersion('0.1.0', { changelog: parsed, includeUnreleased: false }),
    ).toEqual([]);
  });
});
