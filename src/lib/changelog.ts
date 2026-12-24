import rawChangelog from '../../CHANGELOG.md?raw';
import {
  compareSemver,
  parseChangelog,
  type Changelog,
  type ChangelogEntry,
} from '../../scripts/changelog.mjs';

export { compareSemver, parseChangelog };
export type {
  Changelog,
  ChangelogEntry,
  ChangelogGroup,
  ChangelogItem,
  ChangelogSection,
  LinkReference,
  Token,
} from '../../scripts/changelog.mjs';

/** The changelog text is inlined by Vite at build time; nothing is fetched at runtime. */
export const changelog: Changelog = parseChangelog(rawChangelog);

export interface EntriesForVersionOptions {
  /** Defaults to the bundled CHANGELOG.md data. */
  changelog?: Changelog;
  /** Defaults to Vite's development flag. */
  includeUnreleased?: boolean;
}

/**
 * Entries for the running version and older, newest first. Unreleased is only
 * included in development builds, and only when it lists something. Sections keep their `forDevelopers` mark.
 */
export function entriesForVersion(
  runningVersion: string,
  options: EntriesForVersionOptions = {},
): ChangelogEntry[] {
  const source = options.changelog ?? changelog;
  const includeUnreleased = options.includeUnreleased ?? import.meta.env.DEV;
  return source.versions.filter((entry) => {
    if (entry.version === 'Unreleased') return includeUnreleased && entry.sections.length > 0;
    return compareSemver(entry.version, runningVersion) <= 0;
  });
}
