import { formatDate, parseDate } from '../desk/format';

const ENTITIES: Record<string, string> = { '&lt;': '<', '&gt;': '>', '&quot;': '"', '&#39;': "'", '&#x27;': "'", '&amp;': '&' };
const plain = (text: string) => text.replace(/&(lt|gt|quot|#39|#x27|amp);/g, (entity) => ENTITIES[entity]!);

/** The engine's snippet as pieces of plain text. Nothing in it is ever read as markup. */
export function snippetParts(snippet: string): { text: string; marked: boolean }[] {
  let marked = false;
  const parts: { text: string; marked: boolean }[] = [];
  // Marked words with only a space between them are one mark, so they get one underline.
  for (const piece of snippet.replace(/<\/mark>( *)<mark>/g, '$1').split(/(<mark>|<\/mark>)/)) {
    if (piece === '<mark>') marked = true;
    else if (piece === '</mark>') marked = false;
    else if (piece) parts.push({ text: plain(piece), marked });
  }
  return parts;
}

/** Letters without their accents or case, as the engine compares them. */
const fold = (text: string) => text.normalize('NFD').replace(/\p{M}/gu, '').toLowerCase();

/** A title, or a page's text, as pieces, marking the words that start with something searched for. */
export function titleParts(title: string, query: string): { text: string; marked: boolean }[] {
  const terms = fold(query).match(/[\p{L}\p{N}]+/gu) ?? [];
  // The capture keeps the words at the odd places, with what lies between them at the even ones.
  return title
    .split(/([\p{L}\p{N}\p{M}]+)/u)
    .map((text, i) => ({ text, marked: i % 2 === 1 && terms.some((term) => fold(text).startsWith(term)) }))
    .filter((part) => part.text);
}

const MONTH_NAMES = ['january', 'february', 'march', 'april', 'may', 'june', 'july', 'august', 'september', 'october', 'november', 'december'];

/** A day, month or year typed on its own, in the form file names start with. All-number days are ambiguous. */
export function dateIn(query: string): { iso: string; label: string } | null {
  const value = query.trim();
  const day = parseDate(value);
  if (day) return { iso: day, label: formatDate(day) };
  if (/^(19|20)\d\d$/.test(value)) return { iso: value, label: value };
  let found = /^((?:19|20)\d\d)-(0?[1-9]|1[0-2])$/.exec(value);
  let year = found?.[1];
  let month = Number(found?.[2] ?? 0);
  if (!found) {
    found = /^([a-z]{3,})\.?,?\s+((?:19|20)\d\d)$/i.exec(value);
    const word = found?.[1]!.toLowerCase();
    month = word ? MONTH_NAMES.findIndex((name) => name.startsWith(word === 'sept' ? 'sep' : word)) + 1 : 0;
    year = found?.[2];
  }
  if (!year || !month) return null;
  const iso = `${year}-${String(month).padStart(2, '0')}`;
  return { iso, label: formatDate(`${iso}-01`).replace(/^1 /, '') };
}

/** The first and last ISO day covered by a day, month or year from dateIn. */
export function dateRange(iso: string): { from: string; to: string } | null {
  if (/^\d{4}-\d{2}-\d{2}$/.test(iso)) return { from: iso, to: iso };
  const month = /^(\d{4})-(\d{2})$/.exec(iso);
  if (month) {
    const year = Number(month[1]);
    const number = Number(month[2]);
    const last = new Date(Date.UTC(year, number, 0)).getUTCDate();
    return { from: `${month[1]}-${month[2]}-01`, to: `${month[1]}-${month[2]}-${String(last).padStart(2, '0')}` };
  }
  if (/^\d{4}$/.test(iso)) return { from: `${iso}-01-01`, to: `${iso}-12-31` };
  return null;
}
