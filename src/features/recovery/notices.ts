// What the core noticed while opening the folder, turned into things a person can read and act on.
// Kinds and details come from src-tauri/src/vault.rs. Anything not listed here is left unsaid.
import type { VaultIssue } from '../../lib/ipc';

export type Group =
  | 'folderLink'
  | 'folderClosed'
  | 'newer'
  | 'unreadable'
  | 'failed'
  | 'waiting'
  | 'unsure'
  | 'copied'
  | 'twoVersions';

/** The order they are listed in: what hides the most comes first. */
const ORDER: Group[] = ['folderLink', 'folderClosed', 'newer', 'unreadable', 'failed', 'waiting', 'unsure', 'copied', 'twoVersions'];

export interface Item {
  /** The same thing found again gives the same key, so a dismissed note stays away. */
  key: string;
  /** What is counted: several extra copies of one paper's details are one paper. */
  id: string;
  /** Only for papers. The saved details have long names that mean nothing to a person. */
  paper: { name: string; place: string } | null;
}

export interface Note {
  group: Group;
  items: Item[];
  count: number;
}

const DETAILS = '.ligpit/metadata';
/** Amounts and codes are kept beside the details, and a syncing folder can copy them the same way. */
const EXTRA_COPY = /^\.ligpit\/(money|qr)\//;

export function groupOf({ kind, relPath, detail }: VaultIssue): Group | null {
  const record = relPath?.startsWith(`${DETAILS}/`) ?? false;
  switch (kind) {
    case 'ambiguousMetadata':
      return record || EXTRA_COPY.test(relPath ?? '') ? 'twoVersions' : 'unsure';
    case 'migrationDeferred':
      return detail.includes('the earlier file is still') ? 'copied' : 'waiting';
    case 'migrationFailed':
      return 'failed';
    case 'newerMetadata':
      return 'newer';
    case 'corruptMetadata':
    case 'invalidMetadata':
    case 'oversizedMetadata':
      return 'unreadable';
    case 'skippedLink':
      return relPath === DETAILS ? 'folderLink' : record ? 'unreadable' : null;
    case 'directoryUnreadable':
      return relPath === DETAILS ? 'folderClosed' : null;
    default:
      // invalidMetadataName is a stray file Ligpit ignores: nothing is lost and nothing is asked of anyone.
      return null;
  }
}

function paperOf(relPath: string | null): Item['paper'] {
  if (!relPath || relPath.startsWith('.ligpit')) return null;
  const parts = relPath.split('/');
  return { name: parts[parts.length - 1]!, place: parts[0] === 'Inbox' ? 'waiting on the desk' : `in ${parts[0]}` };
}

export function notesFrom(issues: VaultIssue[], dismissed: ReadonlySet<string> = new Set()): Note[] {
  const found = new Map<Group, Map<string, Item>>();
  for (const issue of issues) {
    const group = groupOf(issue);
    if (!group) continue;
    const key = `${group}:${issue.relPath ?? ''}`;
    if (dismissed.has(key)) continue;
    const hash = group === 'twoVersions' ? /[0-9a-f]{64}/.exec(issue.relPath ?? '')?.[0] : undefined;
    const items = found.get(group) ?? new Map<string, Item>();
    items.set(key, { key, id: hash ?? key, paper: paperOf(issue.relPath) });
    found.set(group, items);
  }
  return ORDER.filter((group) => found.has(group)).map((group) => {
    const items = [...found.get(group)!.values()];
    return { group, items, count: new Set(items.map((item) => item.id)).size };
  });
}

/* ----- the words ----- */

export interface Words {
  title: string;
  happened: string;
  todo: string;
}

