import type { LinkPreview, QrKind, QrOpened, QrRecord } from './types';

export const KINDS: readonly QrKind[] = ['payment', 'wifi', 'link', 'contact', 'ticket_or_pass', 'event', 'sign_in_code', 'other'];

export const KIND_NAME: Record<QrKind, string> = {
  payment: 'Payment',
  wifi: 'Wi-Fi',
  link: 'Link',
  contact: 'Contact',
  ticket_or_pass: 'Ticket or pass',
  event: 'Event',
  sign_in_code: 'Login code',
  other: 'Unknown',
};

type Labelled = Pick<QrRecord, 'kind' | 'person_label' | 'app_label' | 'masked_details' | 'marks'>;

/** The fallback name of an unnamed code, in plain words. */
export const defaultCodeName = (kind: QrKind) => (kind === 'sign_in_code' ? 'Login code' : `${KIND_NAME[kind]} code`);

/** The plain name of a code, from its two labels only. */
export function codeName(code: Labelled): string {
  const parts = [code.person_label, code.app_label].filter(Boolean);
  return parts.length ? parts.join(' · ') : defaultCodeName(code.kind);
}

export const rowTitle = (code: Labelled) =>
  code.person_label ?? code.app_label ?? defaultCodeName(code.kind);

/**
 * Whether the picture must be kept covered. `true` or `false` when known,
 * `null` when an older record has no flag yet and the picture was not read.
 * Any sign-in code seals the whole picture.
 */
export function holdsSignIn(record: QrRecord, opened?: QrOpened | 'failed'): boolean | null {
  if (record.kind === 'sign_in_code' || record.contains_sign_in_code === true) return true;
  if (opened && opened !== 'failed') {
    if (opened.codes.length > 0) return opened.codes.some((code) => code.kind === 'sign_in_code');
    return record.contains_sign_in_code === false ? false : null;
  }
  if (record.contains_sign_in_code === false) return false;
  return null;
}

/** The masked end of an account, such as "··0042". */
export function shortTail(code: Labelled): string | null {
  for (const detail of code.masked_details) {
    const tail = /ending (\S{1,6})$/.exec(detail);
    if (tail) return `··${tail[1]}`;
  }
  return null;
}

const MONTHS = ['Jan', 'Feb', 'Mar', 'Apr', 'May', 'Jun', 'Jul', 'Aug', 'Sep', 'Oct', 'Nov', 'Dec'];

export function plainDate(text: string): string {
  const match = /^(\d{4})-(\d\d)-(\d\d)/.exec(text);
  const month = match && MONTHS[Number(match[2]) - 1];
  return month ? `${Number(match[3])} ${month} ${match[1]}` : text;
}

const region = (code: string) => {
  try {
    return new Intl.DisplayNames(['en'], { type: 'region' }).of(code) ?? code;
  } catch {
    return code;
  }
};

/**
 * The stored details in everyday words. A detail with no everyday words is left out, so a
 * new technical field from the core can never appear on screen by itself.
 */
export function plainDetails(code: Labelled): string[] {
  return code.masked_details.flatMap((detail) => {
    if (detail === 'hidden network') return ['Its name is hidden from Wi-Fi lists'];
    const ending = /^(account|phone) ending (\S+)$/.exec(detail);
    if (ending) return [`${ending[1] === 'phone' ? 'Phone' : 'Account'} number ends in ${ending[2]}`];
    if (detail === 'account hidden') return ['Account number hidden'];
    if (detail === 'phone hidden') return ['Phone number hidden'];
    const at = detail.indexOf(': ');
    const value = detail.slice(at + 2);
    switch (at < 0 ? '' : detail.slice(0, at)) {
      case 'security':
        return [/^(none|nopass)$/i.test(value) ? 'No password needed' : 'Needs a password'];
      case 'city':
        return [value];
      case 'country':
        return [/^[A-Z]{2}$/.test(value) ? region(value) : value];
      case 'currency':
        return [`Paid in ${value}`];
      case 'org':
        return [value];
      case 'email':
        return [`Email ${value}`];
      case 'account':
        return [`Account ${value}`];
      case 'location':
        return [`At ${value}`];
      case 'issuer':
        return value === code.app_label ? [] : [`From ${value}`];
      default:
        return [];
    }
  });
}

export function markWords(code: Labelled): string[] {
  const { fixed_amount: amount, looks_single_use: once, expiry } = code.marks;
  return [
    amount ? `Fixed amount ${[amount.currency, amount.amount].filter(Boolean).join(' ')}` : null,
    once ? 'Looks single-use' : null,
    expiry ? `${code.kind === 'event' ? 'Until' : 'Expires'} ${plainDate(expiry)}` : null,
  ].filter((word): word is string => !!word);
}

/** A sentence in parts; the parts in brackets are the names, and are underlined. */
export type Sentence = (string | [string])[];

