// Plain words for every refusal the QR commands can answer with. A path,
// payload or secret never appears here.
import { errorCode } from '../../lib/ipc';

const QR_ERRORS: Record<string, string> = {
  noVault: 'Choose a folder for your Vault first.',
  vaultMissing: 'This Vault folder isn’t available. Reconnect the drive or choose another folder.',
  vaultUnavailable: 'This Vault couldn’t be opened. Choose another folder.',
  vaultChanged: 'The Vault changed. Try again.',
  outsideVault: 'That picture is outside the Vault.',
  notFound: 'This picture isn’t in your Vault any more.',
  fileMissing: 'This picture isn’t in your Vault any more.',
  fileChanged: 'This picture changed outside Ligpit. Try again.',
  notDownloaded: 'This picture isn’t downloaded yet. Download it and try again.',
  unreadable: 'Ligpit couldn’t open this picture.',
  heicUnavailable:
    'Install HEIF Image Extensions and HEVC Video Extensions from the Microsoft Store to open this HEIC photo.',
  tooLarge: 'This file is too large to show.',
  invalidSize: 'Choose a size between 1 and 3500 pixels.',
  indexFailed: 'Ligpit couldn’t update its list of your papers. Your files are safe in your folder.',
  moveFailed: 'This picture couldn’t be moved. Nothing was changed.',
  fileInUse: 'This picture is open in another app. Close it and try again.',
  invalidLabel: 'That name can’t be used. Check what you typed; a name can’t hold something secret from this code.',
  recordUnreadable: 'These saved code details couldn’t be read, so nothing was changed.',
  recordFailed: 'These saved code details couldn’t be saved. Nothing was changed.',
  notInInbox: 'Only a picture waiting on your desk can go to QR codes. A filed paper stays filed.',
  notPicture: 'Only pictures can go to QR codes.',
  alreadyKept: 'This picture is already in QR codes.',
  notInQrCodes: 'This picture isn’t filed under QR codes.',
  invalidLink: 'That link isn’t available.',
  openFailed: 'Couldn’t open your browser. You can copy the address.',
  undoUnavailable: 'Couldn’t undo. The file has since moved or changed, so it stays where it is.',
  internal: 'Ligpit couldn’t finish that. Try again.',
};

export function qrErrorMessage(error: unknown, fallback = 'Ligpit couldn’t finish that. Try again.'): string {
  const code = errorCode(error);
  // The core's own invalid-label sentence is more specific (secret vs length).
  if (code === 'invalidLabel' && error && typeof error === 'object' && 'message' in error) {
    const message = (error as { message?: unknown }).message;
    if (typeof message === 'string' && message.trim() && message !== 'Fake failure.') return message;
  }
  if (QR_ERRORS[code]) return QR_ERRORS[code];
  if (error && typeof error === 'object' && 'message' in error) {
    const message = (error as { message?: unknown }).message;
    if (typeof message === 'string' && message.trim() && message !== 'Fake failure.') return message;
  }
  return fallback;
}
