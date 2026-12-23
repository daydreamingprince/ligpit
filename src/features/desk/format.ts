// Dates and file names. The naming mirrors build_filename in src-tauri/src/rules.rs
// so that "Saved as" matches what the engine will write.
import type { DocKind } from '../../lib/ipc';

const MONTHS = ['Jan', 'Feb', 'Mar', 'Apr', 'May', 'Jun', 'Jul', 'Aug', 'Sep', 'Oct', 'Nov', 'Dec'];

// Direction controls and line breaks can spoof or break a file name on screen.
const BIDI = /[\u061c\u200e\u200f\u202a-\u202e\u2066-\u2069]/g;
const CONTROL = /[\u0000-\u001f\u007f\u2028\u2029]/g;

/** Makes a name or path safe to show without changing the file on disk. */
export function safeName(text: string): string {
  return text.replace(BIDI, '').replace(CONTROL, ' ');
}

export function formatDate(iso: string): string {
  const match = /^(\d{4})-(\d{2})-(\d{2})$/.exec(iso);
  if (!match) return iso;
  return `${Number(match[3])} ${MONTHS[Number(match[2]) - 1]} ${match[1]}`;
}

function toIso(year: number, month: number, day: number): string | null {
  const date = new Date(Date.UTC(year, month - 1, day));
  if (date.getUTCFullYear() !== year || date.getUTCMonth() !== month - 1 || date.getUTCDate() !== day) {
    return null;
  }
  return date.toISOString().slice(0, 10);
}

/** Accepts 2026-03-04, 4 Mar 2026 and March 4, 2026. All-number orders are ambiguous, so refused. */
export function parseDate(text: string): string | null {
  const value = text.trim();
  let match = /^(\d{4})-(\d{1,2})-(\d{1,2})$/.exec(value);
  if (match) return toIso(Number(match[1]), Number(match[2]), Number(match[3]));
  const month = (name: string) => MONTHS.findIndex((m) => name.toLowerCase().startsWith(m.toLowerCase())) + 1;
  match = /^(\d{1,2})\s+([A-Za-z]{3,})\.?,?\s+(\d{4})$/.exec(value);
  if (match && month(match[2]!)) return toIso(Number(match[3]), month(match[2]!), Number(match[1]));
  match = /^([A-Za-z]{3,})\.?\s+(\d{1,2}),?\s+(\d{4})$/.exec(value);
  if (match && month(match[1]!)) return toIso(Number(match[3]), month(match[1]!), Number(match[2]));
  return null;
}

export function slug(input: string, lowercase = false): string {
  const cleaned = input
    .replaceAll('&', 'and')
    .replace(BIDI, '')
    // eslint-disable-next-line no-control-regex
    .replace(/[,/\\:*?"<>|\u0000-\u001f\u007f]/g, '')
    .trim()
    .split(/\s+/)
    .join('-');
  return (lowercase ? cleaned.toLowerCase() : cleaned).replace(/^-+|-+$/g, '');
}

const KIND_WORD: Partial<Record<DocKind, string>> = { receipt: 'receipt', warranty: 'warranty', bill: 'bill' };

export function fileNameFor(iso: string, store: string, item: string, kind: DocKind, ext: string): string {
  const word = KIND_WORD[kind];
  const what = word ? [item.trim(), word].filter(Boolean).join(' ') : item.trim();
  const parts = [iso, slug(store), slug(what, true)].filter(Boolean);
  if (parts.length === 1) parts.push('paper');
  return `${parts.join('_')}.${ext}`;
}

export const capitalize = (text: string) => (text ? text.charAt(0).toUpperCase() + text.slice(1) : text);

/** A readable title for a filed filename such as 2026-03-14_Acme-Hardware_claw-hammer-receipt.png. */
export function titleFromFilename(filename: string): string {
  const shown = safeName(filename);
  const stem = shown.replace(/\.[A-Za-z0-9]{1,8}$/, '');
  // Only Ligpit's own dated names carry a store and item to split apart.
  const dated = /^(\d{4}-\d{2}-\d{2})_(.*)$/.exec(stem);
  // Hyphens between words read as spaces; those in numbers and dates stay.
  if (!dated || !parseDate(dated[1]!)) return stem.replace(/(?<=\p{L})-(?=\p{L})/gu, ' ');
  const parts = dated[2]!.split('_').map((part) => part.replaceAll('-', ' ').trim()).filter(Boolean);
  if (parts.length === 0) return stem;
  if (parts.length === 1) return capitalize(parts[0]!);
  const what = parts.pop()!;
  return `${capitalize(what)}, ${parts.join(' ')}`;
}
