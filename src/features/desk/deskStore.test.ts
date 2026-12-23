import { act } from '@testing-library/react';
import { afterEach, describe, expect, it, vi } from 'vitest';
import { installFakeCore } from '../../dev/fakeCore';
import { fake } from '../../dev/papers';
import * as ipc from '../../lib/ipc';
import { listShelf, type SuggestionView } from '../../lib/ipc';
import { createDeskStore, noticeFor } from './deskStore';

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
    await vi.waitFor(() => expect(store.current()?.filename).toBe('2026-10-14_Tindahan_groceries-receipt (2).jpg'));
    expect(store.current()?.id).toBe(1);
    await vi.waitFor(() => expect(core.filed.filter((entry) => entry.id === 1)).toHaveLength(0));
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
    core.fail('undo_filing', 'moveFailed', message);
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
    core.fail('undo_filing', 'moveFailed', message);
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
  it('does not build a paper again when only another one changed', async () => {
    const { store } = await started({ inbox: [receipt(1), receipt(2)] });
    await vi.waitFor(() => expect(store.paper(2)?.ready).toBe(true));
    const [first, second] = store.papers();
    store.edit(1, { store: 'Tindahan' });
    expect(store.papers()[0]).not.toBe(first);
    expect(store.papers()[1]).toBe(second);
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
