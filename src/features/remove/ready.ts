import { isMac } from '../shell/platform';

/** Removing is offered on macOS and Windows, where the system Trash or Recycle Bin keeps the paper. */
export const canRemove = () =>
  isMac() || /^Win/.test(navigator.platform) || /Windows/.test(navigator.userAgent);
