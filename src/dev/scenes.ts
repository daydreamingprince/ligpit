import type { ChangelogEntry } from '../lib/changelog';
import type { ImportedFile } from '../lib/ipc';
import type { FakeCore, Scenario } from './fakeCore';
import { formatMoney, formatNumber } from '../features/money/money';
import { moneyDemo } from './moneyDemo';
import { fake, many } from './papers';
import { reminderScenes } from '../features/reminders/scenes';
import { updateScenes } from '../features/update/scenes';
import { SNAP_VIEWS } from '../features/snap/scenes';
import type { SnapView } from '../features/snap/types';
import { manyCodes, SAMPLE_POSTER, SAMPLE_QR, sampleCodes, sampleDrop } from './fakeQr';
import { longVersion, threeVersions } from './whatsNewSamples';

const SHELVES: Scenario['shelves'] = [
  [31, '2026-12-09_Cobble-Cycles_bike-service-receipt.jpg'], [8, '2026-11-02_Juniper-Home_kettle-warranty.pdf'],
  [19, '2026-11-28_Northlight_power-bill.pdf'], [4, '2026-08-14_Port-Ellery_library-card.jpg'],
  [6, '2026-12-06_Juniper-Street_prescription.pdf'], [11, '2026-10-01_Larkspur-Walk_tenancy-letter.pdf'],
];

