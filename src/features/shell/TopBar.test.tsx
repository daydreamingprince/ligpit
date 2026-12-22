import { cleanup, fireEvent, render, screen } from '@testing-library/react';
import { afterEach, describe, expect, it, vi } from 'vitest';
import { TopBar } from './TopBar';

afterEach(cleanup);

const props = { mute: false, onMute: vi.fn(), onSearch: vi.fn(), onAddFiles: vi.fn() };

describe('TopBar', () => {
  it('always shows Mute, search and only controls that work', () => {
    render(<TopBar {...props} mac />);
    fireEvent.click(screen.getByRole('button', { name: 'Sound on' }));
    expect(props.onMute).toHaveBeenCalled();
    expect(screen.getByRole('button', { name: /Search/ })).toHaveTextContent('⌘K');
    expect(screen.getAllByRole('button')).toHaveLength(3);
  });

  it('writes the Windows keys on Windows', () => {
    render(<TopBar {...props} mac={false} />);
    expect(screen.getByRole('button', { name: /Search/ })).toHaveTextContent('Ctrl K');
  });

  it('is only the wordmark before there is a folder', () => {
    render(<TopBar {...props} bare />);
    expect(screen.queryByRole('button')).toBeNull();
  });
});
