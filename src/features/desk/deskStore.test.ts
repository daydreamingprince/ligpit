import { act } from '@testing-library/react';
import { clearMocks } from '@tauri-apps/api/mocks';
import { afterEach, describe, expect, it, vi } from 'vitest';
import { installFakeCore, type FakeCore } from '../../dev/fakeCore';
import { fake } from '../../dev/papers';
import * as ipc from '../../lib/ipc';
import {
  SHELVES, errorCode, getFile, getPageCount, getPageImage, getPreviewText, listInbox, listShelf, moveFile,
  onImportProgress, onOcrProgress, readAgain, removalCheck, removeFile, renameFile, restoreRemoved, rotateFile,
  search, shelfSummary, type FileView, type Shelf, type SuggestionView,
} from '../../lib/ipc';
import type { Edits } from './paperModel';
import { createDeskStore, noticeFor } from './deskStore';
import { NOTES } from './messages';
import { movedButNotChecked } from '../look/refusals';

describe('desk suggestions', () => {
  it('asks the second copy again after filing the first and shows the typed details', async () => {
    const first = fake(1, 'receipt', { store: 'Panday Supply', item: 'Groceries', date: '2026-10-14', shelf: 'Receipts' });
    const second = fake(2, 'receipt', { store: 'Panday Supply', item: 'Groceries', date: '2026-10-14', shelf: 'Receipts' });
    second.view.sha256 = first.view.sha256;
    const core = installFakeCore({ inbox: [first, second] });
    const store = createDeskStore();
    await store.start();
    await vi.waitFor(() => expect(store.current()?.ready).toBe(true));
    await vi.waitFor(() => expect(store.getState().suggestions[2]).toBeDefined());
    const before = core.called('suggest_file').filter((call) => call.id === 2).length;
    store.edit(1, { store: 'Tindahan' });
    store.file();
    await vi.waitFor(() => expect(core.filed).toHaveLength(1));
    await vi.waitFor(() => expect(store.paper(2)?.store).toBe('Tindahan'));
    expect(core.called('suggest_file').filter((call) => call.id === 2).length).toBeGreaterThan(before);
    expect(store.paper(2)?.filename).toContain('Tindahan');
    expect(store.paper(2)?.filename).not.toContain('Panday');
  });

  it('refuses a stale shown name, refreshes it, and saves the name shown', async () => {
    const first = fake(1, 'receipt', { store: 'Tindahan', item: 'Groceries', date: '2026-10-14', shelf: 'Receipts' });
    const second = fake(2, 'receipt', { store: 'Tindahan', item: 'Groceries', date: '2026-10-14', shelf: 'Receipts' });
    const core = installFakeCore({ inbox: [first, second] });
    const store = createDeskStore();
    await store.start();
    await vi.waitFor(() => expect(store.current()?.ready).toBe(true));
    expect(store.current()?.filename).toBe('2026-10-14_Tindahan_groceries-receipt.jpg');
    core.externalTake('Receipts', 2026, '2026-10-14_Tindahan_groceries-receipt.jpg');
    store.file();
    await vi.waitFor(() => expect(store.getState().slip?.message).toMatch(/taken while you waited/));
    expect(core.filed.filter((entry) => entry.id === 1)).toHaveLength(0);
    expect(store.current()?.filename).toBe('2026-10-14_Tindahan_groceries-receipt (2).jpg');
    expect(store.current()?.id).toBe(1);
    store.file();
    await vi.waitFor(() => expect(core.filed.filter((entry) => entry.id === 1)).toHaveLength(1));
    expect(core.filed.find((entry) => entry.id === 1)?.edits.filename).toBeUndefined();
  });

  it('files equal twins quickly without refusing names the person just used', async () => {
    const twin = (id: number) => fake(id, 'receipt', {
      store: 'Tindahan', item: 'Groceries', date: '2026-10-14', shelf: 'Receipts',
    });
    const core = installFakeCore({ inbox: [twin(1), twin(2), twin(3), twin(4)] });
    const store = createDeskStore();
    await store.start();
    await vi.waitFor(() => expect(store.current()?.ready).toBe(true));
    await vi.waitFor(() => expect(store.getState().suggestions[4]).toBeDefined());
    const release = core.hold('file_file');
    store.file();
    store.file();
    store.file();
    expect(core.called('file_file')).toHaveLength(3);
    await act(async () => release());
    await vi.waitFor(() => expect(core.filed).toHaveLength(3));
    const base = '2026-10-14_Tindahan_groceries-receipt.jpg';
    await vi.waitFor(async () => {
      const files = await listShelf('Receipts');
      expect(files.map((file) => file.filename).sort()).toEqual([
        '2026-10-14_Tindahan_groceries-receipt (2).jpg',
        '2026-10-14_Tindahan_groceries-receipt (3).jpg',
        base,
      ].sort());
    });
    expect(store.getState().slip?.message).not.toMatch(/taken while you waited/);
    expect(store.current()?.id).toBe(4);
    await vi.waitFor(() =>
      expect(store.current()?.filename).toBe('2026-10-14_Tindahan_groceries-receipt (4).jpg'),
    );
  });

  it('shows the numbered name when another paper took the same drawer name', async () => {
    const first = fake(1, 'receipt', { store: 'Tindahan', item: 'Groceries', date: '2026-10-14', shelf: 'Receipts' });
    const second = fake(2, 'receipt', { store: 'Tindahan', item: 'Groceries', date: '2026-10-14', shelf: 'Receipts' });
    installFakeCore({ inbox: [first, second] });
    const store = createDeskStore();
    await store.start();
    await vi.waitFor(() => expect(store.current()?.ready).toBe(true));
    await vi.waitFor(() => expect(store.getState().suggestions[2]).toBeDefined());
    store.file();
    await vi.waitFor(() => expect(store.paper(2)?.filename).toBe('2026-10-14_Tindahan_groceries-receipt (2).jpg'));
  });
});

const receipt = (id: number) => fake(id, 'receipt', { store: `Shop ${id}`, item: 'Groceries', date: '2026-10-14', shelf: 'Receipts' });

async function started(scenario: Parameters<typeof installFakeCore>[0]) {
  const core = installFakeCore(scenario);
  const store = createDeskStore();
  await store.start();
  await vi.waitFor(() => expect(store.current()?.ready).toBe(true));
  return { core, store };
}

