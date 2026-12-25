// The places that take the desk's place, with the one key each has.
export type Place = 'coming' | 'money' | 'codes';

export const PLACES = [
  { id: 'coming', label: 'Coming Up', key: 'U', icon: 'calendar' },
  { id: 'money', label: 'Money', key: 'R', icon: 'receipt' },
  { id: 'codes', label: 'QR codes', key: 'Q', icon: 'qr' },
] as const;

export const PLACE_KEYS: Partial<Record<string, Place>> = Object.fromEntries(PLACES.map((p) => [p.key.toLowerCase(), p.id]));
