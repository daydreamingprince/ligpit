import type { ChangelogEntry } from '../lib/changelog';
import type { ImportedFile } from '../lib/ipc';
import type { FakeCore, Scenario } from './fakeCore';
import { fake, many } from './papers';
import { longVersion, threeVersions } from './whatsNewSamples';

const SHELVES: Scenario['shelves'] = [
  [31, '2026-12-09_Cobble-Cycles_bike-service-receipt.jpg'], [8, '2026-11-02_Juniper-Home_kettle-warranty.pdf'],
  [19, '2026-11-28_Northlight_power-bill.pdf'], [4, '2026-08-14_Port-Ellery_library-card.jpg'],
  [6, '2026-12-06_Juniper-Street_prescription.pdf'], [11, '2026-10-01_Larkspur-Walk_tenancy-letter.pdf'],
];

export interface Scene {
  title: string;
  scenario: Scenario;
  /** Events to send once the window is listening. */
  after?: (core: FakeCore) => Promise<unknown> | void;
  /** Replaces the bundled changelog on the What's new screen. */
  whatsNew?: () => Promise<ChangelogEntry[]>;
}

const desk = (first: string, rest = ['receipt', 'bill', 'idcard']): Scenario => ({
  shelves: SHELVES,
  inbox: [fake(1, first), ...rest.filter((k) => k !== first).map((k, i) => fake(i + 2, k))],
});

const refused = (sourceName: string): ImportedFile => ({
  sourceName, status: 'notAdded', path: null, duplicateOf: null, id: null, code: 'unsupportedType', message: null,
});

function fifty(): Scenario {
  const inbox = many(50);
  for (const paper of inbox.slice(14)) paper.view.ocrState = 'queued';
  inbox[14]!.view.ocrState = 'running';
  return { shelves: SHELVES, inbox };
}

const openWhatsNew = async () => {
  document.querySelector<HTMLButtonElement>('.about-name')?.click();
  await new Promise((done) => setTimeout(done, 100));
  document.querySelector<HTMLButtonElement>('.about-news')?.click();
};
const news = (title: string, whatsNew?: Scene['whatsNew']): Scene => ({ title, scenario: desk('warranty'), after: openWhatsNew, whatsNew });

