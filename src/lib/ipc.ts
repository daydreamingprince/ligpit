// The only file that talks to Tauri. Shapes follow docs/plans/ipc.md.
import { invoke } from '@tauri-apps/api/core';
import { listen } from '@tauri-apps/api/event';
import { documentDir, join } from '@tauri-apps/api/path';
import { getCurrentWebview } from '@tauri-apps/api/webview';
import { open } from '@tauri-apps/plugin-dialog';
import type { QrKind, QrOpened, QrRecord } from '../features/qr/types';
import type { NewFile, OpenPdf, PdfPaper, PdfPaperState } from '../features/pdftools/core';
export type { QrKind, QrOpened, QrRecord, QrBox, LinkFlags, LinkPreview, QrFound, Marks, FixedAmount } from '../features/qr/types';

export type Shelf = 'Receipts' | 'Warranties' | 'Bills' | 'IDs' | 'Medical' | 'Important';
export const SHELVES: readonly Shelf[] = ['Receipts', 'Warranties', 'Bills', 'IDs', 'Medical', 'Important'];

export type OcrState =
  | 'queued' | 'running' | 'done' | 'partial' | 'noText'
  | 'needsPassword' | 'waiting' | 'failed' | 'unsupported';

export type SyncKind = 'iCloudDrive' | 'GoogleDrive' | 'OneDrive' | 'Syncthing' | 'Dropbox';

export type AboutLink = 'support' | 'source';

export interface FileView {
  id: number;
  path: string;
  filename: string;
  sha256: string;
  bytes: number;
  ext: string;
  shelf: Shelf | null;
  year: number | null;
  date: string | null;
  store: string | null;
  item: string | null;
  dueDate: string | null;
  reminderNote: string | null;
  state: string;
  snoozedUntil: string | null;
  ocrState: OcrState;
  ocrEngine: string | null;
  ocrDetail: string | null;
  rotatedDeg: number;
}

export interface ReminderRow {
  sha256: string;
  path: string;
  title: string;
  shelf: Shelf | null;
  /** YYYY-MM-DD */
  dueDate: string;
  /** "pending" or "snoozed" in the lists. */
  state: string;
  note: string | null;
}

/** Names as in src-tauri/src/reminder_settings.rs. */
export type PermissionState = 'granted' | 'denied' | 'prompt';
export type ReminderKind = 'bills' | 'warranties' | 'ids' | 'passports' | 'medical' | 'important';
/** How long before the date a notice is wanted. Zero days is the day itself. */
export type Lead = { days: number } | { months: number };

export interface ReminderSettings {
  /** Off until the person turns notices on. */
  notices: boolean;
  permission: PermissionState;
  times: Record<ReminderKind, Lead[]>;
}

/** Overdue papers and those due within 30 days, overdue first. */
export const comingUp = (today: string) => invoke<ReminderRow[]>('coming_up', { today });
/** Every open reminder, however far off, in the same order. */
export const listReminders = (today: string) => invoke<ReminderRow[]>('list_reminders', { today });
export const setReminder = (sha256: string, dueDate: string, note: string | null) =>
  invoke<void>('set_reminder', { sha256, dueDate, note });
export const removeReminder = (sha256: string) => invoke<void>('remove_reminder', { sha256 });
export const snoozeReminder = (sha256: string, until: string) =>
  invoke<void>('snooze_reminder', { sha256, until });
export const doneReminder = (sha256: string) => invoke<void>('done_reminder', { sha256 });
export const undoDone = (sha256: string) => invoke<void>('undo_done', { sha256 });
export const undoSnooze = (sha256: string) => invoke<void>('undo_snooze', { sha256 });
export const getReminderSettings = () => invoke<ReminderSettings>('get_reminder_settings');
export const setReminderNotices = (notices: boolean) =>
  invoke<ReminderSettings>('set_reminder_notices', { notices });
export const setReminderTimes = (kind: ReminderKind, before: Lead[]) =>
  invoke<ReminderSettings>('set_reminder_times', { kind, before });
export const requestNotificationPermission = () =>
  invoke<PermissionState>('request_notification_permission');

/** The computer's live login start answer. No saved copy lives in the app. */
export interface LoginStartState {
  enabled: boolean;
}
export const getLoginStart = () => invoke<LoginStartState>('login_start_get');
export const setLoginStart = (enabled: boolean) =>
  invoke<LoginStartState>('login_start_set', { enabled });
/** Whether the main window is shown right now. */
export const windowVisibilityGet = () => invoke<boolean>('window_visibility_get');
export const onWindowVisibility = (handler: (shown: boolean) => void) =>
  listen<boolean>('window-visibility', (event) => handler(event.payload));

