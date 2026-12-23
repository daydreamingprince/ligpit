import { cleanup, fireEvent, render, screen } from '@testing-library/react';
import { afterEach, describe, expect, it, vi } from 'vitest';
import { many } from '../../dev/papers';
import { buildPaper } from './paperModel';
import { WaitingGrid } from './WaitingGrid';

afterEach(cleanup);

const papers = many(12).map((p) => buildPaper(p.view, p.suggestion, {}, false));

describe('WaitingGrid', () => {
  it('shows all, or those that need a look, and opens with Enter', () => {
    const onOpen = vi.fn();
    const onFilter = vi.fn();
    render(<WaitingGrid papers={papers} currentId={1} filter="all" reading={null} onFilter={onFilter} onBack={() => {}} onOpen={onOpen} />);
    expect(screen.getAllByRole('option')).toHaveLength(12);
    expect(screen.getAllByRole('option')[0]).toHaveFocus();
    fireEvent.keyDown(screen.getAllByRole('option')[0]!, { key: 'ArrowRight' });
    fireEvent.keyDown(screen.getAllByRole('option')[1]!, { key: 'Enter' });
    expect(onOpen).toHaveBeenCalledWith(2);
    fireEvent.click(screen.getByRole('button', { name: /Need a look/ }));
    expect(onFilter).toHaveBeenCalledWith('look');
  });

  it('jumps to the last and first paper with End and Home, and tabs those that need a look', () => {
    render(<WaitingGrid papers={papers} currentId={1} filter="all" reading={null} onFilter={() => {}} onBack={() => {}} onOpen={() => {}} />);
    const options = screen.getAllByRole('option');
    fireEvent.keyDown(options[0]!, { key: 'End' });
    expect(options.at(-1)).toHaveFocus();
    fireEvent.keyDown(options.at(-1)!, { key: 'Home' });
    expect(options[0]).toHaveFocus();
    expect(options.map((option) => option.classList.contains('look-at'))).toEqual(papers.map((paper) => paper.needsLook));
  });
});

it('says when nothing needs a look', () => {
  render(<WaitingGrid papers={[]} currentId={null} filter="look" reading={null} onFilter={() => {}} onBack={() => {}} onOpen={() => {}} />);
  expect(screen.getByRole('status')).toHaveTextContent('Nothing needs a look.');
});