describe('a filing that fails', () => {
  afterEach(() => vi.restoreAllMocks());

  it('says matching is still under way and reads the lists again', async () => {
    const { core, store } = await started({ inbox: [receipt(1)] });
    core.fail('file_file', 'detailsWaiting');
    const before = core.called('list_inbox').length;
    store.file();
    await vi.waitFor(() =>
      expect(store.getState().slip?.message).toBe(
        'Ligpit is still matching this paper to its details. Try again in a moment.',
      ),
    );
    await vi.waitFor(() => expect(core.called('list_inbox').length).toBeGreaterThan(before));
    expect(store.getState().files).toHaveLength(1);
    expect(store.getState().files[0]!.id).toBe(1);
    expect(store.getState().slip?.message).not.toMatch(/still in Inbox/);
  });

  it('does not put a moved paper back in Inbox when its later check failed', async () => {
    const { core, store } = await started({ inbox: [receipt(1)] });
    const backendMessage = "This file moved, but Ligpit couldn't finish checking it. Its details are saved.";
    vi.spyOn(ipc, 'fileFile').mockRejectedValueOnce({ code: 'moveFailed', message: backendMessage });
    const before = core.called('list_inbox').length;
    store.file();
    await vi.waitFor(() => expect(store.getState().slip?.message).toBe(backendMessage));
    await vi.waitFor(() => expect(core.called('list_inbox').length).toBeGreaterThan(before));
    expect(store.getState().files).toHaveLength(0);
    expect(store.getState().slip?.message).not.toMatch(/still in Inbox/);
  });

  it('puts the paper back when filing stops before it moves', async () => {
    const { core, store } = await started({ inbox: [receipt(1)] });
    core.fail('file_file', 'indexFailed');
    store.file();
    await vi.waitFor(() => expect(store.getState().files).toHaveLength(1));
    expect(store.getState().files[0]!.id).toBe(1);
    expect(store.getState().slip?.message).toContain('still in Inbox');
  });

  it('shows a paper moved back when undo cannot update the list', async () => {
    const { core, store } = await started({ inbox: [receipt(1)] });
    store.file();
    await vi.waitFor(() => expect(store.getState().slip?.message).toMatch(/Filed in/));
    const message = "This file moved back, but Ligpit couldn't update its list of your papers. Your files are safe in your folder.";
    core.fail('undo_filing', { code: 'moveFailed', message, after: true });
    const before = core.called('list_inbox').length;
    store.undo();
    await vi.waitFor(() => expect(store.getState().slip?.message).toBe(message));
    await vi.waitFor(() => expect(core.called('list_inbox').length).toBeGreaterThan(before));
    expect(store.getState().files).toHaveLength(1);
    expect(store.getState().files[0]!.id).toBe(1);
  });

  it('shows a paper moved back when taking back a change cannot update the list', async () => {
    const { core, store } = await started({ inbox: [receipt(1)] });
    store.file();
    await vi.waitFor(() => expect(store.getState().slip?.message).toMatch(/Filed in/));
    const moved = await ipc.moveFile(1, 'Bills', null);
    await store.moved(moved.file);
    store.changed(1, 'Moved to Bills.', 'Bills', 'Moved back.');
    const message = "This file moved back, but Ligpit couldn't update its list of your papers. Your files are safe in your folder.";
    core.fail('undo_filing', { code: 'moveFailed', message, after: true });
    const before = core.called('list_inbox').length;
    store.undo();
    await vi.waitFor(() => expect(store.getState().slip?.message).toBe(message));
    await vi.waitFor(() => expect(core.called('list_inbox').length).toBeGreaterThan(before));
  });

  it('leaves an open list of drawers on the paper it was opened for', async () => {
    const { core, store } = await started({ inbox: [receipt(1), receipt(2)] });
    const release = core.hold('file_file');
    core.fail('file_file', 'moveFailed');
    store.file();
    store.openMenu(true);
    release();
    await vi.waitFor(() => expect(store.getState().files).toHaveLength(2));
    expect(store.getState().menuOpen).toBe(true);
    expect(store.current()?.id).toBe(2);
  });

  it('does not take the desk from a word being typed', async () => {
    const { core, store } = await started({ inbox: [receipt(1), receipt(2)] });
    document.body.innerHTML = '<section class="say"><span role="textbox" tabindex="0"></span></section>';
    const release = core.hold('file_file');
    core.fail('file_file', 'moveFailed');
    store.file();
    document.querySelector<HTMLElement>('[role="textbox"]')!.focus();
    release();
    await vi.waitFor(() => expect(store.getState().files).toHaveLength(2));
    expect(store.current()?.id).toBe(2);
    document.body.innerHTML = '';
  });
});

describe('a file that changed before filing', () => {
  it('reads the new file and says why, not that it could not be moved', async () => {
    const paper = receipt(1);
    const { core, store } = await started({ inbox: [paper] });
    const sha = 'f'.repeat(64);
    paper.view = { ...paper.view, sha256: sha };
    await core.finishReading(1);
    expect(store.current()?.file.sha256).not.toBe(sha);
    core.fail('file_file', 'fileChanged');
    store.file();
    await vi.waitFor(() => expect(store.getState().slip).not.toBeNull());
    await vi.waitFor(() => expect(store.current()?.file.sha256).toBe(sha));
    expect(store.getState().slip?.message).not.toContain('moved');
    await vi.waitFor(() => expect(store.current()?.ready).toBe(true));
  });
});

/** Holds every suggestion until the test answers it, in any order. */
function answers() {
  const asked: ((store: string) => void)[] = [];
  const paper = receipt(1);
  vi.spyOn(ipc, 'suggestFile').mockImplementation(
    () => new Promise<SuggestionView>((resolve) => asked.push((store) => resolve({ ...paper.suggestion, store }))),
  );
  return { asked, paper };
}

const read = (path: string, state: 'done' | 'partial') => ({
  files: [{ relPath: path, state, detail: null }], total: 1, completed: 1, running: 0, queued: 0, waiting: 0, failed: 0,
});

describe('late suggestions', () => {
  afterEach(() => vi.restoreAllMocks());

  it('keeps the newest answer when an older one arrives after it', async () => {
    const { asked, paper } = answers();
    installFakeCore({ inbox: [paper] });
    const store = createDeskStore();
    await store.start();
    store.progress(read(paper.view.path, 'partial'));
    expect(asked).toHaveLength(2);
    asked[1]!('Newer');
    asked[0]!('Older');
    await new Promise((done) => setTimeout(done, 0));
    expect(store.paper(1)?.store).toBe('Newer');
  });

  it('asks again when the details changed while the answer was on its way', async () => {
    const { asked, paper } = answers();
    installFakeCore({ inbox: [paper] });
    const store = createDeskStore();
    await store.start();
    store.turned(paper.view);
    asked[0]!('Older');
    await vi.waitFor(() => expect(asked).toHaveLength(2));
  });
});

describe('a list of waiting papers that arrives late', () => {
  afterEach(() => vi.restoreAllMocks());

  it('keeps what reading has said since it was asked for', async () => {
    const paper = receipt(1);
    paper.view.ocrState = 'running';
    installFakeCore({ inbox: [paper] });
    const store = createDeskStore();
    await store.start();
    let answer!: () => void;
    vi.spyOn(ipc, 'listInbox').mockImplementationOnce(
      () => new Promise((resolve) => (answer = () => resolve([{ ...paper.view, ocrState: 'running' }]))),
    );
    const late = store.reload();
    store.progress(read(paper.view.path, 'done'));
    answer();
    await late;
    expect(store.current()?.file.ocrState).toBe('done');
  });

  it('does not replace a list asked for after it', async () => {
    const { store, core } = await started({ inbox: [receipt(1)] });
    let answer!: () => void;
    const old = [...[receipt(1)].map((p) => p.view)];
    vi.spyOn(ipc, 'listInbox').mockImplementationOnce(() => new Promise((resolve) => (answer = () => resolve(old))));
    const late = store.reload();
    core.add(receipt(2));
    await store.reload();
    answer();
    await late;
    expect(store.getState().files.map((f) => f.id)).toEqual([1, 2]);
  });
});

describe('a filed paper that finishes being read again', () => {
  it('asks open lists to read it again without moving the chosen paper', async () => {
    const { store } = await started({ inbox: [receipt(1)] });
    const before = store.getState().touched;
    store.progress({
      files: [{ relPath: 'Receipts/2026/2026-10-14_Shop 1_groceries-receipt.jpg', state: 'done', detail: '' }],
      total: 1, completed: 1, running: 0, queued: 0, waiting: 0, failed: 0,
    });
    expect(store.getState().touched.n).toBe(before.n + 1);
    expect(store.getState().touched.id).toBeNull();
  });
});

describe('opening a folder again', () => {
  it('counts the pages afresh', async () => {
    const paper = receipt(1);
    paper.view.ext = 'pdf';
    const { core, store } = await started({ inbox: [paper], pageCount: 5 });
    await vi.waitFor(() => expect(store.getState().pages[1]).toBe(5));
    await store.open();
    await vi.waitFor(() => expect(core.called('get_page_count')).toHaveLength(2));
  });
});