export type DocKind = 'receipt' | 'warranty' | 'bill' | 'id' | 'medical' | 'letter' | 'unknown';

export interface DescribedFile {
  id: number;
  suggestion: SuggestionView | null;
  error: CommandErrorEnvelope | null;
}

export interface CommandErrorEnvelope {
  code: string;
  message: string;
}

/** Names as in src-tauri/src/amounts.rs. */
export type MoneyDirection = 'out' | 'in' | 'notPayment';

export interface AmountReading {
  /**
   * Whole smallest units (the core's i64) as text, so very large totals keep every digit.
   * With no currency, or a guessed one, the number is in hundredths.
   */
  totalMinor: string | null;
  currency: string | null;
  moneyDirection: MoneyDirection | null;
  amountNeedsCheck: boolean;
  currencyIsGuess: boolean;
}

export interface MoneyPaperView {
  docKind: DocKind;
  money: AmountReading | null;
}

export interface MoneySetChanges {
  totalMinor?: string | null;
  currency?: string | null;
  moneyDirection?: MoneyDirection | null;
}

export interface SuggestionView {
  date: string;
  dateNeedsCheck: boolean;
  store: string | null;
  item: string | null;
  shelf: Shelf | null;
  filename: string;
  /** The name before a collision suffix was added. */
  baseFilename?: string;
  reminder: { date: string; kind: 'warranty' | 'bill' | 'id' | 'other'; source: string; isPast: boolean } | null;
  docKind: DocKind;
  doubtfulFields: string[];
  altDate: string | null;
  /** What the paper says about money, from its saved record first, else its saved text. */
  money?: AmountReading | null;
  /** True when the core's own code check found a readable code on this picture. */
  hasQrCode?: boolean;
}

export interface FileEdits {
  shelf?: Shelf;
  date?: string | null;
  store?: string | null;
  item?: string | null;
  filename?: string | null;
  dueDate?: string | null;
  reminderNote?: string | null;
  totalMinor?: string | null;
  currency?: string | null;
  moneyDirection?: MoneyDirection | null;
}

export interface ImportProgress {
  done: number;
  total: number;
}

export interface ImportedFile {
  sourceName: string;
  status: 'imported' | 'duplicate' | 'alreadyInVault' | 'notAdded';
  path: string | null;
  duplicateOf: string | null;
  id: number | null;
  code: string | null;
  message: string | null;
  /** True when this picture is mainly a code and went to QR Codes. */
  inQrCodes?: boolean;
}

export interface ImportUndoResult {
  removed: number[];
  stayed: number[];
  message: string | null;
}

export type VaultIssueKind =
  | 'unreadable' | 'unavailable' | 'vanished' | 'skippedLink' | 'unsupportedEntry'
  | 'directoryUnreadable' | 'invalidMetadataName' | 'corruptMetadata' | 'newerMetadata'
  | 'invalidMetadata' | 'oversizedMetadata' | 'corruptOcr' | 'invalidOcr' | 'oversizedOcr'
  | 'ambiguousMetadata' | 'migrationDeferred' | 'migrationFailed' | 'metadataWriteFailed';

export interface VaultIssue {
  kind: VaultIssueKind;
  relPath: string | null;
  detail: string;
}

export interface VaultStatus {
  state: 'noVault' | 'ready' | 'missing' | 'error';
  vault: string | null;
  syncKind: SyncKind | null;
  code: string | null;
  message: string | null;
  /** Startup findings the window may show as a recovery notice. */
  recovery: VaultIssue[];
}

export interface VaultChoice {
  vault: string;
  syncKind: SyncKind | null;
}

export interface VaultInspect {
  path: string;
  exists: boolean;
  writable: boolean;
  hasFiles: boolean;
  isVault: boolean;
  syncKind: SyncKind | null;
}

export interface FileResult {
  file: FileView;
  from: string;
}

export interface UndoResult {
  file: FileView;
  /** `changed` when the old name was taken and the file got a numbered one. */
  restoredName: 'original' | 'changed';
}

export type ReadingState = 'waiting' | 'reading' | 'done' | 'couldNotRead';

export interface SearchResult {
  id: number;
  path: string;
  filename: string;
  shelf: Shelf | null;
  year: number | null;
  date: string | null;
  /** Escaped text; only <mark> and </mark> are tags. */
  snippet: string;
  matchedIn: 'name' | 'text' | 'nameAndText';
  nameMatch: boolean;
  readingState: ReadingState;
  missing: boolean;
}

export interface SearchCorrection {
  typed: string;
  used: string;
}

