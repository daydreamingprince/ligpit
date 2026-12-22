import { act, render, screen } from '@testing-library/react';
import { afterEach, describe, expect, it, vi } from 'vitest';
import { fake } from '../../dev/papers';
import { Paper } from './Paper';
import { buildPaper } from './paperModel';

vi.mock('./pageImages', async (original) => ({
  ...(await original<typeof import('./pageImages')>()),
  loadPage: () => new Promise(() => {}),
}));

const model = (kind: string) => {
  const p = fake(1, kind);
  return buildPaper(p.view, p.suggestion, {}, false);
};

afterEach(() => vi.useRealTimers());

describe('a paper still being read', () => {
  it('says so, and counts the seconds so a long first reading does not look stuck', () => {
    vi.useFakeTimers();
    render(<Paper paper={model('reading')} next={null} pageCount={undefined} />);
    expect(screen.getByText(/Reading this page|Waiting for its turn/)).toBeInTheDocument();
    act(() => void vi.advanceTimersByTime(75_000));
    expect(screen.getByText('1 min 15 s')).toBeInTheDocument();
  });

  it('shows nothing of the kind once it is read', () => {
    render(<Paper paper={model('warranty')} next={null} pageCount={undefined} />);
    expect(screen.queryByText(/Reading this page|Waiting for its turn/)).not.toBeInTheDocument();
  });
});
