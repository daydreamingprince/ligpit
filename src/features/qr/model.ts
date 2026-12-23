import type { LinkPreview, QrKind, QrRecord } from './types';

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

/** The plain name of a code, from its two labels only. */
export function codeName(code: Labelled): string {
  const parts = [code.person_label, code.app_label].filter(Boolean);
  return parts.length ? parts.join(' · ') : `${KIND_NAME[code.kind]} code`;
}

export const rowTitle = (code: Labelled) => code.person_label ?? code.app_label ?? `${KIND_NAME[code.kind]} code`;

/** The masked end of an account, such as "··0042". */
export function shortTail(code: Labelled): string | null {
  for (const detail of code.masked_details) {
    const tail = /ending (\S{1,6})$/.exec(detail);
    if (tail) return `··${tail[1]}`;
  }
  return null;
}

export function markWords(code: Labelled): string[] {
  const { fixed_amount: amount, looks_single_use: once, expiry } = code.marks;
  return [
    amount ? `Fixed amount ${[amount.currency, amount.amount].filter(Boolean).join(' ')}` : null,
    once ? 'Looks single-use' : null,
    expiry ? `Expires ${expiry.slice(0, 10)}` : null,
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
  const score = (record: QrRecord) => {
    const person = fold(record.person_label ?? '');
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
  const who = fold(record.person_label);
  return records.filter((other) => other.kind === record.kind && fold(other.person_label ?? '') === who);
}

/** Characters that could hide or reorder part of an address are written out. */
export const visible = (text: string) =>
  text.replace(/[\u0000-\u0020\u007f-\u009f\u200b-\u200f\u2028-\u202e\u2060-\u2069\ufeff]/g, (c) => encodeURIComponent(c));

/** The full address in three parts, so that the site's own name can be marked. */
export function addressParts({ address }: LinkPreview): [string, string, string] {
  const match = /^([a-z][a-z0-9+.-]*:\/\/)([^/?#\\]*)/i.exec(address);
  if (!match) return [visible(address), '', ''];
  const [, scheme, authority] = match as unknown as [string, string, string];
  const at = authority.lastIndexOf('@') + 1;
  const host = authority.slice(at).replace(/:\d*$/, '');
  const start = scheme.length + at;
  return [visible(address.slice(0, start)), visible(host), visible(address.slice(start + host.length))];
}