export interface SearchGroups {
  /** Papers with the saved date the typed words stand for. */
  dated: number;
  /** Papers whose name matches the words. */
  names: number;
  /** Papers whose page matches the words only. */
  words: number;
}

export interface SearchAnswer {
  /** The true number of matching papers, across every page. */
  total: number;
  groups: SearchGroups;
  results: SearchResult[];
  /** The close word used because the literal words found nothing. */
  correction: SearchCorrection | null;
}

export interface SearchOptions {
  /** Narrows every part of the answer to papers saved in this date range. */
  from?: string;
  to?: string;
  /** Adds papers saved on the date the typed words stand for. */
  typedDate?: { from: string; to: string };
  limit?: number;
  offset?: number;
}

export interface PreviewText {
  id: number;
  state: OcrState;
  text: string;
  engine: string | null;
  detail: string | null;
}

export interface UpdateRelease {
  version: string;
  date: string;
  notes: string;
}

export interface UpdateInstalled {
  version: string;
  date: string;
}

export interface UpdateSnapshot {
  checking: boolean;
  asked: boolean;
  lastChecked: string | null;
  lastAttemptDay: string | null;
  firstOpenedDay: string | null;
  installed: UpdateInstalled | null;
  /** An install that was under way while this copy is still older: it did not finish. */
  unfinished?: UpdateInstalled | null;
  cached: UpdateRelease | null;
  nextOpen: boolean;
  currentVersion: string;
  platform: string;
  available: boolean;
  canReplace: boolean;
}

export interface UpdateCheckReply {
  attempted: boolean;
  /** skipped, found, newest, failed or unavailable. */
  result: string;
  release: UpdateRelease | null;
  at: string | null;
}

export interface UpdateProgress {
  received: number;
  total: number | null;
}

export interface UpdateNextOpenReply {
  status: string;
  release: UpdateRelease | null;
}

/** Update commands never take an address, version or file path from the page. */
export const updateState = () => invoke<UpdateSnapshot>('update_state');
export const updateAnswer = (yes: boolean) => invoke<void>('update_answer', { yes });
export const updateSetChecking = (on: boolean) => invoke<void>('update_set_checking', { on });
export const updateMarkAsked = () => invoke<void>('update_mark_asked');
export const updateCheckDaily = () => invoke<UpdateCheckReply>('update_check_daily');
export const updateCheckNow = () => invoke<UpdateCheckReply>('update_check_now');
export const updateDownload = () => invoke<UpdateRelease>('update_download');
export const updateStop = () => invoke<void>('update_stop');
export const updateChooseNextOpen = () => invoke<void>('update_choose_next_open');
export const updateClearNextOpen = () => invoke<void>('update_clear_next_open');
export const updateInstall = () => invoke<void>('update_install');
export const updateInstallNextOpen = () => invoke<UpdateNextOpenReply>('update_install_next_open');
export const updateAckInstalled = () => invoke<void>('update_ack_installed');
export const updateOpenDownloadPage = () => invoke<void>('update_open_download_page');
export const onUpdateProgress = (handler: (progress: UpdateProgress) => void) =>
  listen<UpdateProgress>('update-progress', (event) => handler(event.payload));

export interface SettingsView {
  vaultPath: string | null;
  mute: boolean;
  /** Percent: 100 to 200. */
  textSize: number;
}

export interface ShelfSummary {
  shelf: Shelf;
  key: number;
  count: number;
  lastFiledTitle: string | null;
}

export interface OcrProgress {
  files: { relPath: string; state: OcrState; detail: string | null }[];
  total: number;
  completed: number;
  running: number;
  queued: number;
  waiting: number;
  failed: number;
}

export type DropEvent =
  | { type: 'enter' | 'over' | 'leave' }
  | { type: 'drop'; paths: string[] };

/** The stable `code` of a failed command, or "internal" for anything else. */
export function errorCode(error: unknown): string {
  if (error && typeof error === 'object' && 'code' in error && typeof error.code === 'string') {
    return error.code;
  }
  return 'internal';
}

export const vaultStatus = () => invoke<VaultStatus>('vault_status');
export const vaultInspect = (path: string) => invoke<VaultInspect>('vault_inspect', { path });
export const vaultChoose = (path: string) => invoke<VaultChoice>('vault_choose', { path });
export const vaultUseExisting = (path: string) => invoke<VaultChoice>('vault_use_existing', { path });
export const getSettings = () => invoke<SettingsView>('get_settings');
export const setMute = (mute: boolean) => invoke<SettingsView>('set_mute', { mute });
export const setTextSize = (textSize: number) => invoke<SettingsView>('set_text_size', { textSize });
export const importPaths = (paths: string[]) => invoke<ImportedFile[]>('import_paths', { paths });
export const listInbox = () => invoke<FileView[]>('list_inbox');
export const suggestFile = (id: number, edits?: FileEdits) =>
  invoke<SuggestionView>('suggest_file', edits ? { id, edits } : { id });

