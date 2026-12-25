// The places that take the desk's place, with the one key each has.
export type Place = 'coming' | 'money' | 'codes';

/**
 * The only switch for a place that is shown in the app. Money belongs to 0.4 and QR codes wait
 * for their real commands; turn one on here when its commands are ready.
 */
export const ENABLED_PLACES: readonly Place[] = ['coming'];

export const ALL_PLACES = [
  { id: 'coming', label: 'Coming Up', key: 'U', icon: 'calendar' },
  { id: 'money', label: 'Money', key: 'R', icon: 'receipt' },
  { id: 'codes', label: 'QR codes', key: 'Q', icon: 'qr' },
] as const;

export const PLACES = ALL_PLACES.filter((place) => ENABLED_PLACES.includes(place.id));

export const PLACE_KEYS: Partial<Record<string, Place>> = Object.fromEntries(PLACES.map((p) => [p.key.toLowerCase(), p.id]));

export const isPlaceEnabled = (place: Place, dev = false) => dev || ENABLED_PLACES.includes(place);
export const placesFor = (dev = false) => (dev ? ALL_PLACES : PLACES);
