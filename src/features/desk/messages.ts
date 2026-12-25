// Every sentence on the desk, one whole message per key, with named slots.
// Never build a sentence from fragments; add a new key instead.
import { isMac } from '../shell/platform';

export const MESSAGES = {
  receipt: 'This is a receipt for the {item} from {store}, bought {date}.',
  'receipt.noItem': 'This is a receipt from {store}, dated {date}.',
  warranty: 'This is a warranty for the {item} from {store}, bought {date}.',
  bill: 'This is a bill for {item} from {store}, sent {date}.',
  'bill.noItem': 'This is a bill from {store}, sent {date}.',
  id: 'This is your {item} from {store}, issued {date}.',
  yours: 'This is your {item} from {store}, dated {date}.',
  unknown: 'Ligpit isn’t sure what this is. Call it {name}, dated {date}.',
  noText: 'No words were found on this one. Call it {name}, dated {date}.',
  locked: 'This PDF needs its password, so Ligpit hasn’t read it. Call it {name}, dated {date}.',
  unreadable: 'Ligpit couldn’t read this page. Call it {name}, dated {date}.',
  'unreadable.pdf': 'Ligpit couldn’t read this PDF. Call it {name}, dated {date}.',
  unsupported: 'Ligpit can’t read this type of file. Call it {name}, dated {date}.',
  waiting: 'Ligpit can’t read this one yet. Call it {name}, dated {date}.',
  reading: 'Still reading this one. The papers that are ready can be filed now.',
  'reading.only': 'Still reading this one. You can wait, or fill it in by hand.',
  'date.doubt': 'Or is it {altDate}?',
  shelf: 'Put it in {shelf}.',
  'remind.warranty': 'Cover ends on {remind}.',
  'remind.bill': 'Pay by {remind}.',
  'remind.id': 'It runs out on {remind}.',
  'remind.other': 'Date to remember: {remind}.',
  // A paper already in a drawer.
  filed: '{name} is in {shelf}, dated {date}.',
  'filed.paid': '{name} is in {shelf}, dated {date}, for {amount}.',
  'filed.remind': 'Date to remember: {remind}.',
  // Amounts. Each is a whole sentence of its own, never a fragment added to another.
  'receipt.paid': 'This is a receipt for the {item} from {store}, bought {date} for {amount}.',
  'receipt.noItem.paid': 'This is a receipt from {store}, dated {date}, for {amount}.',
  'warranty.paid': 'This is a warranty for the {item} from {store}, bought {date} for {amount}.',
  'bill.paid': 'This is a bill for {item} from {store}, sent {date}, for {amount}.',
  'bill.noItem.paid': 'This is a bill from {store}, sent {date}, for {amount}.',
  'amount.total': 'The total is {amount}.',
  'amount.in': 'It is money in: {amount}.',
  'amount.none': 'It isn’t a payment.',
} as const;

export type MessageKey = keyof typeof MESSAGES;

export type Slot = 'item' | 'store' | 'date' | 'name' | 'shelf' | 'altDate' | 'remind' | 'amount';

export const SLOT_LABEL: Record<Slot, string> = {
  item: 'Item',
  store: 'Store or issuer',
  date: 'Date',
  remind: 'Date to remember',
  name: 'Name',
  shelf: 'Drawer',
  altDate: 'Other reading of the date',
  amount: 'Amount',
};

export const PLACEHOLDER = {
  item: { warranty: 'which item?', id: 'what kind of ID?', other: 'what is it?' },
  store: { id: 'who issued it?', other: 'who from?' },
  date: 'add a date',
  name: 'give it a name',
  amount: 'how much?',
  shelf: 'which drawer?',
} as const;

export const NOTES = {
  locked: 'This PDF needs its password. You can still file it.',
  unreadable: 'Couldn’t read this page. Try a clearer photo or enter the details by hand.',
  unreadablePdf: 'Couldn’t read this PDF. You can enter the details by hand.',
  dateDoubt: 'Check the underlined date. It could be read two ways.',
  dateGuess: 'Check the underlined date. Ligpit may have taken it from the file, not the page.',
  wordDoubt: 'Check the underlined word. It was hard to read.',
  shelfDoubt: 'Check the drawer. Ligpit isn’t sure about it.',
  badDate: 'Ligpit can’t read that date. Write it like 4 Mar 2026.',
  slowFirstRead:
    'The first reading after installing or updating can take a few minutes while your Mac gets its text reader ready. You can file by hand meanwhile.',
  slowRead: 'This page is taking longer than most.',
  'slowRead.one': 'This page is taking longer than most. 1 more is waiting its turn.',
  'slowRead.more': 'This page is taking longer than most. {n} more are waiting their turn.',
  slowReadPdf: 'This PDF is taking longer than most.',
  'slowReadPdf.one': 'This PDF is taking longer than most. 1 more is waiting its turn.',
  'slowReadPdf.more': 'This PDF is taking longer than most. {n} more are waiting their turn.',
  moveFailed:
    'This file couldn’t be moved. It’s still in Inbox. Check that the folder is available, then try again.',
  indexUnreadable: 'Ligpit couldn’t read its list of your papers. Your files are safe in your folder.',
  indexError: 'Ligpit couldn’t update its list of your papers. Your files are safe in your folder.',
  fault: 'Ligpit couldn’t finish that. Try again, or close Ligpit and open it again.',
  putBack: 'Put back on your desk.',
  undoRefused: 'Couldn’t undo. The file has since moved or changed, so it stays where it is.',
  fileGone: 'This file isn’t here any more. It may have been moved or renamed.',
  amountDoubt: 'Check the underlined amount. It was hard to read.',
  currencyUnknown: 'This paper doesn’t say which currency. Choose it, or file it without one.',
  currencyUnknownFiled: 'This paper doesn’t say which currency. Choose one if you know it.',
  badAmount: 'Ligpit can’t read that amount, so the old one is back. Write it like 1,240.00.',
} as const;