export const describeFiles = (ids: number[]) => invoke<DescribedFile[]>('describe_files', { ids });
export const fileFile = (id: number, edits: FileEdits) =>
  invoke<FileResult>('file_file', { id, edits });
export const moveFile = (id: number, shelf: Shelf, date?: string | null) =>
  invoke<FileResult>('move_file', { id, shelf, date: date ?? null });
export const renameFile = (id: number, name: string) =>
  invoke<FileResult>('rename_file', { id, name });
/** What the person must be told before a paper is removed. */
export interface RemovalCheck {
  name: string;
  /** Ligpit did not copy this file in, so it may be the only one. */
  onlyCopy: boolean;
  /** Other papers in Ligpit with exactly the same contents. */
  otherCopies: number;
  reading: boolean;
  /** False where the drive has no Trash or Recycle Bin. */
  canTrash: boolean;
}
export const removalCheck = (id: number) => invoke<RemovalCheck>('removal_check', { id });
export const removeFile = (id: number) => invoke<{ file: FileView }>('remove_file', { id });
export const restoreRemoved = (id: number) => invoke<UndoResult>('restore_removed', { id });
export const rotateFile = (id: number, clockwise: boolean) =>
  invoke<FileView>('rotate_file', { id, clockwise });
export const readAgain = (id: number) => invoke<FileView>('read_again', { id });
export const showInFolder = (id: number) => invoke<void>('show_in_folder', { id });
export const undoFiling = (id: number) => invoke<UndoResult>('undo_filing', { id });
export const undoImport = (ids: number[]) => invoke<ImportUndoResult>('undo_import', { ids });

export const qrList = () => invoke<QrRecord[]>('qr_list');
export const qrOpen = (sha256: string) => invoke<QrOpened>('qr_open', { sha256 });
export const qrImage = (sha256: string, maxPx: number) =>
  invoke<ArrayBuffer>('qr_image', { sha256, maxPx });
/** The core reads the address from the picture again; the window never sends one. */
export const qrOpenLink = (sha256: string, code: number) =>
  invoke<void>('qr_open_link', { sha256, code });
export const qrSetLabels = (
  sha256: string,
  kind: QrKind,
  personLabel: string | null,
  appLabel: string | null,
) => invoke<QrRecord>('qr_set_labels', { sha256, kind, personLabel, appLabel });
export const qrKeep = (id: number) => invoke<FileView>('qr_keep', { id });
export const qrNotCode = (id: number) => invoke<FileView>('qr_not_code', { id });
export const search = (query: string, options: SearchOptions = {}) =>
  invoke<SearchAnswer>('search', { query, ...options });
export const recentFilings = (limit: number) => invoke<FileView[]>('recent_filings', { limit });
export const openLink = (link: AboutLink) => invoke<void>('open_link', { link });
export const getFile = (id: number) => invoke<FileView>('get_file', { id });
export const listShelf = (shelf: Shelf) => invoke<FileView[]>('list_shelf', { shelf });
export const getPreviewText = (id: number) => invoke<PreviewText>('get_preview_text', { id });
export const getPageImage = (id: number, page: number, maxPx: number) =>
  invoke<ArrayBuffer>('get_page_image', { id, page, maxPx });
export const getPageCount = (id: number) => invoke<number>('get_page_count', { id });
export const shelfSummary = () => invoke<ShelfSummary[]>('shelf_summary');

export const onOcrProgress = (handler: (progress: OcrProgress) => void) =>
  listen<OcrProgress>('ocr-progress', (event) => handler(event.payload));

export const onImportProgress = (handler: (progress: ImportProgress) => void) =>
  listen<ImportProgress>('import-progress', (event) => handler(event.payload));

export const onFileDrop = (handler: (event: DropEvent) => void) =>
  getCurrentWebview().onDragDropEvent(({ payload }) => {
    handler(payload.type === 'drop' ? { type: 'drop', paths: payload.paths } : { type: payload.type });
  });

/** The default Vault: Documents/Ligpit Vault. */
export const defaultVaultPath = async () => join(await documentDir(), 'Ligpit Vault');

export async function pickFolder(): Promise<string | null> {
  const chosen = await open({ directory: true, multiple: false });
  return typeof chosen === 'string' ? chosen : null;
}