describe('many waiting papers', () => {
  afterEach(() => vi.restoreAllMocks());

  it('does not build a paper again when only another one changed', async () => {
    const { store } = await started({ inbox: [receipt(1), receipt(2)] });
    await vi.waitFor(() => expect(store.paper(2)?.ready).toBe(true));
    const [first, second] = store.papers();
    store.edit(1, { store: 'Tindahan' });
    expect(store.papers()[0]).not.toBe(first);
    expect(store.papers()[1]).toBe(second);
  });

  it('asks again only for each paper whose own reading finished', async () => {
    const papers = Array.from({ length: 80 }, (_, index) =>
      fake(index + 1, 'receipt', { ocr: 'running', store: `Shop ${index + 1}` }));
    const core = installFakeCore({ inbox: papers });
    const store = createDeskStore();
    await store.start();
    for (const paper of papers) {
      store.progress(read(paper.view.path, 'done'));
      await vi.waitFor(() => expect(store.getState().suggestions[paper.view.id]).toBeDefined());
    }
    await new Promise((done) => setTimeout(done, 20));
    const asked: number[] = [];
    for (const args of core.called('describe_files')) {
      asked.push(...(args.ids as number[]));
    }
    for (const args of core.called('suggest_file')) {
      if (args.edits === undefined) asked.push(args.id as number);
    }
    expect(new Set(asked).size).toBe(papers.length);
    expect(asked.length).toBeLessThanOrEqual(papers.length * 2);
  });

  it('never leaves a finished reading with an older suggestion', async () => {
    const paper = receipt(1);
    paper.view = { ...paper.view, ocrState: 'waiting' };
    const asked: ((store: string) => void)[] = [];
    vi.spyOn(ipc, 'suggestFile').mockImplementation(
      () => new Promise<SuggestionView>((resolve) => asked.push((store) => resolve({ ...paper.suggestion, store }))),
    );
    installFakeCore({ inbox: [paper] });
    const store = createDeskStore();
    await store.start();
    await vi.waitFor(() => expect(asked).toHaveLength(1));
    store.progress(read(paper.view.path, 'done'));
    await vi.waitFor(() => expect(asked).toHaveLength(2));
    asked[1]!('After reading');
    asked[0]!('Before reading');
    await new Promise((done) => setTimeout(done, 0));
    expect(store.paper(1)?.store).toBe('After reading');
  });
});

const dropped = (name: string, patch: Partial<ipc.ImportedFile>): ipc.ImportedFile => ({
  sourceName: name, status: 'notAdded', path: null, duplicateOf: null, id: null, code: null, message: null, ...patch,
});
const twin = dropped('a.pdf', { status: 'duplicate', path: 'Inbox/a.pdf', duplicateOf: 'Inbox/a.pdf', id: 1 });

describe('the notice and its folder', () => {
  it('goes when a folder is opened', async () => {
    const { store } = await started({ inbox: [receipt(1)], dropped: [twin] });
    await store.add(['/x/a.pdf']);
    expect(store.getState().notice).not.toBeNull();
    await store.open();
    expect(store.getState().notice).toBeNull();
  });

  it('is not put up by a drop that finishes in another folder', async () => {
    const { core, store } = await started({ inbox: [receipt(1)], dropped: [twin] });
    const release = core.hold('import_paths');
    const adding = store.add(['/x/a.pdf']);
    await store.open();
    release();
    await adding;
    expect(store.getState().notice).toBeNull();
  });
});

describe('files that were left out', () => {
  const away = (n: number) => dropped(`${n}.pdf`, { code: 'notDownloaded', message: 'This file isn’t downloaded yet.' });

  it('counts every kind of refusal and cuts none', () => {
    const notice = noticeFor([
      ...[1, 2, 3, 4, 5].map(away),
      dropped('f', { code: 'folder' }), dropped('e.pdf', { code: 'emptyFile' }), dropped('l.pdf', { code: 'link' }), twin,
    ]);
    const said = notice!.lines.join(' ');
    expect(said).toContain('5 files');
    expect(said).toContain('a.pdf is already in your folder');
    expect(notice!.lines).toHaveLength(5);
  });

  it('keeps an unread notice through a later drop and says the refusals aloud', async () => {
    const results = [dropped('new.pdf', { status: 'imported', id: 9 }), away(1)];
    const { store } = await started({ inbox: [receipt(1)], dropped: results });
    await store.add(['/x/new.pdf', '/x/1.pdf']);
    expect(store.getState().announcement.text).toContain('Added 1 paper to your desk');
    expect(store.getState().announcement.text).toContain('1.pdf wasn’t added');
    vi.spyOn(ipc, 'importPaths').mockResolvedValueOnce([dropped('new.pdf', { status: 'imported', id: 10 })]);
    await store.add(['/x/new.pdf']);
    expect(store.getState().notice?.lines.join(' ')).toContain('1.pdf wasn’t added');
    expect(store.getState().announcement.text).not.toContain('1.pdf');
    // Downloaded and added after all: it is no longer left out.
    vi.spyOn(ipc, 'importPaths').mockResolvedValueOnce([dropped('1.pdf', { status: 'imported', id: 11 })]);
    await store.add(['/x/1.pdf']);
    expect(store.getState().notice).toBeNull();
    store.dismissNotice();
    vi.spyOn(ipc, 'importPaths').mockResolvedValueOnce([away(2)]);
    await store.add(['/x/2.pdf']);
    expect(store.getState().notice?.lines).toHaveLength(1);
    vi.restoreAllMocks();
  });
});

describe('Undo after a filing', () => {
  it('takes back the filing, not a drawer move that answered late', async () => {
    const { core, store } = await started({ inbox: [receipt(1)] });
    const release = core.hold('file_file');
    store.file();
    // The drawer move asked for before this filing answers only now.
    store.changed(7, 'Moved to Bills.', 'Bills', 'Moved back.');
    release();
    await vi.waitFor(() => expect(store.getState().slip?.message).toBe('Filed in Receipts.'));
    store.undo();
    await vi.waitFor(() => expect(core.called('undo_filing')).toEqual([{ id: 1 }]));
  });
});

describe('a folder that goes away and comes back', () => {
  it('keeps the typed words and Undo', async () => {
    const { core, store } = await started({ inbox: [receipt(1), receipt(2)] });
    store.file();
    await vi.waitFor(() => expect(core.filed).toHaveLength(1));
    store.edit(2, { store: 'Typed Shop' });
    core.setStatus({ state: 'missing' });
    await store.checkFolder();
    core.setStatus({ state: 'ready' });
    await store.checkFolder();
    expect(store.getState().phase).toBe('desk');
    await vi.waitFor(() => expect(store.paper(2)?.store).toBe('Typed Shop'));
    store.undo();
    await vi.waitFor(() => expect(core.called('undo_filing')).toEqual([{ id: 1 }]));
  });
});

describe('two drops with one name', () => {
  afterEach(() => vi.restoreAllMocks());

  it('keeps saying the first was left out', async () => {
    const { store } = await started({ inbox: [receipt(1)] });
    vi.spyOn(ipc, 'importPaths').mockResolvedValueOnce([dropped('scan.pdf', { code: 'emptyFile', message: 'It is empty.' })]);
    await store.add(['/A/scan.pdf']);
    vi.spyOn(ipc, 'importPaths').mockResolvedValueOnce([dropped('scan.pdf', { status: 'imported', id: 9 })]);
    await store.add(['/B/scan.pdf']);
    expect(store.getState().notice?.lines.join(' ')).toContain('scan.pdf wasn’t added');
  });
});