export function words({ group, count }: Note): Words {
  const one = count === 1;
  const papers = one ? 'a paper' : `${count} papers`;
  switch (group) {
    case 'folderLink':
      return {
        title: 'The saved details folder is a shortcut',
        happened: 'Ligpit doesn’t follow shortcuts, so names, dates and notes may be missing. Your files are not changed.',
        todo: 'Put the real .ligpit/metadata folder back, then open Ligpit again.',
      };
    case 'folderClosed':
      return {
        title: 'Ligpit couldn’t open the saved details',
        happened: 'Names, dates and notes may be missing. Your files are not changed.',
        todo: 'Check that you can open the .ligpit folder inside your folder, then open Ligpit again.',
      };
    case 'newer':
      return {
        title: `A newer Ligpit saved the details for ${papers}`,
        happened: `This version can’t read them. Your ${one ? 'file is' : 'files are'} not changed.`,
        todo: 'Update Ligpit to see them.',
      };
    case 'unreadable':
      return {
        title: `Ligpit couldn’t read the saved details for ${papers}`,
        happened: `The ${one ? 'file itself is' : 'files themselves are'} not changed. A name, date or note may be missing.`,
        todo: 'If you have a backup of your folder, you can bring the details back from it.',
      };
    case 'failed':
      return {
        title: one ? 'Saved details didn’t move to a changed file' : `Saved details didn’t move to ${count} changed files`,
        happened: `Ligpit couldn’t write them. The ${one ? 'file' : 'files'} and the saved details are both kept.`,
        todo: 'Check that your disk has room and your folder can be changed, then open Ligpit again.',
      };
    case 'waiting':
      return {
        title: one ? 'Saved details are waiting for a changed file' : `Saved details are waiting for ${count} changed files`,
        happened: 'Ligpit couldn’t look through your whole folder, so it hasn’t moved them yet. Nothing is deleted.',
        todo: 'If your folder syncs, let it finish, then open Ligpit again.',
      };
    case 'unsure':
      return {
        title: one ? 'Ligpit can’t tell which details go with a changed file' : `Ligpit can’t tell which details go with ${count} changed files`,
        happened: `It found more than one set and didn’t guess. The ${one ? 'file is' : 'files are'} there, and every set is kept.`,
        todo: `Check the ${one ? 'name and date' : 'names and dates'}, and rename what is wrong.`,
      };
    case 'copied':
      return {
        title: one ? 'A changed file has no saved details' : `${count} changed files have no saved details`,
        happened: `The earlier ${one ? 'file is' : 'files are'} still in your folder, so the details stayed there. Nothing is deleted.`,
        todo: `Check the ${one ? 'name and date' : 'names and dates'} of the changed ${one ? 'file' : 'files'}.`,
      };
    case 'twoVersions':
      return {
        title: one ? 'A paper has two versions of its details' : `${count} papers have two versions of their details`,
        happened: `This can happen when a folder syncs. Ligpit kept both and doesn’t read the extra copy. Your ${one ? 'file is' : 'files are'} not changed.`,
        todo: 'If a name or date looks old, find that paper in its drawer and rename it.',
      };
  }
}

export const tagWords = (n: number) => (n === 1 ? '1 note about your folder' : `${n} notes about your folder`);

/* ----- what has been dismissed ----- */

const STORE = 'ligpit.folderNotices.dismissed';
const KEPT = 2000;

function read(): Record<string, string[]> {
  try {
    const value: unknown = JSON.parse(localStorage.getItem(STORE) ?? '{}');
    return value && typeof value === 'object' && !Array.isArray(value) ? (value as Record<string, string[]>) : {};
  } catch {
    return {};
  }
}

export function dismissedFor(vault: string): Set<string> {
  const list = read()[vault];
  return new Set(Array.isArray(list) ? list : []);
}

export function remember(vault: string, keys: Iterable<string>) {
  const all = read();
  all[vault] = [...new Set([...dismissedFor(vault), ...keys])].slice(-KEPT);
  try {
    localStorage.setItem(STORE, JSON.stringify(all));
  } catch {
    // Without storage a note comes back next time, which is better than failing.
  }
}
