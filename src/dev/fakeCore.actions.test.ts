// Tests for the pretend core's paper actions used by the drawer and preview buttons.
import { afterEach, describe, expect, it } from 'vitest';
import { clearMocks } from '@tauri-apps/api/mocks';
import { titleFromFilename } from '../features/desk/format';
import { installFakeCore } from './fakeCore';
import { fake } from './papers';
import {
  fileFile, getFile, listShelf, moveFile, onOcrProgress, readAgain, renameFile, rotateFile, shelfSummary, undoFiling,
} from '../lib/ipc';

afterEach(() => clearMocks());

describe('fake core paper actions', () => {
  it('edits a made-up paper already in a drawer, keeps its turn and undoes one step', async () => {
    const core = installFakeCore({ shelves: [[2, null], [0, null], [0, null], [0, null], [0, null], [0, null]] });
    const before = await listShelf('Receipts');
    expect(before.map((paper) => paper.id)).toEqual([10000, 10001]);
    const paper = before[0]!;
    const moved = await moveFile(paper.id, 'Bills', '2025-02-03');
    expect(moved.file.shelf).toBe('Bills');
    expect(moved.file.year).toBe(2025);
    expect(moved.file.filename).toBe(paper.filename.replace(paper.date!, '2025-02-03'));
    expect(moved.file.path).toBe(`Bills/2025/${moved.file.filename}`);
    expect(core.called('move_file')).toEqual([{ id: paper.id, shelf: 'Bills', date: '2025-02-03' }]);
    expect((await listShelf('Receipts')).map((file) => file.id)).toEqual([10001]);

    const turned = await rotateFile(paper.id, true);
    expect(turned.rotatedDeg).toBe(90);
    expect((await listShelf('Bills')).find((file) => file.id === paper.id)?.rotatedDeg).toBe(90);

    const renamed = await renameFile(paper.id, 'Café facture');
    expect(renamed.file.filename).toBe(`Café facture.${paper.ext}`);
    const undone = await undoFiling(paper.id);
    expect(undone.file.filename).toBe(moved.file.filename);
    expect(undone.file.shelf).toBe('Bills');
    expect(undone.file.rotatedDeg).toBe(90);
    await expect(undoFiling(paper.id)).rejects.toMatchObject({ code: 'undoUnavailable' });
    expect((await getFile(paper.id)).rotatedDeg).toBe(90);
  });

  it('answers read_again queued first, then sends running and done progress', async () => {
    const core = installFakeCore({ shelves: [[1, null], [0, null], [0, null], [0, null], [0, null], [0, null]] });
    const [paper] = await listShelf('Receipts');
    const states: string[] = [];
    const unlisten = await onOcrProgress((progress) => {
      for (const file of progress.files) states.push(file.state);
    });
    const queued = await readAgain(paper!.id);
    expect(queued.ocrState).toBe('queued');
    await new Promise((resolve) => setTimeout(resolve, 30));
    expect(states).toEqual(['running', 'done']);
    expect((await getFile(paper!.id)).ocrState).toBe('done');
    unlisten();
    expect(core.called('read_again')).toEqual([{ id: paper!.id }]);
  });

  it('keeps a typed name when it does not start with the previous date', async () => {
    installFakeCore({ shelves: [[1, null], [0, null], [0, null], [0, null], [0, null], [0, null]] });
    const [paper] = await listShelf('Receipts');
    const renamed = await renameFile(paper!.id, '2024-01-01_typed');
    expect(renamed.file.filename).toBe(`2024-01-01_typed.${paper!.ext}`);
    const moved = await moveFile(paper!.id, 'Bills', '2025-02-03');
    expect(moved.file.filename).toBe(`2024-01-01_typed.${paper!.ext}`);
    expect(moved.file.date).toBe('2025-02-03');
  });
});

describe('fake core filing', () => {
  it('names the file from the changed words, as the sentence shows it under "Saved as"', async () => {
    const paper = fake(1, 'warranty');
    installFakeCore({ inbox: [paper] });
    const { file } = await fileFile(1, { shelf: 'Warranties', item: 'hedge cutter' });
    expect(file.filename).toBe('2026-03-04_Harbourside_hedge-cutter-warranty.pdf');
    expect(titleFromFilename(file.filename)).toBe('Hedge cutter warranty, Harbourside');
    const drawer = (await shelfSummary()).find((s) => s.shelf === 'Warranties')!;
    expect(drawer.lastFiledTitle).toBe(file.filename);
  });
});
