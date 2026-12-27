// The places that take the desk's place, with the one key each has.
import { MONEY_PAGE } from '../moneypage/on';

export type Place = 'coming' | 'money' | 'codes';

/** The places shown in the app. Money is switched by `moneypage/on.ts`. */
export const ENABLED_PLACES: readonly Place[] = MONEY_PAGE ? ['coming', 'money', 'codes'] : ['coming', 'codes'];

export const ALL_PLACES = [
  { id: 'coming', label: 'Coming Up', key: 'U', icon: 'calendar' },
  { id: 'money', label: 'Money', key: 'R', icon: 'receipt' },
  { id: 'codes', label: 'QR codes', key: 'Q', icon: 'qr' },
] as const;

export const PLACES = ALL_PLACES.filter((place) => ENABLED_PLACES.includes(place.id));

export const PLACE_KEYS: Partial<Record<string, Place>> = Object.fromEntries(PLACES.map((p) => [p.key.toLowerCase(), p.id]));

export const isPlaceEnabled = (place: Place, dev = false) => dev || ENABLED_PLACES.includes(place);
export const placesFor = (dev = false) => (dev ? ALL_PLACES : PLACES);