export async function pickFiles(): Promise<string[]> {
  const chosen = await open({
    multiple: true,
    filters: [{ name: 'Documents and photos', extensions: ['pdf', 'jpg', 'jpeg', 'png', 'webp', 'tif', 'tiff', 'heic'] }],
  });
  if (!chosen) return [];
  return Array.isArray(chosen) ? chosen : [chosen];
}

/* ----- money (version 0.2 and later) ----- */

/** One filed paper that carries an amount. */
export interface MoneyPaper {
  id: number;
  date: string | null;
  store: string | null;
  item: string | null;
  /** The heading it prints under, such as Groceries. */
  type: string | null;
  docKind: DocKind;
  totalMinor: string;
  currency: string | null;
  moneyDirection: MoneyDirection;
  amountNeedsCheck: boolean;
}

/** Papers that may be one payment, such as a bill, its payment and its receipt. */
export interface PossibleDouble {
  ids: number[];
  /** The paper that stands for the group once the person says it is one payment. */
  countId: number;
  /** What they share, in words: "Same shop, amount and reference HP-4471." */
  reason: string;
  decision: 'same' | 'different' | null;
}

export interface MoneyData {
  /** The computer's date, so the page opens on this month. */
  today: string;
  papers: MoneyPaper[];
  doubles: PossibleDouble[];
}

export const moneyList = () => invoke<MoneyData>('money_list');
export const moneySetCurrency = (id: number, currency: string | null) => invoke<void>('money_set_currency', { id, currency });
/** The paper's kind and the money it carries, read without changing the paper. */
export const moneyGet = (id: number) => invoke<MoneyPaperView>('money_get', { id });
/** Changes only the parts given. Answering a currency remembers it for the shop; an amount alone does not. */
export const moneySet = (id: number, changes: MoneySetChanges) => {
  const args: Record<string, unknown> = { id };
  if (changes.totalMinor !== undefined) args.totalMinor = changes.totalMinor;
  if (changes.currency !== undefined) args.currency = changes.currency;
  if (changes.moneyDirection !== undefined) args.moneyDirection = changes.moneyDirection;
  return invoke<MoneyPaperView>('money_set', args);
};
/** Takes the last money change on this paper back, exactly. */
export const moneyUndo = (id: number) => invoke<MoneyPaperView>('money_undo', { id });
export const moneyDecideDouble = (ids: number[], decision: PossibleDouble['decision']) =>
  invoke<void>('money_decide_double', { ids, decision });

/** Phone Snap, as in src-tauri/src/snap/commands.rs. */
export interface SnapStarted {
  /** The code, drawn as one square per module. */
  qrSvg: string;
}
export interface SnapReport {
  /** False once the code has expired or been stopped. */
  active: boolean;
  paired: boolean;
  /** How much of the photo coming in is here, 0 to 1. */
  receiving: number | null;
  /** The last thing the phone sent that was not added. */
  refused: 'tooLarge' | 'notPicture' | null;
  /** The photos added with this code, oldest first. */
  names: string[];
}
export const snapStart = () => invoke<SnapStarted>('snap_start');
export const snapReport = () => invoke<SnapReport>('snap_report');
export const snapStop = () => invoke<void>('snap_stop');

/* ----- PDF pages ----- */

export const listPdfs = () => invoke<PdfPaper[]>('list_pdfs');
export const getPdfPaperStates = (ids: string[]) => invoke<PdfPaperState[]>('get_pdf_paper_states', { ids });
export const openPdf = (id: string, password?: string) =>
  invoke<OpenPdf>('open_pdf', password === undefined ? { id } : { id, password });
export const getPdfPageImage = (id: string, page: number, maxPx: number) =>
  invoke<ArrayBuffer>('get_pdf_page_image', { id, page, maxPx });
export const closePdfs = (ids: string[]) => invoke<void>('close_pdfs', { ids });

export interface PdfSaveProgress {
  jobId: string;
  done: number;
  total: number;
}

export const savePdfs = (files: NewFile[], jobId: string) =>
  invoke<string[]>('save_pdfs', { files, jobId });
export const placePdfSave = (jobId: string) =>
  invoke<string[]>('place_pdf_save', { jobId });
export const cancelPdfJob = (jobId: string) =>
  invoke<void>('cancel_pdf_job', { jobId });
export const undoPdfSave = (jobId: string) =>
  invoke<string[]>('undo_pdf_save', { jobId });
export const onPdfSaveProgress = (handler: (progress: PdfSaveProgress) => void) =>
  listen<PdfSaveProgress>('pdf-save-progress', (event) => handler(event.payload));
