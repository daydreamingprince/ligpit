// What one waiting paper says: its sentence, title, file name and state line.
import type { FileEdits, FileView, MoneyDirection, Shelf, SuggestionView } from '../../lib/ipc';
import { formatDecimal, placesOf, toDecimal, toMinor } from '../money/money';
import { capitalize, fileNameFor, formatDate, safeName, slug, titleFromFilename } from './format';
import { MESSAGES, PLACEHOLDER, STATE_LINE, split, type MessageKey, type Slot } from './messages';

/** What the person changed. `undefined` means "use the suggestion"; dates are ISO. */
export interface Edits {
  shelf?: Shelf;
  date?: string;
  altDate?: string;
  store?: string;
  item?: string;
  name?: string;
  remind?: string;
  /** Typed text that is not a date yet. It stays in its slot, and the paper waits. */
  badDate?: string;
  badRemind?: string;
  /** Plain decimal text, such as "1240.00"; "" means no amount. */
  amount?: string;
  currency?: string;
  direction?: MoneyDirection;
  /** Typed text that was not an amount. It never stops filing. */
  badAmount?: string;
  cleared?: Partial<Record<'date' | 'store' | 'item' | 'shelf', boolean>>;
}

export type PaperState =
  | 'reading' | 'ready' | 'noText' | 'locked' | 'unreadable' | 'unsupported' | 'waiting';

export interface PaperMoney {
  /** Plain decimal text, or "" when no amount was read. */
  amount: string;
  /** Null until the paper or the person says which. A guess is never shown as the answer. */
  currency: string | null;
  guess: string | null;
  direction: MoneyDirection;
  doubtful: boolean;
}

function moneyOf(known: SuggestionView | null, edits: Edits): PaperMoney | null {
  const read = known?.money;
  // A reading with no amount says nothing; the sentence stays exactly as it was before amounts.
  if (!read || (read.totalMinor === null && edits.amount === undefined)) return null;
  const sure = read.currencyIsGuess ? null : read.currency;
  const currency = edits.currency ?? sure;
  // A guessed currency's total is in hundredths, so only a sure one says where the point goes.
  const readAs = read.totalMinor === null ? '' : toDecimal(BigInt(read.totalMinor), placesOf(sure));
  let amount = edits.amount ?? readAs;
  let dropped = false;
  if (amount) {
    const places = placesOf(currency);
    const { minor, exact } = toMinor(amount, places);
    dropped = !exact;
    if (exact) amount = toDecimal(minor, places);
  }
  return {
    amount, currency,
    guess: currency ? null : read.currency,
    direction: edits.direction ?? read.moneyDirection ?? 'out',
    doubtful: dropped || (read.amountNeedsCheck && edits.amount === undefined),
  };
}

export interface Paper {
  money: PaperMoney | null;
  id: number;
  file: FileView;
  state: PaperState;
  /** True once there is enough to file: the engine has answered and it is not being read. */
  ready: boolean;
  suggestion: SuggestionView | null;
  shelf: Shelf | null;
  date: string;
  altDate: string | null;
  store: string;
  item: string;
  name: string;
  remind: string | null;
  /** A typed date cannot be read: nothing is filed until it is fixed or put back. */
  unread: { date: string | null; remind: string | null };
  doubts: Set<'date' | 'store' | 'item' | 'shelf'>;
  keys: MessageKey[];
  title: string;
  filename: string;
  stateLine: string;
  needsLook: boolean;
}

export function stateOf(file: FileView, byHand: boolean): PaperState {
  switch (file.ocrState) {
    case 'queued':
    case 'running':
      return byHand ? 'ready' : 'reading';
    case 'noText':
      return 'noText';
    case 'needsPassword':
      return 'locked';
    case 'failed':
      return 'unreadable';
    case 'unsupported':
      return 'unsupported';
    case 'waiting':
      return 'waiting';
    default:
      return 'ready';
  }
}

const stem = (filename: string) => safeName(filename).replace(/\.[A-Za-z0-9]{1,8}$/, '');