describe('words for what went wrong', () => {
  afterEach(() => vi.restoreAllMocks());
  const slip = (store: ReturnType<typeof createDeskStore>) => store.getState().slip?.message;

  it('says a file being filed is open in another app', async () => {
    const { core, store } = await started({ inbox: [receipt(1)] });
    core.fail('file_file', 'fileInUse');
    store.file();
    await vi.waitFor(() => expect(slip(store)).toContain('open in another app'));
  });

  it('says to update when a newer Ligpit saved the details', async () => {
    const { core, store } = await started({ inbox: [receipt(1)] });
    core.fail('file_file', 'newerLigpit');
    store.file();
    await vi.waitFor(() => expect(slip(store)).toContain('Update Ligpit'));
  });

  it('says why Undo of a filing was refused', async () => {
    const { core, store } = await started({ inbox: [receipt(1)] });
    store.file();
    await vi.waitFor(() => expect(core.filed).toHaveLength(1));
    core.fail('undo_filing', 'fileInUse');
    store.undo();
    await vi.waitFor(() => expect(slip(store)).toContain('open in another app'));
  });

  it('says why a drawer Undo was refused, and can try it again', async () => {
    const { core, store } = await started({ inbox: [receipt(1)] });
    core.fail('undo_filing', 'fileInUse');
    store.changed(1, 'Renamed.', 'Receipts', 'Name put back.');
    store.undo();
    await vi.waitFor(() => expect(slip(store)).toContain('open in another app'));
    store.undo();
    await vi.waitFor(() => expect(core.called('undo_filing')).toHaveLength(2));
  });

  it('treats a filing taken back with a later failure as back on the desk', async () => {
    const { core, store } = await started({ inbox: [receipt(1)] });
    store.file();
    await vi.waitFor(() => expect(core.filed).toHaveLength(1));
    const message = "This file moved back, but Ligpit couldn't save its details.";
    const real = ipc.undoFiling;
    vi.spyOn(ipc, 'undoFiling').mockImplementationOnce(async (id) => {
      await real(id);
      throw { code: 'moveFailed', message };
    });
    store.undo();
    await vi.waitFor(() => expect(slip(store)).toBe(message));
    expect(store.getState().files.map((f) => f.id)).toEqual([1]);
  });

  it('says a drawer Undo moved the file back when a later step failed', async () => {
    const { store } = await started({ inbox: [receipt(1)] });
    const message = "This file moved back, but Ligpit couldn't save its details.";
    vi.spyOn(ipc, 'undoFiling').mockRejectedValueOnce({ code: 'moveFailed', message });
    store.changed(1, 'Renamed.', 'Receipts', 'Name put back.');
    store.undo();
    await vi.waitFor(() => expect(slip(store)).toBe(message));
  });

  it('says a chosen folder could not be saved', async () => {
    const { core, store } = await started({ inbox: [receipt(1)] });
    core.fail('vault_use_existing', 'settingsWriteFailed');
    await store.retryFolder('/elsewhere');
    expect(slip(store)).toBe('Ligpit couldn’t save your choice. Check free space and try again.');
  });
});

describe('what a drop says', () => {
  const said = (code: string, names = ['a.pdf']) =>
    noticeFor(names.map((name) => dropped(name, { code, message: 'Engine words.' })))!.lines.join(' ');

  it('says what happened to each and what to do', () => {
    expect(said('readFailed')).toBe('Ligpit couldn’t read a.pdf, so it wasn’t added. Open it to check it works, then add it again.');
    expect(said('changedDuringCopy')).toBe('a.pdf changed while it was being copied, so it wasn’t added. Add it again.');
    expect(said('copyFailed')).toContain('couldn’t be copied');
    expect(said('notFile', ['a', 'b'])).toContain('They aren’t files that can be added.');
    expect(said('vaultChanged', ['a', 'b'])).toContain('Your folder changed. Add them again.');
    expect(said('indexFailed', ['a', 'b'])).toContain('Ligpit couldn’t add them. Your originals are unchanged. Add them again.');
  });
});

const tick = async () => {
  for (let i = 0; i < 3; i += 1) await new Promise((done) => setTimeout(done, 0));
};

const DRAWERS = ['Receipts', 'Warranties', 'Bills'] as const;
const inDrawer = (id: number) => fake(id, 'receipt', { store: `Shop ${id}`, item: 'Groceries', date: '2026-10-14', shelf: DRAWERS[id - 1]! });

/** Files `n` papers, one drawer each, and lets the test answer each filing by itself. */
async function filedUnanswered(n: number) {
  const { core, store } = await started({ inbox: [1, 2, 3].slice(0, n).map(inDrawer) });
  await vi.waitFor(() => expect(store.getState().suggestions[n]).toBeDefined());
  const real = ipc.fileFile;
  const answers: ((ok: boolean) => Promise<void>)[] = [];
  vi.spyOn(ipc, 'fileFile').mockImplementation((id, edits) => new Promise((resolve, reject) => {
    answers[id - 1] = async (ok) => {
      if (ok) await real(id, edits).then(resolve, reject);
      else reject({ code: 'fileInUse' });
      await tick();
    };
  }));
  for (let i = 0; i < n; i += 1) store.file();
  return { core, store, answers };
}

const orders = (ids: number[]): number[][] =>
  ids.length < 2 ? [ids] : ids.flatMap((id) => orders(ids.filter((other) => other !== id)).map((rest) => [id, ...rest]));
const cases = [2, 3].flatMap((n) =>
  orders([1, 2, 3].slice(0, n)).flatMap((order) =>
    Array.from({ length: 2 ** n }, (_, mask) => ({ n, order, failed: order.filter((id) => mask & (1 << (id - 1))) }))));

describe('a slip and the filing its Undo takes back', () => {
  afterEach(() => vi.restoreAllMocks());

  it('a slip never offers to undo a filing it does not name', async () => {
    const { store, answers } = await filedUnanswered(2);
    await answers[0]!(true);
    expect(store.getState().slip?.undo).toBeFalsy();
  });

  it.each(cases)('$n filings answered $order, failing $failed', async ({ n, order, failed }) => {
    const { core, store, answers } = await filedUnanswered(n);
    const answered: number[] = [];
    for (const id of order) {
      await answers[id - 1]!(!failed.includes(id));
      answered.push(id);
      const { slip, filed } = store.getState();
      if (slip?.undo) {
        expect(slip.shelf).toBe(filed.at(-1)!.shelf);
        expect(answered).toContain(filed.at(-1)!.file.id);
      }
      // Words about something that went wrong are not covered by a later success.
      if (answered.some((a) => failed.includes(a))) expect(slip?.undo).toBeFalsy();
    }
    const last = [1, 2, 3].slice(0, n).filter((id) => !failed.includes(id)).at(-1);
    if (!failed.length) expect(store.getState().slip).toMatchObject({ undo: true, shelf: DRAWERS[n - 1] });
    store.undo();
    await tick();
    expect(core.called('undo_filing')).toEqual(last ? [{ id: last }] : []);
  });

  it('leaves a drawer change its Undo when an older filing answers after it', async () => {
    const { store, answers } = await filedUnanswered(2);
    await answers[1]!(true);
    store.changed(7, 'Moved to Bills.', 'Bills', 'Moved back.');
    await answers[0]!(true);
    expect(store.getState().slip?.message).toBe('Moved to Bills.');
  });

  it('keeps the filings in the order they were made when an Undo is refused for now', async () => {
    const { core, store } = await started({ inbox: [inDrawer(1), inDrawer(2), inDrawer(3)] });
    await vi.waitFor(() => expect(store.getState().suggestions[3]).toBeDefined());
    store.file();
    store.file();
    await tick();
    let refuse = () => {};
    vi.spyOn(ipc, 'undoFiling').mockImplementationOnce(() => new Promise((_, reject) => {
      refuse = () => reject({ code: 'fileInUse' });
    }));
    store.undo();
    await tick();
    // File the third while the second's Undo is still waiting.
    store.select(3);
    await vi.waitFor(() => expect(store.current()?.ready).toBe(true));
    store.file();
    await tick();
    refuse();
    await tick();
    expect(store.getState().filed.map((f) => f.file.id)).toEqual([1, 2, 3]);
    store.undo();
    await tick();
    expect(core.called('undo_filing')).toEqual([{ id: 3 }]);
  });
});