export interface Scene {
  title: string;
  scenario: Scenario;
  /** A hidden screen opened only for the development page; the app has no way in. */
  place?: 'money' | 'codes';
  /** The Phone Snap window over the desk; the app has no way in yet. */
  snap?: SnapView;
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

// The Money page and the amount in the filing sentence.
const moneyPage = (title: string, money = moneyDemo(), after?: () => void): Scene => ({
  title,
  scenario: { ...desk('warranty'), money },
  place: 'money',
  after: async () => {
    if (!after) return;
    await new Promise((done) => setTimeout(done, 400));
    after();
  },
});
const amount = (title: string, key: string, money: NonNullable<ReturnType<typeof fake>['suggestion']['money']>): Scene => {
  const paper = fake(1, key);
  paper.suggestion.money = money;
  const minor = BigInt(money.totalMinor ?? '0');
  paper.total = money.currency ? formatMoney(minor, money.currency) : formatNumber(minor, null);
  return { title, scenario: { shelves: SHELVES, inbox: [paper] } };
};
const filedAmountScene = (title: string, money?: NonNullable<ReturnType<typeof fake>['suggestion']['money']>): Scene => {
  const paper = fake(1, 'receipt');
  if (money) {
    paper.suggestion.money = money;
    const minor = BigInt(money.totalMinor ?? '0');
    paper.total = money.currency ? formatMoney(minor, money.currency) : formatNumber(minor, null);
  }
  return {
    title,
    scenario: {
      shelves: [[0, null], [0, null], [0, null], [0, null], [0, null], [0, null]],
      inbox: [paper],
    },
    after: async () => (await import('../features/look/drawerScenes')).filedAmount(),
  };
};
const read = { totalMinor: '124000', currency: 'PHP', moneyDirection: 'out' as const, amountNeedsCheck: false, currencyIsGuess: false };
const keyOn = (key: string) => () => void window.dispatchEvent(new KeyboardEvent('keydown', { key }));

export const SCENES: Record<string, Scene> = {
  money: moneyPage('Money, this month'),
  'money-empty': moneyPage('Money, nothing filed yet', moneyDemo([])),
  'money-first': moneyPage('Money, the first month', moneyDemo([['2026-12-18', 'Fennel & Rye', 'Groceries', '64250'], ['2026-12-21', 'Kopi Alon', 'Eating out', '28500']])),
  'money-large': moneyPage('Money, very large amounts and no cents', moneyDemo([
    ['2026-12-04', 'Northlight Shipyard and Marine Supply Company', 'Equipment and heavy repairs', '922337203685477580'],
    ['2026-12-09', 'Lantern Books', 'Home', '12800', { currency: 'JPY' }],
    ['2026-12-11', 'Quay Hardware', 'Home', '-4500', { currency: 'JPY' }],
  ])),
  'money-year': moneyPage('Money, the year', moneyDemo(), keyOn('y')),
  'money-year-large': moneyPage(
    'Money, the year with the largest amounts',
    moneyDemo(
      ['01', '02', '03', '04', '05', '06', '07', '08', '09', '10', '11', '12'].map(
        (month) => [`2026-${month}-15`, 'Corner Shop', 'Home', '123456789'],
      ),
    ),
    keyOn('y'),
  ),
  'money-paper': moneyPage('Money, a paper brought out', moneyDemo(), () =>
    document.querySelector<HTMLElement>('[data-line="PHP/Eating out/Kopi Alon"]')?.click()),
  'amount-known': amount('A receipt with its amount', 'receipt', read),
  'amount-unknown': amount('A receipt with no clear currency', 'receipt', { ...read, currency: null }),
  'amount-doubt': amount('An amount that was hard to read', 'bill', { ...read, totalMinor: '59050', amountNeedsCheck: true }),
  'filed-amount': filedAmountScene('A filed receipt with its amount', read),
  'filed-amount-add': filedAmountScene('A filed receipt with no amount'),
  'filed-amount-ask': filedAmountScene('A filed receipt with an unknown currency', { ...read, currency: null }),

  ...reminderScenes(desk('warranty')),
  ...Object.fromEntries(
    Object.entries(SNAP_VIEWS).map(([id, [title, snap]]): [string, Scene] => [id, { title: `Snap with phone: ${title}`, scenario: desk('warranty'), snap }]),
  ),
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

// Long words and large figures, in German and Filipino, to see that nothing is cut or collides.
const german = {
  item: 'Gebäudehaftpflichtversicherungsbescheinigung',
  store: 'Donaudampfschifffahrts-Haushaltswarengenossenschaft Unterweißenbach',
};
const filipino = {
  item: 'pinakamakapangyarihang panlinis ng kasangkapan sa kusina',
  store: 'Pangkalahatang Kooperatiba ng Mamimili ng Barangay Kapitbahayan',
};
const huge = { ...read, totalMinor: '922337203685477580' };
for (const [id, words] of [['german', german], ['filipino', filipino]] as const) {
  const paper = fake(1, 'warranty', words);
  SCENES[`long-${id}`] = { title: `Long ${id} words`, scenario: { shelves: SHELVES, inbox: [paper, fake(2, 'receipt', words), fake(3, 'bill', words)] } };
  SCENES[`drawer-${id}`] = { ...SCENES['drawer-long']!, title: `Open drawer, long ${id} words`, scenario: { shelves: SHELVES, inbox: [paper] } };
}
SCENES['amount-huge'] = amount('A very large amount and a long shop name', 'receipt', huge);
SCENES['amount-huge'].scenario.inbox![0]!.suggestion.store = german.store;
SCENES['filed-amount-huge'] = filedAmountScene('A filed receipt with a very large amount', huge);

// What the core noticed while opening the folder: the slip, and behind it the sheet.
const noticed = (['corruptMetadata', 'newerMetadata', 'ambiguousMetadata', 'migrationFailed'] as const).map((kind, i) => ({
  kind,
  relPath: i < 2 ? `.ligpit/metadata/made-up-${i}.json` : `Bills/2026/2026-11-2${i}_Northlight_power-bill.pdf`,
  detail: '',
}));
SCENES['folder-notices'] = { title: 'Notes about the folder', scenario: { ...desk('warranty'), status: { recovery: noticed } } };

// QR codes (version 0.2).
const sealedPoster = structuredClone(SAMPLE_POSTER);
sealedPoster.codes = [sealedPoster.codes[0]!, SAMPLE_QR.login.codes[0]!];
sealedPoster.record.contains_sign_in_code = true;
SCENES.qr = { title: 'QR codes', scenario: { ...desk('warranty'), qr: sampleCodes() }, place: 'codes' };
SCENES['qr-empty'] = { title: 'QR codes, none yet', scenario: desk('warranty'), place: 'codes' };
SCENES['qr-many'] = { title: 'QR codes, 1,000 pictures', scenario: { ...desk('warranty'), qr: manyCodes(1000) }, place: 'codes' };
SCENES['qr-sealed'] = {
  title: 'QR codes, a picture holding a login code',
  scenario: { ...desk('warranty'), qr: [sealedPoster, SAMPLE_QR.namelessLogin] },
  place: 'codes',
};
SCENES['qr-link'] = { title: 'QR codes, a link and a real code to scan', scenario: { ...desk('warranty'), qr: sampleCodes() }, place: 'codes' };
{
  const dropCodes = sampleDrop().slice(0, 3);
  const droppedPaper = fake(7, 'receipt');
  const dropped = [
    ...dropCodes.map((code, index) => ({
      sourceName: `sample-${index + 1}.png`,
      status: 'imported' as const,
      path: code.record.last_known_rel_path,
      duplicateOf: null,
      id: 910001 + index,
      sha256: code.record.sha256,
      bytes: 1024,
      code: null,
      message: null,
      inQrCodes: true,
    })),
    {
      sourceName: 'receipt.jpg',
      status: 'imported' as const,
      path: droppedPaper.view.path,
      duplicateOf: null,
      id: droppedPaper.view.id,
      sha256: droppedPaper.view.sha256,
      bytes: 1024,
      code: null,
      message: null,
      inQrCodes: false,
    },
  ];
  SCENES['qr-dropped'] = {
    title: 'QR codes, a mixed drop of pictures and a paper',
    scenario: { ...desk('warranty'), inbox: [droppedPaper], qr: dropCodes, dropped: dropped as unknown as ImportedFile[] },
    after: (core) => core.drag('drop', ['/made-up/sample-1.png', '/made-up/sample-2.png', '/made-up/sample-3.png', '/made-up/receipt.jpg']),
  };
}
SCENES['desk-has-code'] = {
  title: 'The desk, a waiting picture with a readable code',
  scenario: { ...desk('warranty'), inbox: [fake(1, 'receipt', { hasQrCode: true }), fake(2, 'bill')] },
};

// Updates inside the app (version 0.2), drawn only here so far.
Object.assign(SCENES, updateScenes(desk('warranty')));
