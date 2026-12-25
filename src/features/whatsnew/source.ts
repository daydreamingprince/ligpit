import { version } from '../../../package.json';
import type { ChangelogEntry } from '../../lib/changelog';

/** Notes from latest.json, supplied by the update source while a newer version is known. */
let updateEntry: ChangelogEntry | null = null;
export function setUpdateNotes(entry: ChangelogEntry | null) {
  updateEntry = entry;
}

/**
 * Where the screen gets its entries. The changelog is read only when asked for, so a bad
 * entry can never stop the window from starting. Tests and dev scenes replace `load`.
 */
export const source: { load: () => Promise<ChangelogEntry[]> } = {
  load: async () => {
    const entries = (await import('../../lib/changelog')).entriesForVersion(version);
    if (!updateEntry) return entries;
    return [updateEntry, ...entries.filter((entry) => entry.version !== updateEntry!.version)];
  },
};