describe('Undo after a later move of the last filing', () => {
  it('Undo never skips past the last filing to an older one', async () => {
    const { core, store } = await started({ inbox: [receipt(1), receipt(2)] });
    store.file();
    store.file();
    await vi.waitFor(() => expect(core.filed).toHaveLength(2));
    await tick();
    await store.moved((await ipc.moveFile(2, 'Bills', null)).file);
    store.undo();
    await tick();
    expect(core.called('undo_filing')).toEqual([]);
    expect(store.getState().slip?.message).toBe(NOTES.undoRefused);
  });
});

describe('an Undo that fails', () => {
  it('a failed Undo leaves the desk open', async () => {
    const { core, store } = await started({ inbox: [receipt(1)] });
    store.file();
    await vi.waitFor(() => expect(store.getState().slip?.message).toMatch(/Filed in/));
    core.fail('undo_filing', 'indexFailed');
    store.undo();
    await tick();
    expect(store.getState().phase).toBe('desk');
    expect(store.getState().slip?.message).toBe(NOTES.indexError);
  });

  it('says the paper stayed put when its details could not be saved', async () => {
    const { core, store } = await started({ inbox: [receipt(1)] });
    store.file();
    await vi.waitFor(() => expect(store.getState().slip?.message).toMatch(/Filed in/));
    core.fail('undo_filing', 'metadataFailed');
    store.undo();
    await tick();
    expect(store.getState().slip?.message).toContain('couldn’t be moved, so it’s unchanged');
  });
});

describe('Undo pressed again after a refusal', () => {
  it('Undo refused, then pressed again, never takes back an older paper', async () => {
    const { core, store } = await started({ inbox: [receipt(1), receipt(2)] });
    store.file();
    store.file();
    await vi.waitFor(() => expect(core.filed).toHaveLength(2));
    await tick();
    core.fail('undo_filing', 'undoUnavailable');
    store.undo();
    await tick();
    store.undo();
    await tick();
    expect(core.called('undo_filing')).toEqual([{ id: 2 }]);
    expect(store.getState().slip?.message).toBe(NOTES.undoRefused);
  });
});

describe('a drawer Undo that waited behind another command', () => {
  it('does not come back in front of a filing made while it waited', async () => {
    const { core, store } = await started({ inbox: [receipt(2)] });
    let release = () => {};
    void store.inTurn(() => new Promise<void>((done) => (release = done)));
    store.changed(1, 'Renamed.', 'Receipts', 'Name put back.');
    core.fail('undo_filing', 'fileInUse');
    store.undo();
    store.file();
    await vi.waitFor(() => expect(core.filed).toHaveLength(1));
    release();
    await tick();
    core.fail('undo_filing', null);
    store.undo();
    await tick();
    expect(core.called('undo_filing')).toEqual([{ id: 1 }, { id: 2 }]);
  });
});

describe('typed words reach the core', () => {
  it('sends a typed date and item (T1)', async () => {
    const { core, store } = await started({ inbox: [receipt(1)] });
    store.edit(1, { date: '2025-02-03', item: 'Hammer' });
    store.file();
    await vi.waitFor(() => expect(core.filed).toHaveLength(1));
    expect(core.filed[0]!.edits).toEqual({ shelf: 'Receipts', date: '2025-02-03', item: 'Hammer' });
  });

  it('files nothing while a typed reminder date cannot be read (T3)', async () => {
    const { core, store } = await started({ inbox: [receipt(1)] });
    store.edit(1, { badRemind: 'someday' });
    store.file();
    expect(core.called('file_file')).toHaveLength(0);
    expect(store.getState().files).toHaveLength(1);
  });
});

describe('what happens after a command fails', () => {
  const filedOne = async () => {
    const all = await started({ inbox: [receipt(1)] });
    all.store.file();
    await vi.waitFor(() => expect(all.store.getState().slip?.message).toBe('Filed in Receipts.'));
    return all;
  };

  it('says nothing in a folder opened since (T4)', async () => {
    const { core, store } = await started({ inbox: [receipt(1)] });
    const release = core.hold('file_file');
    core.fail('file_file', 'moveFailed');
    store.file();
    await store.open();
    release();
    await new Promise((done) => setTimeout(done, 0));
    expect(store.getState().slip).toBeNull();
    expect(store.getState().files.map((f) => f.id)).toEqual([1]);
  });

  it('keeps a moved paper in its drawer when only the index is behind (T5)', async () => {
    const { core, store } = await started({ inbox: [receipt(1)] });
    const message = 'This file moved, but Ligpit couldn’t update its list of your papers. Your files are safe in your folder.';
    core.fail('file_file', { code: 'moveFailed', message, after: true });
    store.file();
    await vi.waitFor(() => expect(store.getState().slip?.message).toBe(message));
    expect(store.getState().files).toHaveLength(0);
    expect(core.inbox()).toEqual([]);
  });

  it('lists a paper that reading mentions and the desk does not have (T9)', async () => {
    const { core, store } = await started({ inbox: [receipt(1)] });
    const second = receipt(2);
    core.add(second);
    store.progress(read(second.view.path, 'done'));
    await vi.waitFor(() => expect(store.getState().files.map((f) => f.id)).toEqual([1, 2]));
  });

  it('says a vanished file is gone, not that it could not be moved (T10)', async () => {
    const { core, store } = await started({ inbox: [receipt(1)] });
    core.fail('file_file', 'fileMissing');
    store.file();
    await vi.waitFor(() => expect(store.getState().slip?.message).toBe(NOTES.fileGone));
  });

  it('says a move cannot be undone (T11)', async () => {
    const { core, store } = await filedOne();
    core.fail('undo_filing', 'undoUnavailable');
    store.changed(1, 'Renamed.', 'Receipts', 'Name put back.');
    store.undo();
    await vi.waitFor(() => expect(store.getState().slip?.message).toBe(NOTES.undoRefused));
  });

  it('can try Undo again after a passing failure (T12)', async () => {
    const { core, store } = await filedOne();
    core.fail('undo_filing', 'moveFailed');
    store.undo();
    await vi.waitFor(() => expect(store.getState().files).toHaveLength(0));
    await vi.waitFor(() => expect(core.called('undo_filing')).toHaveLength(1));
    await vi.waitFor(() => expect(store.getState().slip?.message).toBe(
      'This file couldn’t be moved, so it’s unchanged. Check that its folder can be written to.',
    ));
    expect(store.getState().filed[0]!.undone).toBe(false);
    core.fail('undo_filing', null);
    store.undo();
    await vi.waitFor(() => expect(core.inbox()).toEqual([1]));
    expect(store.getState().files.map((f) => f.id)).toEqual([1]);
  });

  it('keeps the paper on the desk when Undo moved it and only the index failed (T13)', async () => {
    const { core, store } = await filedOne();
    const message = 'This file moved back, but Ligpit couldn’t update its list of your papers. Your files are safe in your folder.';
    core.fail('undo_filing', { code: 'moveFailed', message, after: true });
    store.undo();
    await vi.waitFor(() => expect(store.getState().slip?.message).toBe(message));
    expect(store.getState().files.map((f) => f.id)).toEqual([1]);
    expect(core.inbox()).toEqual([1]);
  });
});

