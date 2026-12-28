import type { SnapView } from './types';

export const TITLE = 'Snap with phone';
export const STEPS = [
  'Put your phone on the same home Wi-Fi as this computer.',
  'Point its camera at the code and open the link.',
  'Take a photo. It lands on your desk.',
];
export const FIREWALL_LINE = 'If your computer asks about incoming connections, allow Ligpit.';
export const WIFI_LINE = 'Only use this on a Wi-Fi you trust. Someone who controls it could take the photo.';

const otherWay = (mac: boolean) => (mac ? 'AirDrop or a USB cable' : 'Nearby Share or a USB cable');
export const count = (n: number) => (n === 1 ? '1 photo' : `${n} photos`);

/** The one line under the code: what is happening, and what to do about it. */
export function status(view: SnapView, mac: boolean): string {
  if (view.refused === 'tooLarge') return 'That photo was over 20 MB, so it was not added. Take it again at a smaller size.';
  if (view.refused === 'notPicture') return 'That file was not a picture, so it was not added. Send a photo.';
  const here = view.arrived.length;
  switch (view.step) {
    case 'starting':
      return 'Making your code…';
    case 'waiting':
      return 'Waiting for your phone…';
    case 'connected':
      return here ? `${count(here)} arrived. ${here === 1 ? 'It is' : 'They are'} waiting on your desk.` : 'Your phone is connected. Take a photo.';
    case 'receiving':
      return 'A photo is coming in…';
    case 'gone':
      return 'Your phone stopped answering. Scan the code again when you are ready.';
    case 'expired':
      return 'This code has expired.';
    case 'noNetwork':
      return `Ligpit can’t find a home network. Connect to Wi-Fi and try again, or send the photo with ${otherWay(mac)}.`;
    case 'blocked':
      return `Your phone can’t reach this computer. Allow Ligpit in the firewall, check that both are on the same Wi-Fi, and try again. Or send the photo with ${otherWay(mac)}.`;
    case 'failed':
      return `Phone Snap couldn’t start. Try again, or send the photo with ${otherWay(mac)}.`;
  }
}
