// Money as whole smallest units. Text and BigInt only: no floating point anywhere.
import { safeName } from '../desk/format';

/** The line shown after a direction change that is remembered for the name. */
export function directionSavedMessage(saved: { direction: 'in' | 'out'; name: string }): string {
  return `Money ${saved.direction} saved. New papers from ${safeName(saved.name)} will start this way.`;
}

/** ISO 4217 minor units that are not 2. Matches the table in src-tauri/src/amounts.rs. */
const PLACES: Record<string, number> = {
  BHD: 3, BIF: 0, CLF: 4, CLP: 0, DJF: 0, GNF: 0, IQD: 3, ISK: 0, JOD: 3, JPY: 0, KMF: 0, KRW: 0,
  KWD: 3, LYD: 3, OMR: 3, PYG: 0, RWF: 0, TND: 3, UGX: 0, UYI: 0, UYW: 4, VND: 0, VUV: 0, XAF: 0, XOF: 0, XPF: 0,
};
const TWO = ('AED AFN ALL AMD ANG AOA ARS AUD AWG AZN BAM BBD BDT BGN BMD BND BOB BOV BRL BSD BTN BWP BYN BZD CAD CDF CHE CHF CHW CNY COP COU CRC CUP CVE CZK DKK DOP DZD EGP ERN ETB EUR FJD FKP GBP GEL GHS GIP GMD GTQ GYD HKD HNL HTG HUF IDR ILS INR IRR JMD KES KGS KHR KPW KYD KZT LAK LBP LKR LRD LSL MAD MDL MGA MKD MMK MNT MOP MRU MUR MVR MWK MXN MXV MYR MZN NAD NGN NIO NOK NPR NZD PAB PEN PGK PHP PKR PLN QAR RON RSD RUB SAR SBD SCR SDG SEK SGD SHP SLE SOS SRD SSP STN SVC SYP SZL THB TJS TMT TOP TRY TTD TWD TZS UAH USD USN UYU UZS VES WST XCD XCG YER ZAR ZMW ZWG').split(' ');

export const isCurrency = (code: string) => code in PLACES || TWO.includes(code);
/** An unknown currency is read in hundredths until the person says which it is. */
export const placesOf = (currency: string | null) => (currency ? PLACES[currency] ?? 2 : 2);

const SIGNS: Record<string, string> = {
  PHP: '₱', USD: '$', EUR: '€', GBP: '£', JPY: '¥', CNY: 'CN¥', KRW: '₩', INR: '₹', VND: '₫', THB: '฿',
  SGD: 'S$', HKD: 'HK$', AUD: 'A$', CAD: 'C$', NZD: 'NZ$', TWD: 'NT$',
};

/** The largest amount the core can hold: a signed 64-bit whole number. */
const MAX = 2n ** 63n - 1n;

/** Smallest units as plain decimal text: 124000 with two places is "1240.00". */
export function toDecimal(minor: bigint, places: number): string {
  const digits = (minor < 0n ? -minor : minor).toString().padStart(places + 1, '0');
  const whole = digits.slice(0, digits.length - places);
  return `${minor < 0n ? '-' : ''}${whole}${places ? `.${digits.slice(-places)}` : ''}`;
}

/** Plain decimal text back to smallest units. `exact` is false if digits had to be dropped. */
export function toMinor(decimal: string, places: number): { minor: bigint; exact: boolean } {
  const negative = decimal.startsWith('-');
  const [whole = '0', part = ''] = decimal.replace('-', '').split('.');
  const value = BigInt(whole + part.slice(0, places).padEnd(places, '0'));
  return { minor: negative ? -value : value, exact: !/[1-9]/.test(part.slice(places)) };
}

/** "1240.00" with commas between thousands, and a true minus sign. */
function grouped(decimal: string): string {
  const [whole = '', part] = decimal.replace('-', '').split('.');
  const spaced = whole.replace(/\B(?=(\d{3})+$)/g, ',');
  return `${decimal.startsWith('-') ? '−' : ''}${spaced}${part === undefined ? '' : `.${part}`}`;
}

/** The number without its currency, for the lines under a heading that names it. */
export const formatNumber = (minor: bigint, currency: string | null) => grouped(toDecimal(minor, placesOf(currency)));

export function formatMoney(minor: bigint, currency: string): string {
  const number = formatNumber(minor < 0n ? -minor : minor, currency);
  const sign = SIGNS[currency];
  return `${minor < 0n ? '−' : ''}${sign ?? `${currency} `}${number}`;
}

export const formatDecimal = (decimal: string, currency: string | null) =>
  currency ? formatMoney(toMinor(decimal, placesOf(currency)).minor, currency) : grouped(decimal);

export const currencyName = (code: string) => {
  try {
    return new Intl.DisplayNames(['en'], { type: 'currency' }).of(code) ?? code;
  } catch {
    return code;
  }
};

const MARKS: [RegExp, string][] = [
  [/US\$/i, 'USD'], [/HK\$/i, 'HKD'], [/NZ\$/i, 'NZD'], [/NT\$/i, 'TWD'], [/S\$/i, 'SGD'], [/A\$/i, 'AUD'], [/C\$/i, 'CAD'],
  [/CN¥/i, 'CNY'], [/₱/, 'PHP'], [/€/, 'EUR'], [/₩/, 'KRW'], [/₹/, 'INR'], [/₫/, 'VND'], [/฿/, 'THB'],
];

/**
 * An amount as a person types it. A lone "$", "¥" or "£" names no one currency, so it changes nothing.
 * Commas group thousands; a single comma before one or two digits is a decimal comma.
 */
export function parseTyped(text: string, current: string | null): { decimal: string; currency: string | null } | null {
  let body = text.trim();
  let currency: string | null = null;
  const mark = MARKS.find(([pattern]) => pattern.test(body));
  if (mark) {
    currency = mark[1];
    body = body.replace(mark[0], '');
  } else {
    const code = /[A-Za-z]{3}/.exec(body)?.[0].toUpperCase();
    if (code) {
      if (!isCurrency(code)) return null;
      currency = code;
      body = body.replace(/[A-Za-z]{3}/, '');
    }
  }
  body = body.replace(/[$¥£\s'’]/g, '');
  const negative = /^[-−]|^\(.*\)$/.test(body);
  body = body.replace(/^[-−+]|[()]/g, '');
  const places = placesOf(currency ?? current);
  if (/^\d+,\d{1,2}$/.test(body)) body = body.replace(',', '.');
  else if (/^\d{1,3}(,\d{3})+(\.\d+)?$/.test(body)) body = body.replaceAll(',', '');
  if (!/^\d+(\.\d+)?$/.test(body)) return null;
  const part = body.split('.')[1] ?? '';
  if (part.length > places) return null;
  const { minor } = toMinor(body, places);
  if (minor > MAX) return null;
  return { decimal: toDecimal(negative ? -minor : minor, places), currency };
}

/** The currencies offered by name; any other is typed as its three letters. */
export const COMMON = ['PHP', 'USD', 'EUR', 'JPY', 'GBP', 'SGD'];
