import { act, cleanup, fireEvent, render, screen } from '@testing-library/react';
import { clearMocks } from '@tauri-apps/api/mocks';
import { afterEach, describe, expect, it, vi } from 'vitest';
import { installFakeCore } from '../../dev/fakeCore';
import { fake } from '../../dev/papers';
import { noticeFor } from '../desk/deskStore';
import { TroubleStep } from './Condition';
import { papersNow, placeOf } from './KnownPapers';

afterEach(() => {
  cleanup();
  clearMocks();
});

const click = (name: string) => act(async () => fireEvent.click(screen.getByRole('button', { name })));

describe('the next step for a paper with trouble', () => {
  it('shows a locked PDF in its folder, and promises nothing more', async () => {
    const core = installFakeCore({ inbox: [fake(1, 'locked')] });
    render(<TroubleStep trouble="locked" id={1} />);
    await click('Show in folder');
    expect(core.called('show_in_folder')).toEqual([{ id: 1 }]);
  });

  it('reads a damaged page again, and hands the file back', async () => {
    const core = installFakeCore({ inbox: [fake(1, 'unreadable')] });
    const changed = vi.fn();
    render(<TroubleStep trouble="unreadable" id={1} onChanged={changed} />);
    await click('Read this page again');
    expect(core.called('read_again')).toEqual([{ id: 1 }]);
    expect(changed).toHaveBeenCalledOnce();
  });

  it('offers to read a damaged PDF again as a PDF', async () => {
    installFakeCore({ inbox: [fake(1, 'unreadable', { ext: 'pdf' })] });
    render(<TroubleStep trouble="unreadable" id={1} ext="pdf" onChanged={() => {}} />);
    await click('Read this PDF again');
  });

  it('says so when that does not work', async () => {
    installFakeCore({ inbox: [fake(1, 'unsupported')], failures: { show_in_folder: 'notFound' } });
    render(<TroubleStep trouble="unsupported" id={1} />);
    await click('Show in folder');
    expect(screen.getByRole('alert')).toHaveTextContent('Couldn’t show this file.');
  });
});

describe('a file that is already there', () => {
  it('is described by where the core says it is', () => {
    expect(placeOf('Bills/2026/power.pdf')).toMatchObject({ file: 'power.pdf', where: 'in Bills, 2026', waiting: false });
    expect(placeOf('Inbox/IMG_1.jpg')).toMatchObject({ where: 'waiting on your desk', waiting: true });
    expect(placeOf('old scans/a.pdf')).toMatchObject({ where: 'in your folder' });
  });

  it('says where a waiting copy is now after the original was filed, or drops it when it is gone', () => {
    const paper = { name: 'a.pdf', id: 4, at: 'Inbox/a.pdf' };
    expect(papersNow([paper], [{ id: 4, path: 'Inbox/a.pdf' }], [])).toEqual([paper]);
    expect(papersNow([paper], [], [{ file: { id: 4 }, shelf: 'Bills', at: 'Bills/2026/renamed.pdf' }]))
      .toEqual([{ ...paper, at: 'Bills/2026/renamed.pdf' }]);
    expect(papersNow([paper], [], [{ file: { id: 4 }, shelf: 'Bills' }]))
      .toEqual([{ ...paper, at: 'Bills/a.pdf' }]);
    expect(papersNow([paper], [], [])).toEqual([]);
  });

  it('keeps the place in the notice, and names none when the core gives none', () => {
    const base = { sourceName: 'a.pdf', code: null, message: null };
    expect(noticeFor([{ ...base, status: 'duplicate', path: 'Inbox/b.pdf', duplicateOf: 'Inbox/b.pdf', id: 4 }])?.known)
      .toEqual([{ name: 'a.pdf', id: 4, at: 'Inbox/b.pdf' }]);
    expect(noticeFor([{ ...base, status: 'duplicate', path: null, duplicateOf: null, id: null }])?.known).toBeUndefined();
  });
});
