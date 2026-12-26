import { beforeEach, describe, expect, it } from 'vitest';
import type { VaultIssue, VaultIssueKind } from '../../lib/ipc';
import { dismissedFor, groupOf, notesFrom, remember, words } from './notices';

const hash = 'ab'.repeat(32);
const issue = (kind: VaultIssueKind, relPath: string | null, detail = ''): VaultIssue => ({ kind, relPath, detail });
const copy = (suffix: string) => issue('ambiguousMetadata', `.ligpit/metadata/${hash}${suffix}.json`, `conflict copy of metadata record ${hash}; kept and not merged`);

beforeEach(() => localStorage.clear());

describe('which findings are worth words', () => {
  it.each([
    [copy(' (conflicted copy)'), 'twoVersions'],
    [issue('ambiguousMetadata', `.ligpit/money/${hash} (conflicted copy).json`), 'twoVersions'],
    [issue('ambiguousMetadata', `.ligpit/qr/${hash} (conflicted copy).json`), 'twoVersions'],
    [issue('metadataWriteFailed', 'QR Codes/Wi-Fi/home.png'), null],
    [issue('ambiguousMetadata', 'Bills/2026/power.pdf', 'multiple metadata records match this path'), 'unsure'],
    [issue('migrationDeferred', 'Bills/a.pdf', 'metadata migration held: the earlier file is still in the Vault'), 'copied'],
    [issue('migrationDeferred', 'Bills/a.pdf', 'metadata migration held: the scan is incomplete'), 'waiting'],
    [issue('migrationFailed', 'Bills/a.pdf'), 'failed'],
    [issue('newerMetadata', `.ligpit/metadata/${hash}.json`), 'newer'],
    [issue('corruptMetadata', `.ligpit/metadata/${hash}.json`), 'unreadable'],
    [issue('invalidMetadata', `.ligpit/metadata/${hash}.json`), 'unreadable'],
    [issue('oversizedMetadata', `.ligpit/metadata/${hash}.json`), 'unreadable'],
    [issue('skippedLink', '.ligpit/metadata'), 'folderLink'],
    [issue('skippedLink', `.ligpit/metadata/${hash}.json`), 'unreadable'],
    [issue('directoryUnreadable', '.ligpit/metadata'), 'folderClosed'],
    [issue('invalidMetadataName', '.ligpit/metadata/notes.txt'), null],
    [issue('vanished', 'Inbox/a.pdf'), null],
    [issue('somethingNew' as VaultIssueKind, 'Inbox/a.pdf'), null],
  ])('%o is %s', (found, group) => expect(groupOf(found)).toBe(group));
});

it('groups many of a kind and counts a paper once however many copies it has', () => {
  const notes = notesFrom([copy(' (1)'), copy(' (2)'), issue('migrationFailed', 'Inbox/a.pdf'), issue('migrationFailed', 'Bills/b.pdf')]);
  expect(notes.map((n) => [n.group, n.count])).toEqual([['failed', 2], ['twoVersions', 1]]);
  expect(notes[0]!.items.map((i) => i.paper)).toEqual([
    { name: 'a.pdf', place: 'waiting on the desk' },
    { name: 'b.pdf', place: 'in Bills' },
  ]);
  expect(words(notes[0]!).title).toBe('Saved details didn’t move to 2 changed files');
});

it('keeps a dismissed finding away, per folder, and still tells of a new one', () => {
  const first = issue('migrationFailed', 'Bills/a.pdf');
  remember('/made-up/One', notesFrom([first])[0]!.items.map((i) => i.key));
  expect(notesFrom([first], dismissedFor('/made-up/One'))).toEqual([]);
  expect(notesFrom([first], dismissedFor('/made-up/Two'))).toHaveLength(1);
  const later = notesFrom([first, issue('migrationFailed', 'Bills/b.pdf')], dismissedFor('/made-up/One'));
  expect(later[0]!.count).toBe(1);
});

it('survives stored words it cannot read', () => {
  localStorage.setItem('ligpit.folderNotices.dismissed', '{not json');
  expect(dismissedFor('/made-up/One').size).toBe(0);
});