type ActionName = 'add' | 'file' | 'word' | 'drawer' | 'turn' | 'remove' | 'undo' | 'search'
  | 'toggleDrawer' | 'preview' | 'late' | 'refusal' | 'closeOpen' | 'layers';

const WORDS = ['Alpha', 'Beta', 'Gamma', 'Delta', 'Harbour', 'Lamp', 'Note', 'Water'];
const DATES = ['2026-03-14', '2025-02-03', '2026-11-02', '2024-12-31', '2026-07-04'];
const SEARCHES = ['harbour', 'receipt', 'groceries', 'Total', 'water', 'alpha', 'zzzz', 'records'];
const SHELF_LIST = [...SHELVES] as Shelf[];
const FAIL_CMDS = ['file_file', 'move_file', 'rename_file', 'remove_file', 'undo_filing', 'read_again', 'restore_removed', 'rotate_file'];

function rngFor(seed: number) {
  let state = seed >>> 0 || 1;
  return (n: number) => {
    state = (Math.imul(1664525, state) + 1013904223) >>> 0;
    return state % n;
  };
}
const pick = <T>(rng: (n: number) => number, list: readonly T[]): T => list[rng(list.length)]!;

interface World {
  seed: number;
  rng: (n: number) => number;
  core: FakeCore;
  store: ReturnType<typeof createDeskStore>;
  typed: Map<number, Edits>;
  filed: FileView[];
  drawerShelf: Shelf | null;
  drawerRows: FileView[];
  drawerSelected: number | null;
  previewId: number | null;
  log: string[];
  releases: (() => void)[];
}

async function drain() {
  for (let i = 0; i < 8; i += 1) await Promise.resolve();
}

async function settle(world: World) {
  for (const release of world.releases.splice(0)) release();
  for (let round = 0; round < 120; round += 1) {
    await drain();
    if (world.core.pending() === 0) {
      await drain();
      if (world.core.pending() === 0) return;
    }
    await new Promise<void>((done) => setTimeout(done, 0));
  }
  throw new Error(`waits still running: ${world.core.pending()} reading(s) left`);
}

function planFor(seed: number): ActionName[] {
  const rng = rngFor(seed * 7 + 13);
  const count = 100 + rng(101);
  const required: ActionName[] = [
    'add', 'file', 'word', 'drawer', 'turn', 'remove', 'undo', 'undo', 'search', 'toggleDrawer', 'preview',
    'preview', 'late', 'refusal', 'refusal', 'closeOpen', 'layers',
  ];
  for (let i = required.length - 1; i > 0; i -= 1) {
    const j = rng(i + 1);
    [required[i], required[j]] = [required[j]!, required[i]!];
  }
  const weighted: ActionName[] = [
    'add', 'add', 'file', 'file', 'file', 'word', 'word', 'word', 'drawer', 'drawer', 'turn',
    'remove', 'undo', 'undo', 'search', 'search', 'toggleDrawer', 'preview', 'preview', 'late',
    'refusal', 'refusal', 'closeOpen', 'layers',
  ];
  const plan = [...required];
  while (plan.length < count) plan.push(pick(rng, weighted));
  return plan;
}

async function scanFiled(): Promise<FileView[]> {
  const lists = await Promise.all(SHELF_LIST.map((shelf) => listShelf(shelf)));
  return lists.flat();
}

function draftFor(world: World, id: number, patch: Edits) {
  world.typed.set(id, { ...world.typed.get(id), ...patch });
}

async function pickFiled(world: World): Promise<FileView | null> {
  world.filed = await scanFiled();
  return world.filed.length ? pick(world.rng, world.filed) : null;
}

async function actAdd(world: World) {
  const count = world.rng(5) === 0 ? 2 : 1;
  const paths = Array.from({ length: count }, (_, i) => `/made-up/Drop/paper-${world.log.length}-${i}.png`);
  await world.store.add(paths);
}

async function actFile(world: World) {
  const { store, rng } = world;
  const desk = store.getState().files;
  if (!desk.length) return;
  const id = pick(rng, desk).id;
  store.select(id);
  const paper = store.current();
  if (!paper) return;
  if (!paper.shelf) {
    const shelf = pick(rng, SHELF_LIST);
    store.chooseShelf(shelf);
    draftFor(world, id, { shelf });
  }
  store.file();
}

async function actWord(world: World) {
  const { store, rng } = world;
  const desk = store.getState().files;
  if (!desk.length) return;
  const id = pick(rng, desk).id;
  store.select(id);
  const choice = rng(14);
  let patch: Edits;
  if (choice < 4) patch = { item: pick(rng, WORDS) };
  else if (choice < 7) patch = { store: pick(rng, WORDS) };
  else if (choice < 9) patch = { name: pick(rng, WORDS).toLowerCase() };
  else if (choice < 10) patch = { date: pick(rng, DATES) };
  else if (choice < 11) patch = { remind: pick(rng, DATES) };
  else if (choice < 13) patch = { badRemind: 'someday' };
  else patch = { badDate: 'not a date' };
  store.edit(id, patch);
  draftFor(world, id, patch);
}

async function actDrawer(world: World) {
  const { store, rng } = world;
  const desk = store.getState().files;
  if (!desk.length) return;
  const id = pick(rng, desk).id;
  store.select(id);
  const shelf = pick(rng, SHELF_LIST);
  store.chooseShelf(shelf);
  draftFor(world, id, { shelf });
}

async function actTurn(world: World) {
  const { store, rng } = world;
  const desk = store.getState().files;
  const target = rng(2) === 0 && desk.length
    ? pick(rng, desk)
    : (await pickFiled(world)) ?? (desk.length ? pick(rng, desk) : null);
  if (!target) return;
  const before = await getFile(target.id);
  const clockwise = rng(2) === 0;
  const turned = await rotateFile(target.id, clockwise);
  store.turned(turned);
  const expected = (before.rotatedDeg + (clockwise ? 90 : 270)) % 360;
  if (turned.rotatedDeg !== expected) throw new Error(`turn of ${target.id}: expected ${expected}, got ${turned.rotatedDeg}`);
}

async function actRemove(world: World) {
  const { store, rng } = world;
  const desk = store.getState().files;
  await pickFiled(world);
  const candidates: number[] = [...desk.map((f) => f.id), ...world.filed.map((f) => f.id)];
  if (!candidates.length) return;
  const id = pick(rng, candidates);
  try {
    const check = await removalCheck(id);
    if (!check.canTrash) return;
    const removed = await removeFile(id);
    if (world.previewId === id) world.previewId = null;
    if (world.drawerSelected === id) world.drawerSelected = null;
    await store.takenOff(removed.file, 'Copy moved to the Trash. Your original is unchanged.', async () => {
      const { file } = await restoreRemoved(id);
      await store.broughtBack(file);
    });
  } catch (error) {
    const code = errorCode(error);
    if (code === 'fileMissing' || code === 'notFound') await store.reload();
  }
}

async function actUndo(world: World) {
  const { core, store, rng } = world;
  const holds = rng(3) === 0;
  if (holds) {
    const release = core.holdNext('undo_filing');
    world.releases.push(release);
    store.undo();
    store.undo();
    release();
  } else {
    store.undo();
    if (rng(3) === 0) store.undo();
  }
}

async function actSearch(world: World) {
  const answer = await search(
    pick(world.rng, SEARCHES),
    world.rng(4) === 0 ? { typedDate: { from: pick(world.rng, DATES), to: pick(world.rng, DATES) } } : {},
  );
  const seen = new Set<number>();
  for (const hit of answer.results) {
    if (seen.has(hit.id)) throw new Error(`search shows paper ${hit.id} twice`);
    seen.add(hit.id);
  }
}

