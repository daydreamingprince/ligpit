import { cleanup, fireEvent, render, screen } from '@testing-library/react';
import { afterEach, describe, expect, it, vi } from 'vitest';
import { fake, many, type FakePaper } from '../../dev/papers';
import { buildPaper } from './paperModel';
import { Pile } from './Pile';

afterEach(cleanup);

const models = (papers: FakePaper[]) => papers.map((p) => buildPaper(p.view, p.view.ocrState === 'running' || p.view.ocrState === 'queued' ? null : p.suggestion, {}, false));
const show = (papers: FakePaper[], reading: { done: number; total: number } | null = null) => {
  const onSelect = vi.fn();
  const onSeeAll = vi.fn();
  const view = render(<Pile papers={models(papers)} currentId={1} reading={reading} height={520} onSelect={onSelect} onSeeAll={onSeeAll} />);
  return { ...view, onSelect, onSeeAll };
};

describe('Pile', () => {
  it('hides for a single paper', () => {
    expect(show(many(1)).container).toBeEmptyDOMElement();
  });

  it('uses large entries for 4 and rows for 12', () => {
    show(many(4));
    expect(screen.getByRole('listbox')).toHaveClass('big');
    cleanup();
    const { onSeeAll } = show(many(12));
    expect(screen.getByRole('listbox')).toHaveClass('rows');
    fireEvent.click(screen.getByRole('button', { name: /need a look/ }));
    fireEvent.click(screen.getByRole('button', { name: 'See all 12' }));
    expect(onSeeAll.mock.calls).toEqual([['look'], ['all']]);
  });

  it('shows 50 files as one progress line, one list and no dialogs', () => {
    show(many(50), { done: 14, total: 50 });
    expect(screen.getAllByRole('option')).toHaveLength(50);
    expect(screen.getByRole('progressbar', { name: 'Reading your files' })).toHaveAttribute('aria-valuenow', '14');
    expect(screen.getAllByRole('progressbar')).toHaveLength(1);
    expect(screen.queryByRole('dialog')).toBeNull();
  });

  it('gives each paper one plain state line', () => {
    show([fake(1, 'warranty'), fake(2, 'reading'), fake(3, 'locked'), fake(4, 'unreadable'), fake(5, 'unknown'), fake(6, 'doubtful'), fake(7, 'unsupported')]);
    for (const line of ['Reading…', 'Needs its password', 'Couldn’t read this page', 'Needs a drawer', 'Check the date', 'Can’t read this type']) {
      expect(screen.getByText(line)).toBeInTheDocument();
    }
  });

  it('says a PDF could not be read as a PDF in the pile', () => {
    show([fake(1, 'warranty'), fake(2, 'unreadable', { ext: 'pdf' })]);
    expect(screen.getByText('Couldn’t read this PDF')).toBeInTheDocument();
  });

  it('selects on click', () => {
    const { onSelect } = show(many(4));
    fireEvent.click(screen.getAllByRole('option')[2]!);
    expect(onSelect).toHaveBeenCalledWith(3);
  });
});