export function buildPaper(
  file: FileView,
  suggestion: SuggestionView | null,
  edits: Edits,
  byHand: boolean,
  resolvedFilename?: string,
): Paper {
  const state = stateOf(file, byHand);
  const reading = state === 'reading';
  const known = reading ? null : suggestion;
  const kind = known?.docKind ?? 'unknown';
  const ext = file.ext.toLowerCase();

  const shelf = edits.shelf ?? known?.shelf ?? null;
  const date = edits.date ?? known?.date ?? '';
  const store = edits.store ?? known?.store ?? '';
  const item = edits.item ?? known?.item ?? '';
  const suggestedStem = stem(known ? (known.baseFilename ?? known.filename) : file.filename).replace(/^\d{4}-\d{2}-\d{2}_?/, '');
  // The engine writes "paper" when there is nothing to call it: that is an empty name, not a name.
  const name = edits.name ?? (suggestedStem === 'paper' ? '' : suggestedStem);
  const altDate = edits.altDate ?? (known?.dateNeedsCheck ? known.altDate : null);
  const pastReminder = known?.reminder?.isPast ?? false;
  const remind = edits.remind ?? (known?.reminder && !pastReminder ? known.reminder.date : null);

  const unread = { date: edits.badDate ?? null, remind: edits.badRemind ?? null };
  const doubts = new Set<'date' | 'store' | 'item' | 'shelf'>();
  for (const field of known?.doubtfulFields ?? []) {
    if ((field === 'date' || field === 'store' || field === 'item') && edits[field] === undefined) doubts.add(field);
    if (field === 'shelf' && known?.shelf && !edits.shelf) doubts.add('shelf');
  }

  const pdf = ext === 'pdf';
  let main: MessageKey;
  if (state === 'noText' || state === 'locked' || state === 'unreadable' || state === 'unsupported' || state === 'waiting') {
    main = state === 'unreadable' && pdf ? 'unreadable.pdf' : state;
  } else if (kind === 'medical' || kind === 'letter') {
    main = 'yours';
  } else if ((kind === 'receipt' || kind === 'bill') && !known?.item && !item) {
    main = `${kind}.noItem`;
  } else {
    main = kind;
  }

  // A typed name is never dropped for a sentence with no word for it, as when reading finishes.
  if (edits.name !== undefined && !split(main).some((part) => part.slot === 'name')) {
    main = 'unknown';
    doubts.delete('store');
    doubts.delete('item');
  }

  // The amount joins the sentence as a whole message of its own.
  const money = moneyOf(known, edits);
  let extra: MessageKey | null = null;
  if (money) {
    const paid = `${main}.paid` as MessageKey;
    if (money.direction === 'notPayment') extra = 'amount.none';
    else if (money.direction === 'in') extra = 'amount.in';
    else if (paid in MESSAGES) main = paid;
    else extra = 'amount.total';
  }

  // Until the engine has described the paper there is nothing true to say about it.
  const keys: MessageKey[] = reading ? ['reading'] : known ? [main] : [];
  if (known) {
    if (doubts.has('date') && altDate) keys.push('date.doubt');
    if (extra) keys.push(extra);
    keys.push('shelf');
    if (remind || unread.remind !== null) keys.push(`remind.${known?.reminder?.kind ?? 'other'}`);
  }

  // Messages built around {name} name the file from that word; the others from store and item.
  const named = split(main).some((part) => part.slot === 'name');
  const iso = date || known?.date || '';
  let filename = safeName(known?.filename ?? file.filename);
  if (known) {
    const touched =
      edits.date !== undefined || (named ? edits.name !== undefined : edits.store !== undefined || edits.item !== undefined);
    if (touched) {
      filename = named
        ? `${[iso, slug(name) || 'paper'].join('_')}.${ext}`
        : fileNameFor(iso, store, item, kind, ext);
    }
  }
  if (resolvedFilename) filename = safeName(resolvedFilename);

  let title: string;
  if (reading || !known) title = titleFromFilename(file.filename);
  else if (named) title = edits.name || (suggestedStem === 'paper' ? titleFromFilename(file.filename) : suggestedStem.replaceAll('-', ' '));
  else {
    const word = kind === 'receipt' || kind === 'warranty' || kind === 'bill' ? kind : '';
    const head = capitalize(word ? [item, word].filter(Boolean).join(' ') : item || 'Paper');
    title = store ? `${head}, ${store}` : head;
  }

  const stateLine =
    state === 'reading' ? STATE_LINE.reading
    : state === 'unreadable' && pdf ? STATE_LINE.unreadablePdf
    : state !== 'ready' ? STATE_LINE[state]
    : !known ? ''
    : unread.date !== null || unread.remind !== null ? STATE_LINE.date
    : doubts.has('date') ? STATE_LINE.date
    : doubts.size ? STATE_LINE.check
    : !shelf ? STATE_LINE.noShelf
    : '';

  return {
    id: file.id, file, state, ready: !reading && known !== null, suggestion: known,
    shelf, date, altDate, store, item, name, money,
    remind, unread, doubts, keys, title, filename, stateLine,
    needsLook: !reading && known !== null && (unread.date !== null || unread.remind !== null || !shelf || doubts.size > 0 || state === 'noText' || state === 'locked' || state === 'unreadable' || state === 'unsupported'),
  };
}

