import { cleanup, render } from '@testing-library/react';
import { afterEach, describe, expect, it } from 'vitest';
import { SyncNote } from './SyncNote';

afterEach(cleanup);

describe('SyncNote', () => {
  it.each([
    ['iCloudDrive', 'iCloud Drive'],
    ['GoogleDrive', 'Google Drive'],
    ['OneDrive', 'OneDrive'],
    ['Syncthing', 'Syncthing'],
    ['Dropbox', 'Dropbox'],
  ] as const)('names %s and what syncs, without a warning style', (kind, name) => {
    const { container } = render(<SyncNote kind={kind} />);
    expect(container).toHaveTextContent(`This folder syncs with ${name}. That works well.`);
    expect(container).toHaveTextContent('Ligpit keeps the words it reads from your files, your notes and dates, amounts, reminders and safe QR code details in a hidden .ligpit folder here as readable text, so those sync too.');
    expect(container.querySelector('p')!.className).toBe('boxed');
  });
});
