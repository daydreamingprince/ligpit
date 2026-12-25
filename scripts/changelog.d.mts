export type Token =
  | { type: 'text'; text: string }
  | { type: 'bold'; text: string }
  | { type: 'code'; text: string }
  | { type: 'link'; text: string; href: string };

export type ChangelogItem = Token[];

export interface ChangelogGroup {
  title: string;
  items: ChangelogItem[];
}

export interface ChangelogSection {
  title: string;
  forDevelopers: boolean;
  groups: ChangelogGroup[];
  items: ChangelogItem[];
}

export interface ChangelogEntry {
  version: string;
  date: string | null;
  intro: Token[];
  sections: ChangelogSection[];
  /** A paragraph after the last list, when the entry has one. */
  outro?: Token[];
}

export interface LinkReference {
  label: string;
  href: string;
}

export interface Changelog {
  title: string;
  intro: Token[];
  versions: ChangelogEntry[];
  references: LinkReference[];
}

export declare class ChangelogError extends Error {
  readonly line: number;
  constructor(message: string, line: number);
}

export declare function compareSemver(a: string, b: string): -1 | 0 | 1;
export declare function parseChangelog(text: string): Changelog;
