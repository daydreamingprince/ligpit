// Same names and shapes as src-tauri/src/qr.rs. No field here ever holds a secret.

export type QrKind = 'payment' | 'wifi' | 'link' | 'contact' | 'ticket_or_pass' | 'event' | 'sign_in_code' | 'other';

export interface FixedAmount {
  amount: string;
  currency: string | null;
}

export interface Marks {
  fixed_amount: FixedAmount | null;
  looks_single_use: boolean;
  expiry: string | null;
}

export interface LinkFlags {
  not_https: boolean;
  lookalike_letters: boolean;
  user_info_before_host: boolean;
}

export interface LinkPreview {
  address: string;
  host: string;
  flags: LinkFlags;
}

export interface QrRecord {
  version: number;
  sha256: string;
  last_known_rel_path: string;
  kind: QrKind;
  person_label: string | null;
  app_label: string | null;
  masked_details: string[];
  marks: Marks;
}

/** Where a code sits on the page, as fractions of the page's width and height. */
export interface QrBox {
  x: number;
  y: number;
  width: number;
  height: number;
}

/** One code read again from the picture. */
export interface QrFound {
  box: QrBox;
  kind: QrKind;
  person_label: string | null;
  app_label: string | null;
  masked_details: string[];
  marks: Marks;
  link: LinkPreview | null;
}

/** An empty list means no code on the page could be read. */
export interface QrOpened {
  codes: QrFound[];
}
