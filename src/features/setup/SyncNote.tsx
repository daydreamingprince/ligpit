import type { SyncKind } from '../../lib/ipc';

const SERVICE: Record<SyncKind, string> = {
  iCloudDrive: 'iCloud Drive',
  GoogleDrive: 'Google Drive',
  OneDrive: 'OneDrive',
  Syncthing: 'Syncthing',
  Dropbox: 'Dropbox',
};

/** A synced folder is supported. Say what travels with it, in ordinary ink. */
export function SyncNote({ kind }: { kind: SyncKind }) {
  return (
    <p className="boxed">
      This folder syncs with {SERVICE[kind]}. That works well. Ligpit keeps the words it reads from your files, your
      notes and dates, amounts, reminders and safe QR code details in a hidden .ligpit folder here as readable text, so
      those sync too.
    </p>
  );
}
