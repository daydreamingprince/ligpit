// The places that take the desk's place, with the one key each has.

export type Place = 'coming' | 'money' | 'codes';

export const ALL_PLACES = [
  { id: 'coming', label: 'Coming Up', key: 'U', icon: 'calendar' },
  { id: 'money', label: 'Money', key: 'T', icon: 'receipt' },
  { id: 'codes', label: 'QR codes', key: 'Q', icon: 'qr' },
] as const;

export const PLACES = ALL_PLACES;

export const PLACE_KEYS: Partial<Record<string, Place>> = Object.fromEntries(PLACES.map((p) => [p.key.toLowerCase(), p.id]));