export const SCENES: Record<string, Scene> = {
  'first-run': { title: 'First run', scenario: { status: { state: 'noVault', vault: null } } },
  'first-run-sync': { title: 'First run, synced folder', scenario: { status: { state: 'noVault', vault: null }, syncKind: 'GoogleDrive' } },
  'first-run-blocked': { title: 'First run, folder cannot be written', scenario: { status: { state: 'noVault', vault: null }, folders: { '/made-up/Documents/Ligpit Vault': { writable: false } } } },
  'first-run-files': { title: 'First run, folder with files', scenario: { status: { state: 'noVault', vault: null }, folders: { '/made-up/Documents/Ligpit Vault': { exists: true, hasFiles: true } } } },
  'first-run-vault': { title: 'First run, already a Ligpit folder', scenario: { status: { state: 'noVault', vault: null }, folders: { '/made-up/Documents/Ligpit Vault': { exists: true, hasFiles: true, isVault: true, syncKind: 'iCloudDrive' } } } },
  'undo-refused': { title: 'Undo refused (press Enter, then Cmd+Z)', scenario: { ...desk('warranty'), failures: { undo_filing: 'undoUnavailable' } } },
  'undo-renamed': { title: 'Undo finds the name taken (press Enter, then Cmd+Z)', scenario: { ...desk('warranty'), nameTaken: true } },
  'remove-only': { title: 'Remove a file that was already in the folder', scenario: { ...desk('warranty'), onlyCopy: [1] } },
  'remove-no-bin': { title: 'Remove on a drive with no Trash', scenario: { ...desk('warranty'), noTrash: true } },
  settings: { title: 'Settings cannot be read', scenario: { status: { state: 'error', code: 'settingsUnreadable', vault: null } } },
  'vault-missing': { title: 'The folder is missing', scenario: { status: { state: 'missing', code: 'vaultMissing' } } },
  'index-error': { title: 'Index error', scenario: { failures: { list_inbox: 'indexFailed' } } },
  empty: { title: 'First empty desk', scenario: {} },
  one: { title: 'One paper', scenario: desk('warranty', []) },
  four: { title: 'Four waiting', scenario: desk('warranty') },
  twelve: { title: 'Twelve waiting', scenario: { shelves: SHELVES, inbox: many(12) } },
  fifty: {
    title: 'Fifty arriving',
    scenario: fifty(),
    after: (core) => core.progress({ total: 50, completed: 14, running: 1, queued: 35 }),
  },
  reading: {
    title: 'Still being read',
    scenario: { shelves: SHELVES, inbox: [fake(1, 'reading'), fake(2, 'reading'), fake(3, 'reading')] },
    after: (core) => core.progress({ total: 3, completed: 1, running: 1, queued: 1 }),
  },
  'slow-first-read': {
    title: 'First reading after install (appears after 12 seconds)',
    scenario: desk('reading', []),
    after: (core) => core.progress({ total: 1, completed: 0, running: 1 }),
  },
  doubtful: { title: 'A date that could be read two ways', scenario: desk('doubtful') },
  'no-drawer': { title: 'A paper with no drawer', scenario: desk('unknown') },
  missing: { title: 'Item missing, date guessed', scenario: desk('missing') },
  'no-text': { title: 'No words found', scenario: desk('noText') },
  locked: { title: 'Locked PDF', scenario: desk('locked') },
  unreadable: { title: 'Unreadable page', scenario: desk('unreadable') },
  unsupported: { title: 'Unsupported file', scenario: desk('unsupported') },
  waiting: { title: 'Waiting for a HEIC decoder', scenario: desk('waiting') },
  gone: { title: 'A waiting paper whose file is gone', scenario: { shelves: SHELVES, inbox: [{ ...fake(1, 'warranty'), gone: true }, fake(2, 'receipt'), fake(3, 'bill')] } },
  'no-date': { title: 'A paper with no date', scenario: { shelves: SHELVES, inbox: [fake(1, 'receipt', { date: '' }), fake(2, 'bill'), fake(3, 'idcard')] } },
  long: { title: 'Long names', scenario: desk('long') },
  medical: { title: 'A prescription', scenario: desk('medical') },
  idcard: { title: 'An ID, landscape', scenario: desk('idcard') },
  pages: { title: 'A PDF with three pages', scenario: { ...desk('bill'), pageCount: 3 } },
  'move-failed': { title: 'Move fails (press Enter)', scenario: { ...desk('warranty'), failures: { file_file: 'moveFailed' } } },
  rejected: {
    title: 'Files that were not added',
    scenario: { ...desk('warranty'), dropped: [refused('notes.txt'), refused('recording.mp3')] },
    after: (core) => core.drag('drop', ['/made-up/notes.txt', '/made-up/recording.mp3']),
  },
  thirty: { title: 'Thirty waiting', scenario: { shelves: SHELVES, inbox: many(30) } },
  duplicate: {
    title: 'A file that is already there',
    scenario: {
      ...desk('warranty'),
      dropped: [
        { sourceName: 'power.pdf', status: 'duplicate', path: 'Bills/2026/2026-11-28_Northlight_power-bill.pdf', duplicateOf: 'Bills/2026/2026-11-28_Northlight_power-bill.pdf', id: 30000, code: null, message: null },
      ],
    },
    after: (core) => core.drag('drop', ['/made-up/power.pdf']),
  },
  about: { title: 'About Ligpit', scenario: desk('warranty'), after: () => document.querySelector<HTMLButtonElement>('.about-name')?.click() },
  whatsnew: news('What’s new, the real changelog'),
  'whatsnew-three': news('What’s new, three sample versions', async () => threeVersions()),
  'whatsnew-long': news('What’s new, a long version', async () => longVersion()),
  'whatsnew-empty': news('What’s new, nothing released', async () => []),
  'whatsnew-unreadable': news('What’s new, cannot be read', () => Promise.reject(new Error('made-up bad entry'))),
  drop: { title: 'Files held over the window', scenario: desk('warranty'), after: (core) => core.drag('enter', ['/made-up/a.pdf']) },
  'drawer-edit': { title: 'Open drawer, editing the name', scenario: desk('warranty'), after: async () => (await import('../features/look/drawerScenes')).edit() },
  'drawer-menu': { title: 'Open drawer, the drawer menu', scenario: desk('warranty'), after: async () => (await import('../features/look/drawerScenes')).menu() },
  'drawer-refused': { title: 'Open drawer, a refused move', scenario: { ...desk('warranty'), failures: { move_file: 'fileInUse' } }, after: async () => (await import('../features/look/drawerScenes')).refused() },
  'drawer-long': { title: 'Open drawer, a very long name', scenario: desk('long'), after: async () => (await import('../features/look/drawerScenes')).longName() },
  turned: { title: 'A page just turned', scenario: desk('warranty'), after: async (core) => (await import('../features/look/drawerScenes')).turned(core) },
  'reading-again': { title: 'Reading again', scenario: desk('warranty'), after: async (core) => (await import('../features/look/drawerScenes')).again(core) },
};
