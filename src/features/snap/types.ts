// What the window needs from the Phone Snap server. Nothing here talks to it yet.

export type SnapStep =
  | 'starting'
  | 'waiting'
  | 'connected'
  | 'receiving'
  | 'gone'
  | 'expired'
  | 'noNetwork'
  | 'blocked';

export interface Arrived {
  id: number;
  name: string;
}

export interface SnapView {
  step: SnapStep;
  /** The dark squares of the QR code, row by row, without the white edge. */
  qr: boolean[][] | null;
  /** Oldest first. */
  arrived: Arrived[];
  /** 0 to 1 while a photo is coming in, if the server knows it. */
  progress?: number;
  /** The last thing the phone sent that was not added. */
  refused?: 'tooLarge' | 'notPicture';
}
