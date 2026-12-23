import { act, cleanup, fireEvent, render, screen } from '@testing-library/react';
import { afterEach, describe, expect, it, vi } from 'vitest';
import { clearMocks, mockIPC } from '@tauri-apps/api/mocks';
import { resetTextSizeForTests } from './textSize';
import { TopBar } from './TopBar';

afterEach(() => {
  cleanup();
  resetTextSizeForTests();
  clearMocks();
});

const props = { mute: false, onMute: vi.fn(), onSearch: vi.fn(), onAddFiles: vi.fn() };

describe('TopBar', () => {
  it('always shows Mute, search and only controls that work', () => {
    render(<TopBar {...props} mac />);
    fireEvent.click(screen.getByRole('button', { name: 'Sound on' }));
    expect(props.onMute).toHaveBeenCalled();
    expect(screen.getByRole('button', { name: /Search/ })).toHaveTextContent('⌘K');
    expect(screen.getAllByRole('button')).toHaveLength(6);
  });

  it('writes the Windows keys on Windows', () => {
    render(<TopBar {...props} mac={false} />);
    expect(screen.getByRole('button', { name: /Search/ })).toHaveTextContent('Ctrl K');
  });

  it('is only the wordmark and the text size before there is a folder', () => {
    render(<TopBar {...props} bare />);
    expect(screen.getAllByRole('button').map((button) => button.getAttribute('aria-label'))).toEqual(['Text size, 100%']);
  });
});

describe('the text size control', () => {
  const open = () => fireEvent.click(screen.getByRole('button', { name: /Text size/ }));
  const press = (name: string) => act(async () => void fireEvent.click(screen.getByRole('button', { name })));

  it('shows the size and changes it, a step at a time', async () => {
    mockIPC(() => ({ textSize: 100 }));
    render(<TopBar {...props} mac />);
    open();
    const card = screen.getByRole('group', { name: 'Text size' });
    expect(card).toHaveTextContent('100%');
    expect(card).toHaveTextContent('⌘ +');
    await press('Bigger text');
    expect(card).toHaveTextContent('115%');
    expect(screen.getByRole('button', { name: 'Text size, 115%' })).toHaveAttribute('aria-expanded', 'true');
    await press('Smaller text');
    expect(screen.getByRole('button', { name: 'Smaller text' })).toHaveAttribute('aria-disabled', 'true');
    await press('Bigger text');
    await press('Back to 100%');
    expect(card).toHaveTextContent('100%');
  });

  it('closes with Esc, keeps desk keys to itself and gives focus back', async () => {
    const desk = vi.fn();
    window.addEventListener('keydown', desk);
    render(<TopBar {...props} mac={false} />);
    screen.getByRole('button', { name: /Search/ }).focus();
    open();
    expect(screen.getByRole('group', { name: 'Text size' })).toHaveTextContent('Ctrl +');
    fireEvent.keyDown(document.activeElement!, { key: 'm' });
    fireEvent.keyDown(document.activeElement!, { key: 'Escape' });
    window.removeEventListener('keydown', desk);
    expect(desk).not.toHaveBeenCalled();
    expect(screen.queryByRole('group', { name: 'Text size' })).toBeNull();
    expect(screen.getByRole('button', { name: /Search/ })).toHaveFocus();
  });

  it('shows when the size could not be saved', async () => {
    mockIPC(() => {
      throw { code: 'settingsWriteFailed' };
    });
    render(<TopBar {...props} mac />);
    open();
    await press('Bigger text');
    await vi.waitFor(() => expect(screen.getByRole('group', { name: 'Text size' })).toHaveTextContent('couldn’t be saved'));
  });

  it('closes on a press anywhere else', () => {
    render(<TopBar {...props} mac />);
    open();
    fireEvent.pointerDown(document.body);
    expect(screen.queryByRole('group', { name: 'Text size' })).toBeNull();
  });
});
