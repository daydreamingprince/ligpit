import { version } from '../../../package.json';
import type { ChangelogEntry } from '../../lib/changelog';

/**
 * Where the screen gets its entries. The changelog is read only when asked for, so a bad
 * entry can never stop the window from starting. Tests and dev scenes replace `load`.
 */
export const source: { load: () => Promise<ChangelogEntry[]> } = {
  load: async () => (await import('../../lib/changelog')).entriesForVersion(version),
};
