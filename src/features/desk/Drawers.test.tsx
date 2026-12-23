import { cleanup, fireEvent, render, screen } from '@testing-library/react';
import { afterEach, describe, expect, it, vi } from 'vitest';
import { SHELVES } from '../../lib/ipc';
import { Drawers } from './Drawers';

afterEach(cleanup);

const drawers = SHELVES.map((shelf, i) => ({ shelf, count: i, last: null }));

describe('Drawers', () => {
  it('names six drawers with counts and the chosen one, with nothing to click yet', () => {
    render(<Drawers drawers={drawers} chosen="Bills" />);
    expect(screen.getByText('Bills, 2 papers. This paper goes here').parentElement).toHaveClass('goes');
    expect(screen.getByText('Warranties, 1 paper')).toBeInTheDocument();
    expect(screen.queryByRole('button')).toBeNull();
  });

  it('opens on click once the view exists, and never chooses', () => {
    const onOpen = vi.fn();
    render(<Drawers drawers={drawers} chosen={null} onOpen={onOpen} />);
    fireEvent.click(screen.getByRole('button', { name: 'Open IDs, 3 papers' }));
    expect(onOpen).toHaveBeenCalledWith('IDs');
    expect(document.querySelector('.goes')).toBeNull();
  });

  it('marks only the drawer named by the filing mark', () => {
    render(<Drawers drawers={drawers} chosen={null} got="Bills" />);
    expect(document.querySelector('[data-shelf="Bills"]')).toHaveClass('got');
    expect(document.querySelectorAll('.drawer.got')).toHaveLength(1);
  });
});

it('names the last filed title with its drawer', () => {
  render(<Drawers drawers={[{ shelf: 'Bills', count: 1, last: 'Water bill' }]} chosen={null} onOpen={() => {}} />);
  expect(screen.getByRole('button')).toHaveAccessibleName('Open Bills, 1 paper. Last filed: Water bill');
});