export function placeholderFor(paper: Paper, slot: Slot): string {
  const kind = paper.suggestion?.docKind;
  if (slot === 'item') return kind === 'warranty' ? PLACEHOLDER.item.warranty : kind === 'id' ? PLACEHOLDER.item.id : PLACEHOLDER.item.other;
  if (slot === 'store') return kind === 'id' ? PLACEHOLDER.store.id : PLACEHOLDER.store.other;
  if (slot === 'date' || slot === 'name' || slot === 'shelf' || slot === 'amount') return PLACEHOLDER[slot];
  return '';
}

export function slotValue(paper: Paper, slot: Slot): string {
  switch (slot) {
    case 'date': return paper.unread.date ?? (paper.date && formatDate(paper.date));
    case 'altDate': return paper.altDate ? formatDate(paper.altDate) : '';
    case 'remind': return paper.unread.remind ?? (paper.remind ? formatDate(paper.remind) : '');
    case 'shelf': return paper.shelf ?? '';
    case 'item': return paper.item;
    case 'store': return paper.store;
    case 'name': return paper.name;
    case 'amount': return paper.money?.amount ? formatDecimal(paper.money.amount, paper.money.currency) : '';
  }
}

/** The whole sentence as plain words, for announcements and sizing. */
export function plainSentence(paper: Paper): string {
  return paper.keys
    .map((key) => split(key).map((part) => part.text ?? (slotValue(paper, part.slot!) || placeholderFor(paper, part.slot!))).join(''))
    .join(' ');
}

/** Only what the person changed, plus the drawer, so the engine's own values apply otherwise. */
export function editsForEngine(paper: Paper, edits: Edits): FileEdits {
  const out: FileEdits = { shelf: paper.shelf ?? undefined };
  if (!paper.suggestion) return out;
  if (edits.date !== undefined) out.date = edits.date;
  if (edits.store !== undefined) out.store = edits.store;
  if (edits.item !== undefined) out.item = edits.item;
  const named = paper.keys[0] !== undefined && split(paper.keys[0]).some((part) => part.slot === 'name');
  if (named && paper.filename !== paper.suggestion.filename) out.filename = paper.filename;
  if (edits.remind !== undefined) out.dueDate = edits.remind;
  // As above: only what the person changed about the money.
  if (paper.money) {
    if (edits.amount !== undefined || edits.currency !== undefined) {
      out.totalMinor = paper.money.amount ? toMinor(paper.money.amount, placesOf(paper.money.currency)).minor.toString() : '';
      // Only a currency the person chose or confirmed is sent; a clear sign or a guess is
      // carried by the core's own reading, and editing the amount alone remembers no shop.
      if (edits.currency !== undefined && paper.money.currency) out.currency = paper.money.currency;
    }
    if (edits.direction !== undefined) out.moneyDirection = edits.direction;
  }
  return out;
}