async function actToggleDrawer(world: World) {
  if (world.drawerShelf !== null) {
    world.drawerShelf = null;
    world.drawerRows = [];
    world.drawerSelected = null;
    return;
  }
  const shelf = pick(world.rng, SHELF_LIST);
  world.drawerShelf = shelf;
  world.drawerRows = await listShelf(shelf);
  world.drawerSelected = world.drawerRows.length ? pick(world.rng, world.drawerRows).id : null;
}

async function actPreview(world: World) {
  if (world.previewId !== null) {
    world.previewId = null;
    return;
  }
  const { store, rng } = world;
  const desk = store.getState().files;
  const rows = world.drawerShelf ? await listShelf(world.drawerShelf) : [];
  const options: number[] = [...desk.map((f) => f.id), ...rows.map((f) => f.id)];
  if (!options.length) return;
  const preferred = world.drawerSelected !== null && options.includes(world.drawerSelected)
    ? world.drawerSelected
    : pick(rng, options);
  const id = rng(2) === 0 ? pick(rng, options) : preferred;
  world.previewId = id;
  const view = await getFile(id);
  if (view.id !== id) throw new Error(`preview asked for ${id} and got ${view.id}`);
  await getPreviewText(id);
  await getPageCount(id);
  const image = await getPageImage(id, 1, 800);
  if (!(image instanceof ArrayBuffer) || image.byteLength === 0) throw new Error('preview page image was empty');
}

async function actLate(world: World) {
  const { core, store, rng } = world;
  const desk = store.getState().files.filter((f) => store.getState().suggestions[f.id]);
  if (!desk.length) return;
  const id = pick(rng, desk).id;
  store.select(id);
  const releaseOld = core.holdNext('suggest_file');
  world.releases.push(releaseOld);
  store.edit(id, { name: 'old name' });
  await drain();
  const releaseNew = core.holdNext('suggest_file');
  world.releases.push(releaseNew);
  store.edit(id, { name: 'new name' });
  await drain();
  // The newer answer arrives first; the older one must not put its name back.
  releaseNew();
  await drain();
  releaseOld();
  await settle(world);
  const filename = store.getState().filenames[id] ?? '';
  if (!filename.includes('new-name')) throw new Error(`late answer replaced the newer name: ${filename}`);
  if (filename.includes('old-name')) throw new Error(`late answer put the old words back: ${filename}`);
  draftFor(world, id, { name: 'new name' });
}

async function actRefusal(world: World) {
  const { core, store, rng } = world;
  const desk = store.getState().files;
  const kind = rng(6);
  try {
    if (kind <= 1 && desk.length) {
      // A filing refused before or after the file moved.
      const id = pick(rng, desk).id;
      store.select(id);
      const paper = store.current();
      if (!paper) return;
      if (!paper.shelf) {
        const shelf = pick(rng, SHELF_LIST);
        store.chooseShelf(shelf);
        draftFor(world, id, { shelf });
      }
      if (rng(2) === 0) {
        const message = "This file moved, but Ligpit couldn't update its list of your papers. Your files are safe in your folder.";
        core.fail('file_file', { code: 'moveFailed', message, after: true });
      } else {
        core.fail('file_file', pick(rng, ['moveFailed', 'fileChanged', 'fileMissing', 'indexFailed']));
      }
      store.file();
    } else if (kind === 2) {
      const moved = await pickFiled(world);
      if (!moved) return;
      const shelf = pick(rng, SHELF_LIST);
      const after = rng(2) === 0;
      if (after) {
        core.fail('move_file', {
          code: 'moveFailed',
          message: "This file moved, but Ligpit couldn't save all its details. It will repair this when it next starts.",
          after: true,
        });
      } else {
        core.fail('move_file', pick(rng, ['fileInUse', 'fileChanged', 'metadataFailed', 'newerLigpit']));
      }
      try {
        const result = await moveFile(moved.id, shelf);
        await store.moved(result.file);
        store.changed(moved.id, `Moved to ${shelf}.`, shelf, 'Moved back.');
      } catch (error) {
        const code = errorCode(error);
        const message = (error as { message?: string }).message;
        if (code === 'indexFailed' || movedButNotChecked(code, message)) {
          await store.lost(moved.id, moved.shelf ?? pick(rng, SHELF_LIST));
        }
      }
    } else if (kind === 3) {
      const filed = await pickFiled(world);
      if (!filed) return;
      core.fail('rename_file', pick(world.rng, ['metadataFailed', 'fileChanged', 'invalidName']));
      await renameFile(filed.id, pick(world.rng, WORDS)).catch(() => undefined);
    } else if (kind === 4) {
      await pickFiled(world);
      const deskIds = store.getState().files.map((f) => f.id);
      const candidates = [...deskIds, ...world.filed.map((f) => f.id)];
      if (!candidates.length) return;
      const id = pick(rng, candidates);
      const code = pick(world.rng, ['noTrash', 'fileMissing', 'fileChanged']);
      core.fail('remove_file', code);
      try {
        await removeFile(id);
      } catch (error) {
        if (errorCode(error) === 'fileMissing' || errorCode(error) === 'notFound') await store.reload();
      }
    } else {
      const deskIds = store.getState().files.map((f) => f.id);
      const filed = await pickFiled(world);
      const target = filed && rng(2) === 0 ? filed : deskIds.length ? desk[0] : null;
      if (!target) return;
      if (rng(2) === 0) {
        core.fail('read_again', pick(rng, ['readFailed', 'needsPassword']));
        await readAgain(target.id).catch(() => undefined);
      } else if (rng(2) === 0) {
        const message = "This file moved back, but Ligpit couldn't undo all its details. Check them.";
        core.fail('undo_filing', { code: 'moveFailed', message, after: true });
        store.undo();
      } else {
        core.fail('undo_filing', 'undoUnavailable');
        store.undo();
      }
    }
  } finally {
    for (const cmd of FAIL_CMDS) core.fail(cmd, null);
  }
}

async function actCloseOpen(world: World) {
  const { store } = world;
  const desk = store.getState().files;
  if (desk.length) {
    const id = pick(world.rng, desk).id;
    try {
      const queued = await readAgain(id);
      store.turned(queued);
    } catch {
      // A locked or missing paper refuses before any reading starts.
    }
  }
  await store.open();
  if (world.drawerShelf !== null) {
    world.drawerRows = await listShelf(world.drawerShelf);
    if (world.drawerSelected !== null && !world.drawerRows.some((row) => row.id === world.drawerSelected)) {
      world.drawerSelected = null;
    }
  }
  if (world.previewId !== null && !(await getFile(world.previewId).catch(() => null))) {
    world.previewId = null;
  }
}

async function actLayers(world: World) {
  world.previewId = null;
  world.drawerShelf = null;
  world.drawerRows = [];
  world.drawerSelected = null;
  world.store.openMenu(false);
  world.store.showDesk();
}

async function perform(world: World, action: ActionName) {
  switch (action) {
    case 'add': return actAdd(world);
    case 'file': return actFile(world);
    case 'word': return actWord(world);
    case 'drawer': return actDrawer(world);
    case 'turn': return actTurn(world);
    case 'remove': return actRemove(world);
    case 'undo': return actUndo(world);
    case 'search': return actSearch(world);
    case 'toggleDrawer': return actToggleDrawer(world);
    case 'preview': return actPreview(world);
    case 'late': return actLate(world);
    case 'refusal': return actRefusal(world);
    case 'closeOpen': return actCloseOpen(world);
    case 'layers': return actLayers(world);
  }
}