// What the reader says (src-tauri/src/ocr, src-tauri/src/pdf, commands/files.rs) is for
// programmers. This one table turns each reason into words for the desk.
const LATER =
  'Ligpit can’t read this yet. Your file is safe. You can file it by hand, or close Ligpit and open it again later.';
const DAMAGED = 'Ligpit couldn’t read this file. It’s unchanged. Try a clearer copy, or fill in the details by hand.';
const TOO_BIG = 'This file is too large for Ligpit to read. It’s unchanged. You can fill in the details by hand.';
const AGAIN = 'Ligpit will read this again. Your file is unchanged.';
const RESTART = 'Ligpit hasn’t finished reading this. Your file is safe. Close Ligpit and open it again.';
const PASSWORD = 'Ligpit hasn’t read this PDF, because it needs a password. You can still file it.';
const PART = 'Ligpit read only part of this. Your file is unchanged. Check the details before you file it.';
const REINSTALL = 'This copy of Ligpit can’t open PDFs. Your file is unchanged. Install Ligpit again.';
const WRONG_TYPE = 'Ligpit can’t read this type of file. It’s unchanged. You can fill in the details by hand.';

const READER_REASONS: readonly (readonly [string | RegExp, string])[] = [
  ['waiting for this file to download', 'This file isn’t downloaded yet. Download it, then close Ligpit and open it again.'],
  ['text reading is not available', LATER],
  ['text recognition failed', LATER],
  ['the PDF reader stopped', LATER],
  ['index is not available', 'Ligpit couldn’t update its list of your papers. Your file is safe. Close Ligpit and open it again.'],
  [
    'Install HEIF Image Extensions and HEVC Video Extensions from the Microsoft Store to open this HEIC photo.',
    'To read this HEIC photo, add HEIF Image Extensions and HEVC Video Extensions from the Microsoft Store, then open Ligpit again. You can also file it by hand.',
  ],
  ['this file could not be read', DAMAGED],
  ['This file couldn\'t be read.', DAMAGED],
  ['this file could not be opened', 'Ligpit couldn’t open this file. Check that it’s still in your folder, then try again.'],
  ['this file is too large to read', TOO_BIG],
  ['this image has too many pixels', TOO_BIG],
  ['this PDF is too large to process', TOO_BIG],
  ['this file is not a supported image', WRONG_TYPE],
  ['Ligpit can\'t read this type of file.', WRONG_TYPE],
  ['this file is not a readable image', DAMAGED],
  ['this image has no pixels', DAMAGED],
  ['this file is not a readable PDF', DAMAGED],
  [/^page \d+ is outside the \d+ page\(s\) in this PDF$/, DAMAGED],
  ['render resolution must be greater than zero', DAMAGED],
  ['the PDF page could not be rendered', DAMAGED],
  ['this PDF took too long to read', 'This PDF took too long to read. It’s unchanged. You can fill in the details by hand.'],
  ['this PDF needs its password', PASSWORD],
  ['This PDF needs its password.', PASSWORD],
  ['some pages could not be read', PART],
  ['this paper had too much text to keep all of it', PART],
  ['page turned while reading', AGAIN],
  ['file changed while reading', AGAIN],
  ['text reading was cancelled', RESTART],
  ['cancelled; queued for next start', RESTART],
  ['this file could not be saved', 'Ligpit couldn’t save what it read. Your file is unchanged. Check free space, then open Ligpit again.'],
  // The PDF library's own messages name the library, and some end with a system error.
  [/PDFium|^the application path has no parent directory$|^cannot locate the running application/, REINSTALL],
];

/** The desk’s words for a reader’s reason. An unknown reason is never shown as it came. */
export function readerNote(detail: string | null, windows = !isMac()): string | null {
  if (!detail) return null;
  const note = READER_REASONS.find(([raw]) => (typeof raw === 'string' ? raw === detail : raw.test(detail)))?.[1] ?? LATER;
  // Windows reads with the languages installed on it, so a missing one is worth naming.
  return windows && detail === 'text reading is not available'
    ? `${note} You may need to add a language with text recognition in Windows Settings.`
    : note;
}

export const STATE_LINE = {
  reading: 'Reading…',
  waiting: 'Waiting to be read',
  locked: 'Needs its password',
  unreadable: 'Couldn’t read this page',
  unreadablePdf: 'Couldn’t read this PDF',
  noText: 'No text found',
  unsupported: 'Can’t read this type',
  date: 'Check the date',
  check: 'Check the words',
  noShelf: 'Needs a drawer',
} as const;

export interface Part {
  text?: string;
  slot?: Slot;
}

/** Splits a message into plain text and named slots, in the message's own order. */
export function split(key: MessageKey): Part[] {
  return MESSAGES[key]
    .split(/(\{\w+\})/)
    .filter(Boolean)
    .map((piece) => (piece.startsWith('{') ? { slot: piece.slice(1, -1) as Slot } : { text: piece }));
}
