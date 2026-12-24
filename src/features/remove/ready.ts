import { isMac } from '../shell/platform';

/** The core can only use the Mac's Trash so far. Where it can't remove, nothing offers to. */
export const canRemove = () => isMac();
