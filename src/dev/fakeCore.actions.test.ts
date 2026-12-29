// Tests for the pretend core's paper actions used by the drawer and preview buttons.
import { afterEach, describe, expect, it, vi } from 'vitest';
import { clearMocks } from '@tauri-apps/api/mocks';
import { titleFromFilename } from '../features/desk/format';
import { FAILURE_MESSAGES, installFakeCore, normalizeRequestedFilename, sanitizeComponent } from './fakeCore';
import { SAMPLE_QR } from './fakeQr';
import { fake } from './papers';
import {
  comingUp, doneReminder, fileFile, getFile, getLoginStart, getReminderSettings, getPreviewText, listInbox, listReminders, listShelf, moneyGet, moneySet, moneyUndo, moveFile, onOcrProgress, readAgain, recentFilings,
  qrImage, qrKeep, qrList, qrNotCode, qrOpen, qrOpenLink, qrSetLabels,
  removalCheck, removeFile, removeReminder, renameFile, requestNotificationPermission, restoreRemoved, rotateFile, search, setLoginStart, setReminder, setReminderNotices, setReminderTimes, shelfSummary, snoozeReminder, suggestFile, undoDone, undoSnooze, undoFiling, vaultUseExisting,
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
    await vi.waitFor(() => expect(states).toEqual(['running', 'done']));
    await vi.waitFor(async () => expect((await getFile(paper!.id)).ocrState).toBe('done'));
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
  it('remembers Money in for a shop and starts the next paper as in until undo', async () => {
    const money = {
      totalMinor: '4500', currency: 'PHP', moneyDirection: 'out' as const, amountNeedsCheck: false, currencyIsGuess: false,
    };
    const a = fake(1, 'receipt', { date: '2026-04-17', store: 'Corner Shop' });
    a.suggestion.money = money;
    const b = fake(2, 'receipt', { date: '2026-04-18', store: 'CORNER SHOP CORP.' });
    b.suggestion.money = { ...money, totalMinor: '6000' };
    const core = installFakeCore({ inbox: [a, b] });
    await fileFile(1, { shelf: 'Receipts' });
    const answered = await moneySet(1, { moneyDirection: 'in' });
    expect(answered.directionSaved).toEqual({ direction: 'in', name: 'Corner Shop' });
    expect((await suggestFile(2)).money?.moneyDirection).toBe('in');
    await fileFile(2, { shelf: 'Receipts' });
    expect((await moneyGet(2)).money?.moneyDirection).toBe('in');
    await moneyUndo(1);
    const c = fake(3, 'receipt', { date: '2026-04-19', store: 'Corner Shop' });
    c.suggestion.money = { ...money };
    core.add(c);
    await vi.waitFor(async () => expect((await suggestFile(3)).money?.moneyDirection).toBe('out'));
    expect((await moneyGet(2)).money?.moneyDirection).toBe('in');

    const refund = fake(4, 'receipt', { date: '2026-04-20', store: 'Cedar Market', item: 'refund receipt' });
    refund.suggestion.money = { ...money, totalMinor: '2500' };
    core.add(refund);
    await vi.waitFor(async () => expect((await listInbox()).some((file) => file.id === 4)).toBe(true));
    await fileFile(4, { shelf: 'Receipts' });
    const refundAnswer = await moneySet(4, { moneyDirection: 'in' });
    expect(refundAnswer.directionSaved).toBeUndefined();
    const next = fake(5, 'receipt', { date: '2026-04-21', store: 'Cedar Market' });
    next.suggestion.money = { ...money };
    core.add(next);
    await vi.waitFor(async () => expect((await suggestFile(5)).money?.moneyDirection).toBe('out'));
  });

  it('remembers a direction answer beside shop terms and keeps a refund paper to itself', async () => {
    const money = {
      totalMinor: '4500', currency: 'PHP', moneyDirection: 'out' as const, amountNeedsCheck: false, currencyIsGuess: false,
    };
    const terms = fake(10, 'receipt', { date: '2026-04-22', store: 'Cedar Market', item: 'No refunds' });
    terms.suggestion.money = money;
    const next = fake(11, 'receipt', { date: '2026-04-23', store: 'Cedar Market', item: 'Groceries' });
    next.suggestion.money = { ...money, totalMinor: '6000' };
    const refund = fake(12, 'receipt', { date: '2026-04-24', store: 'Harbour Books', item: 'Return slip' });
    refund.suggestion.money = { ...money, totalMinor: '2500' };
    const core = installFakeCore({ inbox: [terms, next, refund] });
    await fileFile(10, { shelf: 'Receipts' });
    const answered = await moneySet(10, { moneyDirection: 'in' });
    expect(answered.directionSaved).toEqual({ direction: 'in', name: 'Cedar Market' });
    expect((await suggestFile(11)).money?.moneyDirection).toBe('in');
    await fileFile(12, { shelf: 'Receipts' });
    const refundAnswer = await moneySet(12, { moneyDirection: 'in' });
    expect(refundAnswer.directionSaved).toBeUndefined();
    const later = fake(13, 'receipt', { date: '2026-04-25', store: 'Harbour Books', item: 'Notebooks' });
    later.suggestion.money = { ...money };
    core.add(later);
    await vi.waitFor(async () => expect((await suggestFile(13)).money?.moneyDirection).toBe('out'));
  });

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

const refusal = async (work: Promise<unknown>) => {
  try {
    await work;
  } catch (error) {
    return error as { code: string; message: string };
  }
  throw new Error('expected the fake core to refuse');
};

const png = (id: number, date: string) => fake(id, 'receipt', { date, ext: 'png' });
const addDaysIso = (iso: string, days: number) => new Date(Date.parse(`${iso}T00:00:00Z`) + days * 86_400_000).toISOString().slice(0, 10);

const steps: { rust: string; run: () => Promise<void> }[] = [
  {
    rust: 'src-tauri/tests/filing.rs::sanitize_component_handles_windows_reserved_names',
    run: async () => {
      const expected: [string, string][] = [
        ['CON', '_CON'], ['NUL.txt', '_NUL.txt'], ['COM1', '_COM1'], ['LPT9', '_LPT9'],
        ['con', '_con'], ['prn.pdf', '_prn.pdf'], ['AUX', '_AUX'], ['com9.log', '_com9.log'],
        ['COM10.txt', 'COM10.txt'], ['LPT10.txt', 'LPT10.txt'], ['COM¹', '_COM¹'],
        ['COM².txt', '_COM².txt'], ['COM³', '_COM³'], ['LPT¹', '_LPT¹'], ['LPT².log', '_LPT².log'],
        ['lpt³', '_lpt³'], ['CONIN$', '_CONIN$'], ['CONOUT$.txt', '_CONOUT$.txt'], ['conin$', '_conin$'],
        ['CONINX', 'CONINX'],
      ];
      for (const [input, output] of expected) expect(sanitizeComponent(input), input).toBe(output);
    },
  },
  {
    rust: 'src-tauri/tests/filing.rs::sanitize_component_removes_bidi_controls_and_keeps_rtl_text_and_emoji',
    run: async () => {
      const bidi = ['\u061c', '\u200e', '\u200f', '\u202a', '\u202b', '\u202c', '\u202d', '\u202e', '\u2066', '\u2067', '\u2068', '\u2069'];
      for (const ch of bidi) expect(sanitizeComponent(`fdp${ch}exe.pdf`), `U+${ch.codePointAt(0)!.toString(16)}`).toBe('fdpexe.pdf');
      expect(sanitizeComponent('exe\u202efdp.exe')).toBe('exefdp.exe');
      expect(sanitizeComponent('فاتورة ٢٠٢٦.pdf')).toBe('فاتورة ٢٠٢٦.pdf');
      expect(sanitizeComponent('עברית.pdf')).toBe('עברית.pdf');
      expect(sanitizeComponent('😀 receipt.pdf')).toBe('😀 receipt.pdf');
    },
  },
  {
    rust: 'src-tauri/tests/filing.rs::sanitize_component_strips_forbidden_characters_and_controls',
    run: async () => {
      expect(sanitizeComponent('a<>:"/\\|?*b')).toBe('a b');
      expect(sanitizeComponent('a\u0000b\nc\td')).toBe('a b c d');
      expect(sanitizeComponent('  acme   hardware  ')).toBe('acme hardware');
      expect(sanitizeComponent('invoice: #7 / copy')).toBe('invoice #7 copy');
      expect(sanitizeComponent('report.pdf. . ')).toBe('report.pdf');
      expect(sanitizeComponent('name... ')).toBe('name');
      expect(sanitizeComponent('.hidden')).toBe('hidden');
      expect(sanitizeComponent('')).toBe('untitled');
      expect(sanitizeComponent('.')).toBe('untitled');
      expect(sanitizeComponent('..')).toBe('untitled');
      expect(sanitizeComponent(' ... ')).toBe('untitled');
      expect(sanitizeComponent('///')).toBe('untitled');
      expect(sanitizeComponent('Cafe\u0301.pdf')).toBe('Café.pdf');
      const long = sanitizeComponent(`${'a'.repeat(200)}.pdf`);
      expect([...long].length).toBeLessThanOrEqual(116);
      expect(long.endsWith('.pdf')).toBe(true);
    },
  },
  {
    rust: 'src-tauri/tests/paper_actions.rs::renaming_to_only_the_extension_keeps_the_extension',
    run: async () => {
      expect(normalizeRequestedFilename('.png', 'png')).toBe('untitled.png');
      const paper = png(1, '2026-03-14');
      installFakeCore({ inbox: [paper] });
      await fileFile(1, { shelf: 'Receipts', filename: 'receipt.png' });
      const renamed = await renameFile(1, '.png');
      expect(renamed.file.filename).toBe('untitled.png');
      expect(renamed.file.path).toBe('Receipts/2026/untitled.png');
    },
  },
  {
    rust: 'src-tauri/tests/paper_actions.rs::rename_file_handles_accents_long_names_and_case_collisions',
    run: async () => {
      const first = png(1, '2026-03-14');
      const second = png(2, '2026-01-02');
      installFakeCore({ inbox: [first, second] });
      await fileFile(1, { shelf: 'Receipts', filename: 'receipt.png' });
      await fileFile(2, { shelf: 'Receipts', filename: 'report.png' });
      const accented = await renameFile(1, 'Café facture');
      expect(accented.file.path).toBe('Receipts/2026/Café facture.png');
      expect(accented.file.filename).toBe('Café facture.png');
      expect((await getPreviewText(1)).text).toContain('Keep this for your records.');
      const longName = `${'Receipt with a very long name '.repeat(20)}.png`;
      const long = await renameFile(1, longName);
      expect([...long.file.filename].length).toBeLessThanOrEqual(120);
      expect(long.file.filename.endsWith('.png')).toBe(true);
      const collision = await renameFile(1, 'Report');
      expect(collision.file.path).toBe('Receipts/2026/Report (2).png');
      const cased = await renameFile(2, 'REPORT');
      expect(cased.file.path.toLowerCase()).toBe('receipts/2026/report.png');
      expect(cased.file.filename).toBe('REPORT.png');
    },
  },
  {
    rust: 'src-tauri/tests/paper_actions.rs::move_file_changes_year_with_date_and_rename_uses_safe_collisions',
    run: async () => {
      const first = png(1, '2026-03-14');
      const second = png(2, '2025-02-03');
      installFakeCore({ inbox: [first, second] });
      await fileFile(1, { shelf: 'Receipts', filename: 'receipt.png' });
      await fileFile(2, { shelf: 'Receipts', filename: 'receipt.png' });
      const moved = await moveFile(1, 'Receipts', '2025-02-03');
      expect(moved.file.path).toBe('Receipts/2025/receipt (2).png');
      expect(moved.file.year).toBe(2025);
      expect(moved.file.date).toBe('2025-02-03');
      expect((await listShelf('Receipts')).map((file) => file.filename).sort()).toEqual([
        'receipt (2).png', 'receipt.png',
      ]);
    },
  },
  {
    rust: 'src-tauri/tests/paper_actions.rs::move_undo_restores_the_year_and_suffixes_an_occupied_old_name',
    run: async () => {
      const core = installFakeCore({ inbox: [png(1, '2026-03-14')] });
      await fileFile(1, { shelf: 'Receipts', filename: 'receipt.png' });
      const moved = await moveFile(1, 'Bills', '2025-02-03');
      expect(moved.file.path).toBe('Bills/2025/receipt.png');
      core.externalTake('Receipts', 2026, 'receipt.png');
      const undone = await undoFiling(1);
      expect(undone.restoredName).toBe('changed');
      expect(undone.file.path).toBe('Receipts/2026/receipt (2).png');
      expect(undone.file.date).toBe('2026-03-14');
      expect(undone.file.year).toBe(2026);
      expect((await shelfSummary()).find((shelf) => shelf.shelf === 'Bills')?.count).toBe(0);
      expect((await shelfSummary()).find((shelf) => shelf.shelf === 'Receipts')?.count).toBe(1);
    },
  },
  {
    rust: 'src-tauri/tests/paper_actions.rs::undoing_a_rename_keeps_a_page_turn_made_after_it',
    run: async () => {
      installFakeCore({ inbox: [png(1, '2026-03-14')] });
      await fileFile(1, { shelf: 'Receipts', filename: 'receipt.png' });
      await renameFile(1, 'other.png');
      const turned = await rotateFile(1, true);
      expect(turned.rotatedDeg).toBe(90);
      expect(turned.ocrState).toBe('queued');
      await vi.waitFor(async () => expect((await getFile(1)).ocrState).toBe('done'));
      const undone = await undoFiling(1);
      expect(undone.file.rotatedDeg).toBe(90);
      expect((await getFile(1)).rotatedDeg).toBe(90);
    },
  },
  {
    rust: 'src-tauri/tests/paper_actions.rs::filing_an_already_filed_paper_again_keeps_the_original_undo_step',
    run: async () => {
      const paper = png(1, '2026-03-14');
      installFakeCore({ inbox: [paper] });
      const filed = await fileFile(1, { shelf: 'Receipts', filename: 'receipt.png' });
      const again = await fileFile(1, { shelf: 'Receipts', filename: 'receipt.png' });
      expect(again.file.path).toBe(filed.file.path);
      const undone = await undoFiling(1);
      expect(undone.file.path).toBe(paper.view.path);
      expect(undone.file.shelf).toBeNull();
      expect((await listInbox()).map((file) => file.id)).toEqual([1]);
      expect(await listShelf('Receipts')).toEqual([]);
    },
  },
  {
    rust: 'src-tauri/tests/paper_actions.rs::move_and_rename_refuse_inbox_papers_and_empty_names',
    run: async () => {
      const paper = png(1, '2026-03-14');
      installFakeCore({ inbox: [paper] });
      for (const work of [moveFile(1, 'Bills'), renameFile(1, 'new.png')]) {
        const error = await refusal(work);
        expect(error.code).toBe('notFiled');
        expect(error.message).toBe('File this paper first, then move or rename it.');
      }
      await fileFile(1, { shelf: 'Receipts', filename: 'receipt.png' });
      const empty = await refusal(renameFile(1, '   '));
      expect(empty).toMatchObject({ code: 'invalidName', message: 'Enter a name for this file.' });
      const invalidShelf = await refusal(moveFile(1, 'Drawer 7' as never));
      expect(invalidShelf).toMatchObject({ code: 'invalidShelf', message: 'Choose one of the six drawers.' });
    },
  },
  {
    rust: 'src-tauri/tests/paper_actions.rs::rotate_locked_pdf_keeps_needs_password_and_does_not_read_it',
    run: async () => {
      const locked = fake(1, 'receipt', { date: '2026-03-14', ext: 'pdf', ocr: 'needsPassword', name: 'locked' });
      installFakeCore({ inbox: [locked] });
      const states: string[] = [];
      const unlisten = await onOcrProgress((progress) => {
        for (const file of progress.files) states.push(file.state);
      });
      const turned = await rotateFile(1, true);
      expect(turned.rotatedDeg).toBe(90);
      expect(turned.ocrState).toBe('needsPassword');
      await new Promise((done) => setTimeout(done, 10));
      expect(states).toEqual([]);
      expect((await getFile(1)).ocrState).toBe('needsPassword');
      unlisten();
    },
  },
  {
    rust: 'src-tauri/tests/paper_actions.rs::read_again_keeps_old_text_until_new_text_is_ready_and_queues_twice_once',
    run: async () => {
      const paper = fake(1, 'receipt', { date: '2026-03-14' });
      installFakeCore({ inbox: [paper] });
      await fileFile(1, { shelf: 'Receipts' });
      const before = await getPreviewText(1);
      expect(before.state).toBe('done');
      expect(before.text).toContain('Keep this for your records.');
      expect((await search('records')).results.map((hit) => hit.id)).toEqual([1]);
      const states: string[] = [];
      const unlisten = await onOcrProgress((progress) => {
        for (const file of progress.files) states.push(file.state);
      });
      const first = await readAgain(1);
      expect(['queued', 'running']).toContain(first.ocrState);
      const second = await readAgain(1);
      expect(['queued', 'running']).toContain(second.ocrState);
      const old = await getPreviewText(1);
      expect(old.state).toBe('done');
      expect(old.text).toBe(before.text);
      expect((await search('records')).results.map((hit) => hit.id)).toEqual([1]);
      await vi.waitFor(() => expect(states).toEqual(['running', 'done']));
      await new Promise((done) => setTimeout(done, 10));
      expect(states).toEqual(['running', 'done']);
      expect((await getFile(1)).ocrState).toBe('done');
      expect((await getPreviewText(1)).state).toBe('done');
      unlisten();
    },
  },
  {
    rust: 'src-tauri/tests/paper_actions.rs::read_again_handles_failed_and_no_text_and_refuses_locked_pdf',
    run: async () => {
      const failed = fake(1, 'receipt', { date: '2026-03-14', ocr: 'failed' });
      const empty = fake(2, 'receipt', { date: '2026-03-14', ocr: 'noText' });
      const locked = fake(3, 'receipt', { date: '2026-03-14', ext: 'pdf', ocr: 'needsPassword', name: 'locked' });
      installFakeCore({ inbox: [failed, empty, locked] });
      expect((await getPreviewText(2)).state).toBe('noText');
      expect((await getPreviewText(2)).text).toBe('');
      for (const id of [1, 2]) {
        const asked = await readAgain(id);
        expect(['queued', 'running']).toContain(asked.ocrState);
        await vi.waitFor(async () => expect((await getFile(id)).ocrState).toBe('done'));
        expect((await getPreviewText(id)).text).toContain('Keep this for your records.');
      }
      const error = await refusal(readAgain(3));
      expect(error).toMatchObject({ code: 'needsPassword', message: 'This PDF needs its password.' });
      expect((await getFile(3)).ocrState).toBe('needsPassword');
    },
  },
  {
    rust: 'src-tauri/tests/paper_actions.rs::a_file_changed_during_the_move_is_not_filed_or_moved',
    run: async () => {
      const paper = png(1, '2026-03-14');
      const core = installFakeCore({ inbox: [paper] });
      core.fail('file_file', 'fileChanged');
      const filing = await refusal(fileFile(1, { shelf: 'Receipts' }));
      expect(filing).toMatchObject({ code: 'fileChanged', message: FAILURE_MESSAGES.fileChanged });
      expect((await getFile(1)).path).toBe(paper.view.path);
      expect(await listShelf('Receipts')).toEqual([]);
      core.fail('file_file', null);
      await fileFile(1, { shelf: 'Receipts', filename: 'receipt.png' });
      core.fail('move_file', 'fileChanged');
      const moving = await refusal(moveFile(1, 'Bills'));
      expect(moving).toMatchObject({ code: 'fileChanged', message: 'This file changed, so nothing was moved.' });
      expect((await getFile(1)).path).toBe('Receipts/2026/receipt.png');
      expect(await listShelf('Bills')).toEqual([]);
    },
  },
  {
    rust: 'src-tauri/tests/paper_actions.rs::a_filing_move_failure_after_saving_details_leaves_no_new_record',
    run: async () => {
      const paper = png(1, '2026-03-14');
      const core = installFakeCore({ inbox: [paper] });
      core.fail('file_file', 'moveFailed');
      const error = await refusal(fileFile(1, { shelf: 'Receipts' }));
      expect(error).toMatchObject({ code: 'moveFailed', message: FAILURE_MESSAGES.moveFailed });
      expect((await getFile(1)).path).toBe(paper.view.path);
      expect(await listShelf('Receipts')).toEqual([]);
      expect((await listInbox()).map((file) => file.id)).toEqual([1]);
    },
  },
  {
    rust: 'src-tauri/tests/paper_actions.rs::a_file_changed_during_the_move_is_not_filed_or_moved (after a move: later answers)',
    run: async () => {
      const paper = png(1, '2026-03-14');
      const core = installFakeCore({ inbox: [paper] });
      await fileFile(1, { shelf: 'Receipts', filename: 'receipt.png' });
      const movedMessage = "This file moved, but Ligpit couldn't save all its details. It will repair this when it next starts.";
      core.fail('move_file', { code: 'metadataFailed', message: movedMessage, after: true });
      const moved = await refusal(moveFile(1, 'Bills'));
      expect(moved).toMatchObject({ code: 'metadataFailed', message: movedMessage });
      expect((await getFile(1)).path).toBe('Bills/2026/receipt.png');
      const backMessage = "This file moved back, but Ligpit couldn't undo all its details. Check them.";
      core.fail('move_file', null);
      await moveFile(1, 'Receipts', '2026-03-14');
      await moveFile(1, 'Bills');
      core.fail('undo_filing', { code: 'moveFailed', message: backMessage, after: true });
      const back = await refusal(undoFiling(1));
      expect(back).toMatchObject({ code: 'moveFailed', message: backMessage });
      expect((await getFile(1)).path).toBe('Receipts/2026/receipt.png');
    },
  },
  {
    rust: 'src-tauri/tests/remove.rs::removal_check_reports_name_copies_reading_and_trash_without_changes',
    run: async () => {
      const paper = fake(1, 'receipt', { date: '2026-04-10' });
      installFakeCore({ inbox: [paper] });
      const filed = await fileFile(1, { shelf: 'Receipts', filename: 'Corner Shop.png' });
      const check = await removalCheck(1);
      expect(check.name).toBe(filed.file.filename);
      expect(check.onlyCopy).toBe(false);
      expect(check.otherCopies).toBe(0);
      expect(check.reading).toBe(false);
      expect(check.canTrash).toBe(true);
      expect((await refusal(removalCheck(999999))).code).toBe('notFound');
      const reading = fake(2, 'receipt', { date: '2026-04-10', ocr: 'running' });
      installFakeCore({ inbox: [reading] });
      expect((await removalCheck(2)).reading).toBe(true);
      installFakeCore({ inbox: [fake(1, 'receipt')], noTrash: true });
      expect((await removalCheck(1)).canTrash).toBe(false);
      const e = await refusal(removeFile(1));
      expect(e).toMatchObject({ code: 'noTrash', message: FAILURE_MESSAGES.noTrash });
      expect((await listInbox()).map((file) => file.id)).toEqual([1]);
    },
  },
  {
    rust: 'src-tauri/tests/remove.rs::remove_file_moves_only_the_vault_copy_to_trash_and_returns_the_file',
    run: async () => {
      const paper = fake(1, 'receipt', { date: '2026-04-11' });
      installFakeCore({ inbox: [paper] });
      const filed = await fileFile(1, { shelf: 'Receipts', filename: 'receipt.png' });
      const removed = await removeFile(1);
      expect(removed.file.id).toBe(1);
      expect(removed.file.path).toBe(filed.file.path);
      expect(removed.file.sha256).toBe(paper.view.sha256);
      expect((await refusal(getFile(1))).code).toBe('notFound');
      expect((await refusal(removalCheck(1))).code).toBe('notFound');
      expect(await listShelf('Receipts')).toEqual([]);
      expect((await shelfSummary()).find((shelf) => shelf.shelf === 'Receipts')?.count).toBe(0);
      expect(await recentFilings(10)).toEqual([]);
      expect((await search('records')).results).toEqual([]);
    },
  },
  {
    rust: 'src-tauri/tests/remove.rs::remove_file_moves_a_waiting_paper_and_restore_brings_it_back_to_inbox',
    run: async () => {
      const paper = fake(1, 'receipt', { date: '2026-04-10' });
      installFakeCore({ inbox: [paper] });
      const check = await removalCheck(1);
      expect(check.onlyCopy).toBe(false);
      expect(check.name).toBe(paper.view.filename);
      expect(check.otherCopies).toBe(0);
      const removed = await removeFile(1);
      expect(removed.file.id).toBe(1);
      expect(removed.file.path).toBe(paper.view.path);
      expect(await listInbox()).toEqual([]);
      expect((await search('records')).results).toEqual([]);
      const restored = await restoreRemoved(1);
      expect(restored.restoredName).toBe('original');
      expect(restored.file.id).toBe(1);
      expect(restored.file.path).toBe(paper.view.path);
      expect((await listInbox()).map((file) => file.id)).toEqual([1]);
      expect((await getFile(1)).ocrState).toBe('done');
      expect((await search('records')).results.map((hit) => hit.id)).toEqual([1]);
    },
  },
  {
    rust: 'src-tauri/tests/remove.rs::restore_removed_puts_back_bytes_name_details_text_and_counts',
    run: async () => {
      const paper = fake(1, 'receipt', { date: '2026-04-15' });
      installFakeCore({ inbox: [paper] });
      const filed = await fileFile(1, {
        shelf: 'Receipts', date: '2026-04-15', store: 'Corner Shop', item: 'Table Lamp', dueDate: '2027-04-05',
      });
      const before = await getFile(1);
      expect(before.store).toBe('Corner Shop');
      expect(before.item).toBe('Table Lamp');
      expect(before.dueDate).toBe('2027-04-05');
      await removeFile(1);
      expect((await refusal(getFile(1))).code).toBe('notFound');
      const restored = await restoreRemoved(1);
      expect(restored.restoredName).toBe('original');
      expect(restored.file.path).toBe(filed.file.path);
      expect(restored.file.filename).toBe(before.filename);
      expect(restored.file.store).toBe('Corner Shop');
      expect(restored.file.item).toBe('Table Lamp');
      expect(restored.file.date).toBe('2026-04-15');
      expect(restored.file.dueDate).toBe('2027-04-05');
      expect((await getFile(1)).store).toBe('Corner Shop');
      expect((await listShelf('Receipts')).map((file) => file.id)).toEqual([1]);
      expect((await shelfSummary()).find((shelf) => shelf.shelf === 'Receipts')?.count).toBe(1);
      expect((await recentFilings(10)).map((file) => file.id)).toEqual([1]);
      expect((await search('records')).results.map((hit) => hit.id)).toEqual([1]);
    },
  },
  {
    rust: 'src-tauri/tests/remove.rs::restore_removed_gives_a_taken_name_a_number_and_says_changed',
    run: async () => {
      const core = installFakeCore({ inbox: [fake(1, 'receipt', { date: '2026-04-16' })] });
      const filed = await fileFile(1, { shelf: 'Receipts', date: '2026-04-16', filename: 'Desk.png' });
      await removeFile(1);
      core.externalTake('Receipts', 2026, filed.file.filename);
      const restored = await restoreRemoved(1);
      expect(restored.restoredName).toBe('changed');
      expect(restored.file.path).not.toBe(filed.file.path);
      expect(restored.file.filename).not.toBe(filed.file.filename);
      expect(restored.file.filename).toContain(' (2)');
      expect((await getFile(1)).path).toBe(restored.file.path);
      expect((await shelfSummary()).find((shelf) => shelf.shelf === 'Receipts')?.count).toBe(1);
      expect((await search('records')).results.map((hit) => hit.id)).toEqual([1]);
    },
  },
  {
    rust: 'src-tauri/tests/remove.rs::two_removals_and_one_undo_bring_back_only_the_second_paper',
    run: async () => {
      const first = fake(1, 'receipt', { date: '2026-04-17', item: 'First Item', store: 'Corner Shop' });
      const second = fake(2, 'receipt', { date: '2026-04-18', item: 'Second Item', store: 'Corner Shop' });
      installFakeCore({ inbox: [first, second] });
      await fileFile(1, { shelf: 'Receipts', date: '2026-04-17', item: 'First Item' });
      await fileFile(2, { shelf: 'Receipts', date: '2026-04-18', item: 'Second Item' });
      await removeFile(1);
      await removeFile(2);
      expect(await listShelf('Receipts')).toEqual([]);
      const restored = await restoreRemoved(2);
      expect(restored.restoredName).toBe('original');
      expect((await refusal(getFile(1))).code).toBe('notFound');
      expect((await listShelf('Receipts')).map((file) => file.id)).toEqual([2]);
      expect((await shelfSummary()).find((shelf) => shelf.shelf === 'Receipts')?.count).toBe(1);
      expect((await recentFilings(10)).map((file) => file.id)).toEqual([2]);
      const hits = (await search('Second')).results.map((hit) => hit.id);
      expect(hits).toContain(2);
      expect(hits).not.toContain(1);
      expect((await refusal(restoreRemoved(2))).code).toBe('undoUnavailable');
      expect((await refusal(restoreRemoved(999999))).code).toBe('undoUnavailable');
    },
  },
  {
    rust: 'src-tauri/tests/remove.rs::remove_file_refuses_a_changed_or_missing_paper_and_unknown_ids',
    run: async () => {
      const gone = fake(1, 'receipt', { date: '2026-04-22' });
      gone.gone = true;
      installFakeCore({ inbox: [gone] });
      expect((await refusal(removeFile(1))).code).toBe('fileMissing');
      expect((await refusal(removalCheck(1))).code).toBe('fileMissing');
      expect((await refusal(removeFile(999999))).code).toBe('notFound');
      expect((await refusal(removalCheck(999999))).code).toBe('notFound');
      expect((await refusal(restoreRemoved(999999))).code).toBe('undoUnavailable');
    },
  },
  {
    rust: 'src-tauri/tests/remove.rs::restoring_a_paper_that_was_being_read_queues_it_for_reading_again',
    run: async () => {
      const reading = fake(1, 'receipt', { date: '2026-04-23', ocr: 'running' });
      installFakeCore({ inbox: [reading] });
      expect((await removalCheck(1)).reading).toBe(true);
      await removeFile(1);
      const restored = await restoreRemoved(1);
      expect(['queued', 'running']).toContain(restored.file.ocrState);
      await vi.waitFor(async () => expect((await getFile(1)).ocrState).toBe('done'));
      expect((await getPreviewText(1)).text).toContain('Keep this for your records.');
    },
  },
  {
    rust: 'src-tauri/tests/money_filing.rs::suggest_money_uses_saved_record_first_and_shows_a_guess_without_saving_it',
    run: async () => {
      const paper = fake(1, 'receipt');
      paper.suggestion.money = { totalMinor: '125000', currency: 'PHP', moneyDirection: 'out', amountNeedsCheck: false, currencyIsGuess: false };
      const core = installFakeCore({ inbox: [paper] });
      const before = await suggestFile(1);
      expect(before.money).toEqual({ totalMinor: '125000', currency: 'PHP', moneyDirection: 'out', amountNeedsCheck: false, currencyIsGuess: false });
      expect(core.called('money_set')).toHaveLength(0);
      await fileFile(1, { shelf: 'Receipts' });
      expect((await suggestFile(1)).money?.currency).toBe('PHP');
      await fileFile(1, { shelf: 'Receipts' });
      expect((await suggestFile(1)).money?.totalMinor).toBe('125000');
    },
  },
  {
    rust: 'src-tauri/tests/money_filing.rs::file_file_saves_typed_money_with_the_paper_and_undo_removes_it',
    run: async () => {
      const paper = fake(1, 'receipt', { date: '2026-04-17', store: 'Corner Shop' });
      installFakeCore({ inbox: [paper] });
      await fileFile(1, { shelf: 'Receipts', totalMinor: '12345', currency: 'php', moneyDirection: 'in' });
      const saved = (await suggestFile(1)).money!;
      expect(saved).toMatchObject({ totalMinor: '12345', currency: 'PHP', moneyDirection: 'in', amountNeedsCheck: false, currencyIsGuess: false });
      await undoFiling(1);
      expect((await suggestFile(1)).money).toBeNull();
    },
  },
  {
    rust: 'src-tauri/tests/money_filing.rs::invalid_money_fields_fail_before_anything_changes',
    run: async () => {
      const paper = fake(1, 'receipt', { date: '2026-04-18' });
      installFakeCore({ inbox: [paper] });
      const before = await suggestFile(1);
      const cases: [Record<string, unknown>, string][] = [
        [{ totalMinor: '12.50' }, "That amount isn't valid."],
        [{ totalMinor: '01' }, "That amount isn't valid."],
        [{ totalMinor: '+1' }, "That amount isn't valid."],
        [{ totalMinor: '-0' }, "That amount isn't valid."],
        [{ totalMinor: '999999999999999999999999' }, "That amount isn't valid."],
        [{ totalMinor: '1', currency: 'ZZZ' }, "That currency isn't valid."],
        [{ totalMinor: '1', currency: '' }, "That currency isn't valid."],
        [{ totalMinor: '1', currency: 'PHP ' }, "That currency isn't valid."],
        [{ totalMinor: '1', moneyDirection: 'sideways' }, "That money direction isn't valid."],
      ];
      for (const [bad, message] of cases) {
        const error = await refusal(fileFile(1, { shelf: 'Receipts', ...bad } as never));
        expect(error).toEqual({ code: 'invalidAmount', message });
        expect(await listInbox()).toHaveLength(1);
        expect(await suggestFile(1)).toEqual(before);
      }
    },
  },
  {
    rust: 'src-tauri/tests/money_filing.rs::undo_restores_previous_money_but_keeps_a_later_change',
    run: async () => {
      const first = fake(1, 'receipt', { date: '2026-04-19' });
      const second = fake(2, 'receipt', { date: '2026-04-20' });
      installFakeCore({ inbox: [first, second] });
      await fileFile(1, { shelf: 'Receipts', totalMinor: '700', currency: 'PHP', moneyDirection: 'out' });
      await undoFiling(1);
      expect((await suggestFile(1)).money).toBeNull();
      await fileFile(2, { shelf: 'Receipts', totalMinor: '800', currency: 'PHP', moneyDirection: 'out' });
      await moneySet(2, { currency: 'JPY' });
      const changed = (await suggestFile(2)).money!;
      await undoFiling(2);
      expect((await suggestFile(2)).money).toEqual(changed);
    },
  },
  {
    rust: 'src-tauri/tests/money_filing.rs::money_set_currency_changes_and_rescales_and_refuses_bad_codes',
    run: async () => {
      const paper = fake(1, 'receipt', { date: '2026-04-21' });
      const inbox = fake(2, 'receipt', { date: '2026-04-21' });
      installFakeCore({ inbox: [paper, inbox] });
      expect((await refusal(moneySet(2, { totalMinor: '100' }))).code).toBe('notFiled');
      await fileFile(1, { shelf: 'Receipts', totalMinor: '198000', currency: 'PHP', moneyDirection: 'out' });
      await moneySet(1, { currency: 'JPY' });
      expect((await suggestFile(1)).money).toMatchObject({ totalMinor: '1980', currency: 'JPY' });
      for (const bad of ['ZZZ', '', 'ph', 'PHP ']) {
        expect(await refusal(moneySet(1, { currency: bad }))).toMatchObject({ code: 'invalidAmount', message: "That currency isn't valid." });
      }
      expect((await suggestFile(1)).money).toMatchObject({ totalMinor: '1980', currency: 'JPY' });
      await moneySet(1, { currency: 'PHP' });
      await fileFile(1, { shelf: 'Receipts' });
      await moneySet(1, { currency: 'KWD' });
      expect((await suggestFile(1)).money).toMatchObject({ totalMinor: '1980000', currency: 'KWD' });
    },
  },
  {
    rust: 'src-tauri/tests/money_filing.rs::backfill_uses_each_shops_remembered_answer_never_the_usual_currency',
    run: async () => {
      const first = fake(1, 'receipt', { date: '2026-04-22', store: 'Pine Mart' });
      const second = fake(2, 'receipt', { date: '2026-04-22', store: 'pine mart', item: 'Soap' });
      second.suggestion.money = { totalMinor: '1500', currency: null, moneyDirection: 'out', amountNeedsCheck: false, currencyIsGuess: false };
      const guessed = fake(3, 'receipt', { date: '2026-04-22', store: 'Pine Mart', item: 'Tea' });
      guessed.suggestion.money = { totalMinor: '4500', currency: 'USD', moneyDirection: 'out', amountNeedsCheck: false, currencyIsGuess: true };
      installFakeCore({ inbox: [first, second, guessed] });
      expect((await suggestFile(2)).money?.currency).toBeNull();
      await fileFile(1, { shelf: 'Receipts', totalMinor: '1000', currency: 'PHP', moneyDirection: 'out' });
      expect((await suggestFile(2)).money).toMatchObject({ currency: 'PHP', currencyIsGuess: false });
      expect((await suggestFile(3)).money).toMatchObject({ totalMinor: '4500', currency: 'PHP', currencyIsGuess: false });
      // Typing only the amount never remembers a shop currency.
      const third = fake(4, 'receipt', { date: '2026-04-22', store: 'Cedar Cafe', item: 'Coffee' });
      third.suggestion.money = { totalMinor: '800', currency: null, moneyDirection: 'out', amountNeedsCheck: false, currencyIsGuess: false };
      const fourth = fake(5, 'receipt', { date: '2026-04-22', store: 'Cedar Cafe', item: 'Cake' });
      fourth.suggestion.money = { totalMinor: '900', currency: null, moneyDirection: 'out', amountNeedsCheck: false, currencyIsGuess: false };
      installFakeCore({ inbox: [third, fourth] });
      await fileFile(4, { shelf: 'Receipts', totalMinor: '1200', moneyDirection: 'out' });
      expect((await suggestFile(5)).money?.currency).toBeNull();
    },
  },
  {
    rust: 'src-tauri/tests/money_filing.rs::shared_sign_asks_once_then_remembers_the_shops_currency_for_dollars_and_yen',
    run: async () => {
      const yen = fake(1, 'receipt', { date: '2026-03-14', store: 'Sushi House' });
      yen.suggestion.money = { totalMinor: '98000', currency: null, moneyDirection: 'out', amountNeedsCheck: false, currencyIsGuess: false };
      const yenSame = fake(2, 'receipt', { date: '2026-03-14', store: 'Sushi House', item: 'Tea' });
      yenSame.suggestion.money = { totalMinor: '120000', currency: null, moneyDirection: 'out', amountNeedsCheck: false, currencyIsGuess: false };
      const yenOther = fake(3, 'receipt', { date: '2026-03-14', store: 'Other Shop', item: 'Rice' });
      yenOther.suggestion.money = { totalMinor: '50000', currency: null, moneyDirection: 'out', amountNeedsCheck: false, currencyIsGuess: false };
      installFakeCore({ inbox: [yen, yenSame, yenOther] });
      expect((await suggestFile(1)).money).toMatchObject({ totalMinor: '98000', currency: null, currencyIsGuess: false });
      await fileFile(1, { shelf: 'Receipts', date: '2026-03-14', store: 'Sushi House', totalMinor: '980', currency: 'JPY', moneyDirection: 'out' });
      expect((await suggestFile(2)).money).toMatchObject({ totalMinor: '1200', currency: 'JPY', currencyIsGuess: false });
      expect((await suggestFile(3)).money).toMatchObject({ totalMinor: '50000', currency: 'JPY', currencyIsGuess: true });

      const dollar = fake(1, 'receipt', { date: '2026-03-14', store: 'Pine Mart' });
      dollar.suggestion.money = { totalMinor: '1250', currency: null, moneyDirection: 'out', amountNeedsCheck: false, currencyIsGuess: false };
      const dollarSame = fake(2, 'receipt', { date: '2026-03-14', store: 'Pine Mart', item: 'Soap' });
      dollarSame.suggestion.money = { totalMinor: '700', currency: null, moneyDirection: 'out', amountNeedsCheck: false, currencyIsGuess: false };
      const dollarOther = fake(3, 'receipt', { date: '2026-03-14', store: 'Cedar Cafe', item: 'Coffee' });
      dollarOther.suggestion.money = { totalMinor: '900', currency: null, moneyDirection: 'out', amountNeedsCheck: false, currencyIsGuess: false };
      installFakeCore({ inbox: [dollar, dollarSame, dollarOther] });
      expect((await suggestFile(1)).money).toMatchObject({ totalMinor: '1250', currency: null, currencyIsGuess: false });
      await fileFile(1, { shelf: 'Receipts', date: '2026-03-14', store: 'Pine Mart', totalMinor: '1250', currency: 'USD', moneyDirection: 'out' });
      expect((await suggestFile(2)).money).toMatchObject({ totalMinor: '700', currency: 'USD', currencyIsGuess: false });
      expect((await suggestFile(3)).money).toMatchObject({ totalMinor: '900', currency: 'USD', currencyIsGuess: true });
    },
  },
  {
    rust: 'src-tauri/tests/money.rs::unknown_currency_records_are_hundredths_with_checked_conversion_and_exact_yen',
    run: async () => {
      const paper = fake(1, 'receipt', { date: '2026-03-14', store: 'Sakura Mart' });
      paper.suggestion.money = { totalMinor: '98000', currency: null, moneyDirection: 'out', amountNeedsCheck: false, currencyIsGuess: false };
      const guessed = fake(2, 'receipt', { date: '2026-03-14', store: 'Gulf Shop', item: 'Stamps' });
      guessed.suggestion.money = { totalMinor: '12345', currency: 'KWD', moneyDirection: 'out', amountNeedsCheck: false, currencyIsGuess: true };
      installFakeCore({ inbox: [paper, guessed] });
      expect((await suggestFile(1)).money).toMatchObject({ totalMinor: '98000', currency: null, amountNeedsCheck: false });
      await fileFile(1, { shelf: 'Receipts' });
      expect((await suggestFile(1)).money).toMatchObject({ totalMinor: '98000', currency: null, amountNeedsCheck: false });
      await moneySet(1, { currency: 'JPY' });
      expect((await suggestFile(1)).money).toMatchObject({ totalMinor: '980', currency: 'JPY', amountNeedsCheck: false });
      await fileFile(2, { shelf: 'Receipts' });
      expect((await suggestFile(2)).money).toMatchObject({ totalMinor: '1234', currency: 'KWD', currencyIsGuess: true, amountNeedsCheck: true });
    },
  },
  {
    rust: 'src-tauri/tests/money_filing.rs::money_set_changes_amount_currency_and_direction_with_typed_marks_and_get_is_read_only',
    run: async () => {
      const paper = fake(1, 'receipt', { date: '2026-04-17', store: 'Corner Shop' });
      paper.suggestion.money = { totalMinor: '125000', currency: 'PHP', moneyDirection: 'out', amountNeedsCheck: false, currencyIsGuess: false };
      const core = installFakeCore({ inbox: [paper] });
      await fileFile(1, { shelf: 'Receipts' });
      const read = await moneyGet(1);
      expect(read).toEqual({
        docKind: 'receipt',
        money: { totalMinor: '125000', currency: 'PHP', moneyDirection: 'out', amountNeedsCheck: false, currencyIsGuess: false },
      });
      expect(core.called('money_set')).toHaveLength(0);
      expect(await moneySet(1, { totalMinor: '99900' })).toEqual({
        docKind: 'receipt',
        money: { totalMinor: '99900', currency: 'PHP', moneyDirection: 'out', amountNeedsCheck: false, currencyIsGuess: false },
      });
      expect(await moneySet(1, { currency: 'JPY' })).toEqual({
        docKind: 'receipt',
        money: { totalMinor: '999', currency: 'JPY', moneyDirection: 'out', amountNeedsCheck: false, currencyIsGuess: false },
      });
      expect((await moneySet(1, { moneyDirection: 'notPayment' })).money?.moneyDirection).toBe('notPayment');
      expect(await moneySet(1, { totalMinor: '' })).toEqual({
        docKind: 'receipt',
        money: { totalMinor: null, currency: 'JPY', moneyDirection: 'notPayment', amountNeedsCheck: false, currencyIsGuess: false },
      });
      expect(await refusal(moneySet(1, { totalMinor: '12.5' }))).toMatchObject({ code: 'invalidAmount', message: "That amount isn't valid." });
      expect(await refusal(moneySet(1, { currency: 'ZZZ' }))).toMatchObject({ code: 'invalidAmount', message: "That currency isn't valid." });
      expect(await refusal(moneySet(1, { moneyDirection: 'sideways' as never }))).toMatchObject({ code: 'invalidAmount', message: "That money direction isn't valid." });
      expect((await moneyGet(1)).money?.totalMinor).toBeNull();
    },
  },
  {
    rust: 'src-tauri/tests/money_filing.rs::money_set_remembers_a_shop_only_when_currency_chosen_and_undo_restores_exact_records',
    run: async () => {
      const papers = [1, 2, 3, 4].map((id) => {
        const paper = fake(id, 'receipt', { date: '2026-04-18', store: 'Corner Shop' });
        paper.suggestion.money = { totalMinor: '4500', currency: null, moneyDirection: 'out', amountNeedsCheck: false, currencyIsGuess: false };
        return paper;
      });
      installFakeCore({ inbox: papers });
      await fileFile(1, { shelf: 'Receipts' });
      await fileFile(2, { shelf: 'Receipts' });
      expect((await moneySet(1, { totalMinor: '5500' })).money?.totalMinor).toBe('5500');
      await fileFile(3, { shelf: 'Receipts' });
      expect((await suggestFile(3)).money?.currency).toBeNull();
      expect((await moneyUndo(1)).money).toMatchObject({ totalMinor: '4500', currency: null });
      expect(await refusal(moneyUndo(1))).toMatchObject({ code: 'nothingToUndo', message: "There's nothing to undo." });
      expect((await moneySet(1, { currency: 'JPY' })).money).toMatchObject({ totalMinor: '45', currency: 'JPY' });
      await fileFile(4, { shelf: 'Receipts' });
      expect((await suggestFile(4)).money?.currency).toBe('JPY');
      expect((await moneyUndo(1)).money).toMatchObject({ totalMinor: '4500', currency: null });
      const afterUndo = fake(5, 'receipt', { date: '2026-04-18', store: 'Corner Shop' });
      afterUndo.suggestion.money = { totalMinor: '4500', currency: null, moneyDirection: 'out', amountNeedsCheck: false, currencyIsGuess: false };
      const core = installFakeCore({ inbox: [...papers, afterUndo] });
      await fileFile(1, { shelf: 'Receipts' });
      await moneySet(1, { currency: 'JPY' });
      await moneyUndo(1);
      await fileFile(5, { shelf: 'Receipts' });
      expect((await suggestFile(5)).money?.currency).toBeNull();
      expect(core.called('money_undo')).toHaveLength(1);
      const empty = fake(6, 'letter', { date: '2026-04-18' });
      installFakeCore({ inbox: [empty] });
      await fileFile(6, { shelf: 'Important' });
      expect((await moneySet(6, { totalMinor: '100', currency: 'USD' })).money?.currency).toBe('USD');
      expect((await moneyUndo(6)).money).toBeNull();
    },
  },
  {
    rust: 'src-tauri/tests/money_filing.rs::money_set_refuses_unfiled_and_damaged_or_newer_records_and_no_answer_writes_nothing',
    run: async () => {
      const paper = fake(1, 'receipt', { date: '2026-04-19' });
      paper.suggestion.money = { totalMinor: '125000', currency: 'PHP', moneyDirection: 'out', amountNeedsCheck: false, currencyIsGuess: false };
      const core = installFakeCore({ inbox: [paper] });
      expect(await refusal(moneySet(1, { totalMinor: '100' }))).toMatchObject({ code: 'notFiled', message: 'File this paper first, then change its amount.' });
      expect(await refusal(moneySet(1, {}))).toMatchObject({ code: 'notFiled' });
      await fileFile(1, { shelf: 'Receipts' });
      expect((await moneySet(1, {})).docKind).toBe('receipt');
      expect(core.called('money_set')).toHaveLength(3);
      expect((await moneyGet(1)).money).toMatchObject({ totalMinor: '125000', currency: 'PHP' });
      core.fail('money_get', 'moneyFailed', 'This paper’s saved amount is damaged.');
      expect(await refusal(moneyGet(1))).toMatchObject({ code: 'moneyFailed' });
      core.fail('money_get', 'newerLigpit', 'A newer Ligpit saved this paper. Update Ligpit to change it.');
      expect(await refusal(moneyGet(1))).toMatchObject({ code: 'newerLigpit' });
      core.fail('money_get', '');
      expect((await moneyGet(1)).money?.totalMinor).toBe('125000');
    },
  },
  {
    rust: 'src-tauri/tests/reminder_commands.rs::coming_up_and_list_reminders_return_rows_and_refuse_bad_dates',
    run: async () => {
      const items = [
        { title: 'Overdue item, Acme', shelf: 'Bills' as const, in: -4, note: 'Overdue note' },
        { title: 'Soon item, Acme', shelf: 'Bills' as const, in: 5, note: 'Soon note' },
        { title: 'Far item, Acme', shelf: 'Bills' as const, in: 100 },
      ];
      installFakeCore({ reminders: { items } });
      const today = new Date().toLocaleDateString('sv');
      const soon = await comingUp(today);
      expect(soon.map((r) => r.title)).toEqual(['Overdue item, Acme', 'Soon item, Acme']);
      expect(soon[0]).toMatchObject({ state: 'pending', note: 'Overdue note', shelf: 'Bills' });
      expect(Object.keys(soon[0]!).sort()).toEqual(['dueDate', 'note', 'path', 'sha256', 'shelf', 'state', 'title']);
      expect((await listReminders(today)).map((r) => r.title)).toEqual(['Overdue item, Acme', 'Soon item, Acme', 'Far item, Acme']);
      for (const bad of ['not-a-date', '2026-02-30']) {
        expect(await refusal(comingUp(bad))).toMatchObject({ code: 'invalidDate' });
        expect(await refusal(listReminders(bad))).toMatchObject({ code: 'invalidDate' });
      }
      // A snoozed paper waits for its day, and a done one stays out.
      const core = installFakeCore({ reminders: { items: items.slice(0, 2) } });
      const rows = await listReminders(today);
      await snoozeReminder(rows[1]!.sha256, addDaysIso(today, 3));
      expect((await listReminders(today)).map((r) => r.title)).toEqual(['Overdue item, Acme']);
      await doneReminder(rows[0]!.sha256);
      expect(await listReminders(today)).toEqual([]);
      await undoDone(rows[0]!.sha256);
      expect((await listReminders(today)).map((r) => r.title)).toEqual(['Overdue item, Acme']);
      expect(core.called('undo_done')).toHaveLength(1);
    },
  },
  {
    rust: 'src-tauri/tests/reminder_commands.rs::reminder_commands_refuse_no_reminder_nothing_to_undo_bad_snooze_and_no_vault',
    run: async () => {
      const paper = fake(1, 'bill', { date: '2026-04-22' });
      installFakeCore({ inbox: [paper] });
      await fileFile(1, { shelf: 'Bills' });
      const sha = paper.view.sha256;
      expect(sha).toMatch(/^[0-9a-f]{64}$/);
      const today = new Date().toLocaleDateString('sv');
      expect(await refusal(snoozeReminder(sha, today))).toMatchObject({ code: 'invalidDate', message: 'Choose a date after today.' });
      expect(await refusal(snoozeReminder(sha, addDaysIso(today, 2)))).toMatchObject({ code: 'noReminder', message: 'This paper has no reminder.' });
      expect(await refusal(doneReminder(sha))).toMatchObject({ code: 'noReminder' });
      expect(await refusal(removeReminder(sha))).toMatchObject({ code: 'noReminder' });
      expect(await refusal(undoDone(sha))).toMatchObject({ code: 'nothingToUndo' });
      expect(await refusal(undoSnooze(sha))).toMatchObject({ code: 'nothingToUndo' });
      for (const bad of ['abc', 'A'.repeat(64)]) {
        expect(await refusal(setReminder(bad, addDaysIso(today, 2), null))).toMatchObject({ code: 'invalidSha' });
      }
      expect(await refusal(setReminder(sha, '2026-02-30', null))).toMatchObject({ code: 'invalidDate' });
      expect(await refusal(setReminder(sha, addDaysIso(today, 2), 'x'.repeat(8 * 1024 + 1)))).toMatchObject({ code: 'invalidNote' });
      expect(await refusal(setReminder(sha, addDaysIso(today, 2), 'a b'))).toMatchObject({ code: 'invalidNote' });
      expect(await refusal(setReminder('a'.repeat(64), addDaysIso(today, 2), null))).toMatchObject({ code: 'notFound' });
      await setReminder(sha, addDaysIso(today, 2), '  Pay at counter  ');
      expect((await listReminders(today))[0]).toMatchObject({ dueDate: addDaysIso(today, 2), note: 'Pay at counter', state: 'pending' });
      expect(await refusal(setReminder(sha, 'not-a-date', null))).toMatchObject({ code: 'invalidDate' });
    },
  },
  {
    rust: 'src-tauri/tests/reminder_notices.rs::settings_commands_save_notices_and_one_kind_and_ask_permission_only_on_request',
    run: async () => {
      const core = installFakeCore({ reminders: {} });
      const initial = await getReminderSettings();
      expect(initial.notices).toBe(false);
      expect(initial.permission).toBe('prompt');
      expect(initial.times.bills).toEqual([{ days: 3 }, { days: 0 }]);
      expect(core.called('request_notification_permission')).toHaveLength(0);
      const times = await setReminderTimes('warranties', [{ days: 7 }]);
      expect(times.times.warranties).toEqual([{ days: 7 }]);
      expect(times.notices).toBe(false);
      expect(await refusal(setReminderTimes('unknown' as never, [{ days: 1 }]))).toMatchObject({ code: 'invalidTimes' });
      expect(await refusal(setReminderTimes('bills', [{ days: 1 }, { days: 1 }]))).toMatchObject({ code: 'invalidTimes' });
      expect(await refusal(setReminderTimes('ids', [{ days: 3651 }]))).toMatchObject({ code: 'invalidTimes' });
      expect(await refusal(setReminderTimes('passports', [{ months: 0 }]))).toMatchObject({ code: 'invalidTimes' });
      expect((await setReminderNotices(true)).notices).toBe(true);
      expect(core.called('request_notification_permission')).toHaveLength(0);
      expect(await requestNotificationPermission()).toBe('granted');
      expect(core.called('request_notification_permission')).toHaveLength(1);
    },
  },
  {
    rust: 'src-tauri/tests/login_start.rs::login_start_reads_live_state_from_the_system_each_time',
    run: async () => {
      const seed = { loginStart: false };
      installFakeCore({ reminders: seed });
      expect(await getLoginStart()).toEqual({ enabled: false });
      seed.loginStart = true;
      expect(await getLoginStart()).toEqual({ enabled: true });
      expect(await setLoginStart(false)).toEqual({ enabled: false });
      expect(await getLoginStart()).toEqual({ enabled: false });
      expect(await setLoginStart(true)).toEqual({ enabled: true });
      seed.loginStart = false;
      expect(await getLoginStart()).toEqual({ enabled: false });
    },
  },
  {
    rust: 'src-tauri/tests/login_start.rs::login_start_refuses_and_keeps_the_real_state_when_the_system_says_no',
    run: async () => {
      const seed = { loginStart: false };
      const core = installFakeCore({ reminders: seed });
      core.fail('login_start_set', 'loginStartRefused');
      expect(await refusal(setLoginStart(true))).toEqual({
        code: 'loginStartRefused',
        message: "Your computer didn't allow that change.",
      });
      expect(await getLoginStart()).toEqual({ enabled: false });
      core.fail('login_start_set', 'notInApplications');
      expect(await refusal(setLoginStart(true))).toEqual({
        code: 'notInApplications',
        message: 'Ligpit must be in Applications first.',
      });
      core.fail('login_start_set', 'loginStartNeedsApproval');
      expect(await refusal(setLoginStart(true))).toEqual({
        code: 'loginStartNeedsApproval',
        message: 'Ligpit is turned off in System Settings. Turn it on under General → Login Items.',
      });
      seed.loginStart = true;
      core.fail('login_start_set', null);
      expect(await setLoginStart(false)).toEqual({ enabled: false });
    },
  },
  {
    rust: 'src-tauri/tests/qr_commands.rs::qr_open_reads_picture_codes_boxes_links_and_keeps_secrets_out_of_debug_and_disk',
    run: async () => {
      installFakeCore({ qr: [SAMPLE_QR.store, SAMPLE_QR.wifi, SAMPLE_QR.link] });
      const list = await qrList();
      expect(list.map((record) => record.sha256)).toEqual(['corner-store', 'home-wifi', 'school']);
      const opened = await qrOpen('corner-store');
      expect(opened.id).toBeGreaterThan(0);
      expect(opened.codes).toHaveLength(1);
      expect(opened.codes[0]).toMatchObject({ kind: 'payment', person_label: 'Corner Store Sample', app_label: 'Sample Pay' });
      expect(opened.codes[0]!.masked_details).toEqual(['city: Port Ellery', 'account ending 3105']);
      expect(opened.codes[0]!.marks.fixed_amount).toEqual({ amount: '150.00', currency: 'PHP' });
      expect(await refusal(qrImage('not-a-picture', 120))).toMatchObject({ code: 'notFound' });
      expect(await qrOpenLink('school', 0)).toBeNull();
      expect(await refusal(qrOpenLink('home-wifi', 0))).toMatchObject({ code: 'invalidLink', message: 'That link isn’t available.' });
      const saved = await qrSetLabels('home-wifi', 'other', '  Lobby  ', 'Sample App');
      expect(saved).toMatchObject({ kind: 'other', person_label: 'Lobby', app_label: 'Sample App' });
      expect(saved.last_known_rel_path).toBe('QR Codes/Unknown/Lobby_Sample-App_QR.png');
      expect(await refusal(qrSetLabels('home-wifi', 'payment', 'x'.repeat(81), null))).toMatchObject({ code: 'invalidLabel' });
      const restored = await undoFiling((await qrOpen('home-wifi')).id);
      expect(restored.file).toMatchObject({ path: 'QR Codes/Wi-Fi/home-wifi.png', id: expect.any(Number) });
      expect((await qrList()).find((record) => record.sha256 === 'home-wifi')).toMatchObject({ kind: 'wifi', person_label: 'Home Sample', app_label: null });
    },
  },
  {
    rust: 'src-tauri/tests/qr_commands.rs::qr_keep_and_not_code_move_with_undo_rebuild_and_refuse_filed_papers',
    run: async () => {
      const code = fake(1, 'receipt', { ext: 'png' });
      const paper = fake(2, 'receipt', { date: '2026-04-20' });
      const core = installFakeCore({ inbox: [code, paper], qr: [] });
      const kept = await qrKeep(1);
      expect(kept.path).toMatch(/^QR Codes\/Unknown\//);
      expect(kept.sha256).toBe(code.view.sha256);
      expect(await qrList()).toHaveLength(1);
      expect((await listInbox()).map((file) => file.id)).toEqual([2]);
      expect(core.called('qr_keep')).toEqual([{ id: 1 }]);
      const undoKeep = await undoFiling(1);
      expect(undoKeep.file.id).toBe(1);
      expect(await qrList()).toEqual([]);
      expect((await listInbox()).map((file) => file.id)).toEqual([1, 2]);
      await qrKeep(1);
      const notCode = await qrNotCode(1);
      expect(notCode.path).toMatch(/^Inbox\//);
      expect(await qrList()).toEqual([]);
      expect((await listInbox()).map((file) => file.id)).toEqual([1, 2]);
      const undoNot = await undoFiling(1);
      expect(undoNot.file.path).toMatch(/^QR Codes\/Unknown\//);
      expect(await qrList()).toHaveLength(1);
      await fileFile(2, { shelf: 'Receipts' });
      expect(await refusal(qrKeep(2))).toMatchObject({ code: 'notInInbox', message: 'Only a picture waiting on your desk can go to QR codes. A filed paper stays filed.' });
      expect(core.called('qr_not_code')).toEqual([{ id: 1 }]);
    },
  },
  {
    rust: 'src-tauri/src/commands/mod.rs::session (missing folder refuses filing and choosing it again)',
    run: async () => {
      const core = installFakeCore({ inbox: [fake(1, 'receipt')], status: { state: 'missing' } });
      const paper = fake(1, 'receipt');
      const blocked = await refusal(fileFile(1, { shelf: 'Receipts' }));
      expect(blocked).toMatchObject({ code: 'vaultMissing', message: FAILURE_MESSAGES.vaultMissing });
      const again = await refusal(vaultUseExisting('/made-up/Documents/Ligpit Vault'));
      expect(again.code).toBe('vaultMissing');
      core.setStatus({ state: 'ready' });
      expect((await fileFile(1, { shelf: 'Receipts' })).file.id).toBe(paper.view.id);
    },
  },
];

describe('the pretend core follows the Rust core', () => {
  it.each(steps)('$rust', async ({ run }) => {
    await run();
  });
});
