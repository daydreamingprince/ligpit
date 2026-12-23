// Every sentence about removing a paper. `bin` is what this computer calls it.
import { isMac } from '../shell/platform';

export const binName = () => (isMac() ? 'Trash' : 'Recycle Bin');

export const words = {
  button: 'Remove…',
  buttonName: (title: string) => `Remove ${title}`,
  title: 'Remove this paper?',
  copied: () => `Ligpit’s copy goes to the ${binName()}. The file you added it from is not touched.`,
  onlyCopy: () => `Ligpit did not copy this file in, so it may be the only one. The file itself goes to the ${binName()}.`,
  twin: 'Another copy of this paper stays in Ligpit, with the same details.',
  reading: 'Ligpit is still reading this one. Removing it stops the reading.',
  confirm: () => `Move to ${binName()}`,
  keep: 'Keep it',
  close: 'Close',
  noBinTitle: 'Ligpit can’t remove this',
  noBin: () => `There’s no ${binName()} on this drive, so nothing was removed. The file is where it was.`,
  doneCopy: () => `Copy moved to the ${binName()}.`,
  doneOnly: () => `File moved to the ${binName()}.`,
  putBack: 'Put back.',
  putBackRenamed: (name: string) => `Put back as ${name}, because the old name was taken.`,
  gone: 'This file isn’t there any more, so there was nothing to remove.',
  failed: 'Ligpit couldn’t remove this. Your file is unchanged.',
  notPutBack: () => `Ligpit couldn’t put it back. Look for it in the ${binName()}.`,
};