async function check(world: World) {
  const { core, store } = world;
  const state = store.getState();
  const fail = (message: string) => {
    throw new Error(`seed ${world.seed}: ${message}\nsteps:\n${world.log.join('\n')}`);
  };
  if (state.phase !== 'desk') fail(`phase is ${state.phase}`);
  const inbox = await listInbox();
  const deskIds = state.files.map((file) => file.id);
  if (new Set(deskIds).size !== deskIds.length) fail(`paper shown twice on desk: ${deskIds.join(', ')}`);
  const expectedInbox = inbox.map((file) => file.id).sort((a, b) => a - b);
  const shownDesk = [...deskIds].sort((a, b) => a - b);
  if (JSON.stringify(shownDesk) !== JSON.stringify(expectedInbox)) {
    fail(`desk shows [${shownDesk.join(',')}] but Inbox holds [${expectedInbox.join(',')}]`);
  }
  const deskPaths = state.files.map((file) => file.path);
  if (new Set(deskPaths).size !== deskPaths.length) fail(`path shown twice on desk: ${deskPaths.join(', ')}`);
  for (const file of state.files) if (!file.path.startsWith('Inbox/')) fail(`desk paper ${file.id} has path ${file.path}`);

  const summaries = await shelfSummary();
  const lists = await Promise.all(SHELF_LIST.map((shelf) => listShelf(shelf)));
  const allIds = new Set<number>(deskIds);
  for (let index = 0; index < SHELF_LIST.length; index += 1) {
    const shelf = SHELF_LIST[index]!;
    const rows = lists[index]!;
    const ids = rows.map((file) => file.id);
    if (new Set(ids).size !== ids.length) fail(`drawer ${shelf} shows a paper twice: ${ids.join(', ')}`);
    for (const id of ids) {
      if (allIds.has(id)) fail(`paper ${id} appears in more than one place`);
      allIds.add(id);
    }
    const count = summaries.find((entry) => entry.shelf === shelf)?.count ?? 0;
    if (rows.length !== count) fail(`drawer ${shelf} lists ${rows.length} papers but says ${count}`);
    for (const row of rows) {
      if (row.shelf !== shelf) fail(`drawer ${shelf} lists paper ${row.id} with shelf ${row.shelf}`);
      if (!row.path.startsWith(`${shelf}/`)) fail(`drawer ${shelf} lists paper ${row.id} at ${row.path}`);
    }
  }

  if (state.files.length === 0) {
    if (state.currentId !== null) fail(`chosen paper ${state.currentId} does not exist`);
  } else {
    if (state.currentId === null) fail('papers are on the desk but none is chosen');
    if (!state.files.some((file) => file.id === state.currentId)) fail(`chosen paper ${state.currentId} is not on the desk`);
    if (!store.paper(state.currentId)) fail(`chosen paper ${state.currentId} cannot be read`);
  }
  if (world.previewId !== null) {
    const view = await getFile(world.previewId).catch(() => null);
    if (!view) fail(`preview is open on missing paper ${world.previewId}`);
  }
  if (world.drawerSelected !== null && world.drawerShelf !== null) {
    const rows = lists[SHELF_LIST.indexOf(world.drawerShelf)] ?? [];
    // A paper can leave an open drawer (a move, an Undo): the open drawer just no longer has it chosen.
    if (!rows.some((row) => row.id === world.drawerSelected)) world.drawerSelected = null;
  }

  const allFiled = lists.flat();
  for (const [id, typed] of world.typed) {
    if (state.files.some((file) => file.id === id)) {
      const edits = state.edits[id] ?? {};
      for (const [key, value] of Object.entries(typed)) {
        if (value === undefined) continue;
        if (edits[key as keyof Edits] !== value) {
          fail(`typed ${key}=${String(value)} on paper ${id} was lost (now ${JSON.stringify(edits)})`);
        }
      }
      continue;
    }
    const filed = allFiled.find((file) => file.id === id);
    if (!filed) continue;
    if (typed.badDate !== undefined || typed.badRemind !== undefined) {
      fail(`paper ${id} was filed while a typed date could not be read: ${JSON.stringify(typed)}`);
    }
    if (typed.date !== undefined && filed.date !== typed.date) fail(`typed date on paper ${id} was lost when filed`);
    if (typed.store !== undefined && filed.store !== typed.store) fail(`typed store on paper ${id} was lost when filed`);
    if (typed.item !== undefined && filed.item !== typed.item) fail(`typed item on paper ${id} was lost when filed`);
    if (typed.remind !== undefined && filed.dueDate !== typed.remind) fail(`typed reminder on paper ${id} was lost when filed`);
    const namePart = typed.name?.toLowerCase().replace(/[^a-z0-9]+/g, '-') ?? '';
    if (typed.name !== undefined && !filed.filename.toLowerCase().includes(namePart)) {
      fail(`typed name on paper ${id} was lost when filed (${filed.filename})`);
    }
  }

  if (core.pending() !== 0) fail(`${core.pending()} reading(s) still running`);
  if (state.adding !== null) fail('adding files is still showing');
  if (state.slowRead) fail('slow reading is still showing');
  if (state.progress && state.progress.running + state.progress.queued > 0) {
    fail(`reading still running: ${state.progress.running + state.progress.queued}`);
  }
}

async function runSeed(seed: number) {
  const papers = [
    fake(1, 'receipt', { date: '2026-03-14', shelf: 'Receipts' }),
    fake(2, 'bill', { date: '2026-11-02', shelf: 'Bills' }),
    fake(3, 'warranty', { date: '2026-01-20', shelf: 'Warranties' }),
    fake(4, 'letter', { date: '2025-12-31', shelf: 'Important' }),
  ];
  const core = installFakeCore({
    inbox: papers,
    shelves: SHELF_LIST.map(() => [0, null] as [number, string | null]),
    pageImage: async () => new ArrayBuffer(16),
  });
  const store = createDeskStore();
  const world: World = {
    seed, rng: rngFor(seed), core, store,
    typed: new Map(), filed: [], drawerShelf: null, drawerRows: [], drawerSelected: null, previewId: null,
    log: [], releases: [],
  };
  const plan = planFor(seed);
  world.log.push(`seed ${seed} plan: ${plan.join(', ')}`);
  const stops: (() => void)[] = [];
  try {
    stops.push(await onOcrProgress(store.progress));
    stops.push(await onImportProgress(store.importProgress));
    await store.start();
    await settle(world);
    await check(world);
    for (let i = 0; i < plan.length; i += 1) {
      const action = plan[i]!;
      world.log.push(`step ${String(i + 1).padStart(3, '0')}: ${action}`);
      try {
        await perform(world, action);
        await settle(world);
        await check(world);
      } catch (error) {
        const message = error instanceof Error ? `${error.message}\n${error.stack ?? ''}` : String(error);
        throw new Error(`step ${i + 1} (${action}) failed\n${message}`);
      } finally {
        for (const release of world.releases.splice(0)) release();
        for (const cmd of FAIL_CMDS) core.fail(cmd, null);
      }
    }
  } catch (error) {
    const message = error instanceof Error ? error.message : String(error);
    throw new Error(`seed ${seed} failed: ${message}\n${world.log.join('\n')}`);
  } finally {
    for (const stop of stops) stop();
    for (const release of world.releases.splice(0)) release();
  }
}


describe('a random day on the window', () => {
  afterEach(() => clearMocks());

  it('keeps the desk, drawers and typed words consistent across 100+ random steps', async () => {
    const env = (globalThis as { process?: { env?: Record<string, string | undefined> } }).process?.env ?? {};
    const start = Number(env.LIGPIT_WINDOW_RANDOM_START ?? 1);
    const seeds = Number(env.LIGPIT_WINDOW_RANDOM_SEEDS ?? 2);
    const failures: string[] = [];
    for (let offset = 0; offset < seeds; offset += 1) {
      const seed = start + offset;
      try {
        await runSeed(seed);
      } catch (error) {
        failures.push(error instanceof Error ? error.message : String(error));
        if (seeds <= 4) break;
      }
    }
    expect(failures).toEqual([]);
  }, 120_000);
});