export function sentence(code: Labelled): Sentence {
  const person = code.person_label;
  const app = code.app_label;
  const name = person ?? app;
  switch (code.kind) {
    case 'payment': {
      const amount = code.marks.fixed_amount;
      const start: Sentence = person ? ['This is ', [person], '’s payment code'] : ['This is a payment code'];
      if (app) start.push(' for ', [app]);
      if (amount) start.push(', set to ', [[amount.currency, amount.amount].filter(Boolean).join(' ')]);
      return [...start, '.'];
    }
    case 'wifi':
      return name ? ['This is the Wi-Fi code for ', [name], '.'] : ['This is a Wi-Fi code.'];
    case 'ticket_or_pass':
      return name ? ['This is a ticket or pass for ', [name], '.'] : ['This is a ticket or pass.'];
    case 'link':
      return name ? ['This is a link from ', [name], '.'] : ['This is a link.'];
    case 'contact':
      return name ? ['This is ', [name], '’s contact card.'] : ['This is a contact card.'];
    case 'event':
      return name ? ['This is an event code for ', [name], '.'] : ['This is an event code.'];
    case 'sign_in_code':
      return name ? ['This is a login code for ', [app ?? name], '.'] : ['This is a login code.'];
    default:
      return name ? ['This code is for ', [name], '. Ligpit can’t tell what kind it is.'] : ['Ligpit can’t tell what this code is.'];
  }
}

const fold = (text: string) => text.normalize('NFD').replace(/\p{M}/gu, '').toLowerCase();

/** Codes that hold every typed word, best name first. Only stored safe fields are searched. */
export function find(records: readonly QrRecord[], query: string): QrRecord[] {
  const words = fold(query).split(/\s+/).filter(Boolean);
  const phrase = words.join(' ');
  const score = (record: QrRecord) => {
    const person = fold(record.person_label ?? '');
    // The typed name itself comes before longer names that merely hold its words.
    if (person === phrase) return -2;
    if (person.startsWith(phrase)) return -1;
    if (person.startsWith(words[0]!)) return 0;
    if (person.split(/\s+/).some((part) => part.startsWith(words[0]!))) return 1;
    return person.includes(words[0]!) ? 2 : 3;
  };
  const found = records.filter((record) => {
    const hay = fold([record.person_label, record.app_label, KIND_NAME[record.kind], ...record.masked_details].join(' '));
    return words.every((word) => hay.includes(word));
  });
  if (!words.length) return found;
  return [...found].sort((a, b) => score(a) - score(b) || KINDS.indexOf(a.kind) - KINDS.indexOf(b.kind));
}

/** Codes of the same kind under the same name: the ones easy to mix up. */
export function alike(records: readonly QrRecord[], record: QrRecord): QrRecord[] {
  if (!record.person_label || record.kind === 'sign_in_code') return [record];
  // Accents count here: Peña and Pena are two names, though typing "pena" finds both.
  const same = (name: string | null) => (name ?? '').normalize('NFC').toLowerCase().replace(/\s+/g, ' ').trim();
  const who = same(record.person_label);
  return records.filter((other) => other.kind === record.kind && same(other.person_label) === who);
}

/** The name under an open code, with the last digits only when another code reads the same. */
export function fullName(records: readonly QrRecord[], record: QrRecord): string {
  const name = codeName(record);
  const tail = shortTail(record);
  return tail && alike(records, record).some((other) => other !== record && codeName(other) === name) ? `${name} · ${tail}` : name;
}

/** Characters that could hide or reorder part of an address are written out. */
export const visible = (text: string) =>
  text.replace(/[\u0000-\u0020\u007f-\u009f\u200b-\u200f\u2028-\u202e\u2060-\u2069\ufeff]/g, (c) => encodeURIComponent(c));

const HIDDEN_PART = '•••';
/** A long run of letters and numbers in an address is most likely a key to something. */
const keyLike = (part: string) => part.length >= 20 && /\d/.test(part) && /[a-z]/i.test(part) && /^[\w~.=+%-]+$/.test(part);

/** The address with whatever may be a password or a key taken out. The link that opens is unchanged. */
export function withoutSecrets(address: string): string {
  const match = /^([a-z][a-z0-9+.-]*:(?:\/\/)?)([^/?#\\]*)([^?#]*)(\?[^#]*)?(#.*)?$/is.exec(address);
  if (!match) return HIDDEN_PART;
  const [, scheme = '', authority = '', path = '', query = '', fragment = ''] = match;
  const at = authority.lastIndexOf('@');
  const user = authority.slice(0, Math.max(at, 0));
  const safeUser = user.includes(':') ? `${user.slice(0, user.indexOf(':'))}:${HIDDEN_PART}` : keyLike(user) ? HIDDEN_PART : user;
  const values = (part: string) =>
    part &&
    part[0] +
      part
        .slice(1)
        .split('&')
        .map((pair) => (pair.includes('=') ? `${pair.slice(0, pair.indexOf('='))}=${HIDDEN_PART}` : pair && HIDDEN_PART))
        .join('&');
  return [
    scheme,
    at < 0 ? authority : `${safeUser}@${authority.slice(at + 1)}`,
    path.split('/').map((part) => (keyLike(part) ? HIDDEN_PART : part)).join('/'),
    values(query),
    values(fragment),
  ].join('');
}

/** The full address in three parts, so that the site's own name can be marked. */
export function addressParts(link: LinkPreview): [string, string, string] {
  const address = withoutSecrets(link.address);
  const match = /^([a-z][a-z0-9+.-]*:\/\/)([^/?#\\]*)/i.exec(address);
  if (!match) return [visible(address), '', ''];
  const [, scheme, authority] = match as unknown as [string, string, string];
  const at = authority.lastIndexOf('@') + 1;
  const host = authority.slice(at).replace(/:\d*$/, '');
  const start = scheme.length + at;
  return [visible(address.slice(0, start)), visible(host), visible(address.slice(start + host.length))];
}
