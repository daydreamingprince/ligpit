// One plain sentence for each way a command on a paper can be refused.
import { NOTES } from '../desk/messages';

/** What was asked, as in "couldn't be moved". */
export type Deed = 'moved' | 'renamed' | 'turned' | 'read again' | 'shown';

export function refusal(code: string, deed: Deed): string {
  switch (code) {
    case 'fileMissing':
    case 'notFound':
      return NOTES.fileGone;
    case 'fileChanged':
      return `This file changed outside Ligpit, so it wasn’t ${deed}.`;
    case 'notDownloaded':
      return 'This file isn’t downloaded yet, so it’s unchanged. Download it and try again.';
    case 'fileInUse':
      return 'This file is open in another app, so it’s unchanged. Close it there and try again.';
    case 'outsideVault':
      return `This file is outside your Ligpit folder now, so it wasn’t ${deed}.`;
    case 'invalidName':
      return 'Enter a name for this file. It’s unchanged.';
    case 'needsPassword':
      return 'This PDF needs its password, so it wasn’t read. The file is unchanged.';
    case 'unsupported':
      return 'Ligpit can’t read this type of file. It’s unchanged.';
    case 'showFailed':
      return 'Couldn’t show this file in its folder. It’s unchanged.';
    case 'metadataFailed':
      return deed === 'turned'
        ? 'This turn couldn’t be saved. Your file is unchanged.'
        : `The file was ${deed}, but Ligpit couldn’t save its details. It will repair this when it next starts.`;
    case 'indexFailed':
      return NOTES.indexError;
    case 'moveFailed':
      return `This file couldn’t be ${deed}, so it’s unchanged. Check that its folder can be written to.`;
    default:
      return `This file couldn’t be ${deed}. Your file is unchanged.`;
  }
}
