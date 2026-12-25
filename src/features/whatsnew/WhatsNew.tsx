import { useEffect, useRef, useState, type KeyboardEvent } from 'react';
import { version } from '../../../package.json';
import type { ChangelogEntry, ChangelogItem, ChangelogSection, Token } from '../../lib/changelog';
import { source } from './source';
import './whatsnew.css';

const MONTHS = ['January', 'February', 'March', 'April', 'May', 'June', 'July', 'August', 'September', 'October', 'November', 'December'];

/** 2026-12-09 becomes "9 December 2026", read from the text so no time zone can move it. */
function dateWords(date: string, short = false) {
  const [year, month, day] = date.split('-').map(Number);
  const name = MONTHS[month! - 1]!;
  return `${day} ${short ? name.slice(0, 3) : name} ${year}`;
}

const known = (section: ChangelogSection) => section.title.toLowerCase() === 'known problems';
const count = (section: ChangelogSection) => section.groups.reduce((n, g) => n + g.items.length, section.items.length);

/** Changelog text is only ever React text. A link is its words and its address, not an anchor. */
function Words({ tokens }: { tokens: Token[] }) {
  return tokens.map((token, i) => {
    if (token.type === 'bold') return <strong key={i}>{token.text}</strong>;
    if (token.type === 'code') return <code key={i}>{token.text}</code>;
    if (token.type === 'link') {
      return (
        <span key={i}>
          {token.text !== token.href && `${token.text} `}
          <span className="news-address">{token.text === token.href ? token.href : `(${token.href})`}</span>
        </span>
      );
    }
    return <span key={i}>{token.text}</span>;
  });
}

/** Paragraphs are separated by a text token holding a blank line. */
function paragraphs(tokens: Token[]) {
  const out: Token[][] = [[]];
  for (const token of tokens) {
    if (token.type === 'text' && token.text === '\n\n') out.push([]);
    else out[out.length - 1]!.push(token);
  }
  return out.filter((p) => p.length > 0);
}

function Items({ items }: { items: ChangelogItem[] }) {
  if (items.length === 0) return null;
  return (
    <ul>
      {items.map((item, i) => (
        <li key={i}>
          <Words tokens={item} />
        </li>
      ))}
    </ul>
  );
}

function Lists({ section }: { section: ChangelogSection }) {
  return (
    <>
      <Items items={section.items} />
      {section.groups.map((group) => (
        <div className="news-group" key={group.title}>
          <h4>{group.title}</h4>
          <Items items={group.items} />
        </div>
      ))}
    </>
  );
}

/** Turns down when what it belongs to is open. */
function Chevron() {
  return (
    <svg className="i news-chevron" viewBox="0 0 16 16" aria-hidden="true"><path d="M6 3l5 5-5 5" /></svg>
  );
}

function Stamp({ entry }: { entry: ChangelogEntry }) {
  return (
    <span className={`stamp news-stamp ${entry.date ? 'p-warranties' : 'p-bills news-draft'}`}>
      {entry.date ? dateWords(entry.date, true) : 'In progress'}
      <small>{entry.date ? `version ${entry.version}` : 'not released yet'}</small>
    </span>
  );
}

function Entry({ entry, only, first }: { entry: ChangelogEntry; only: boolean; first: boolean }) {
  const [open, setOpen] = useState(first);
  const root = useRef<HTMLElement>(null);
  const name = entry.date ? `Version ${entry.version}` : 'Unreleased';
  const said = entry.date ? `, ${dateWords(entry.date)}` : ', in progress';
  const jumps = entry.sections.filter((s) => !s.forDevelopers);
  const jump = (title: string) => {
    const heading = [...root.current!.querySelectorAll<HTMLElement>('[data-section]')].find((h) => h.dataset.section === title);
    heading?.focus({ preventScroll: true });
    heading?.scrollIntoView?.({ block: 'start' });
  };
  const title = (
    <>
      {name}
      <span className="sr">{said}</span>
    </>
  );

  return (
    <article className="news-entry" data-open={open} ref={root}>
      <div className="news-margin" aria-hidden="true">
        <Stamp entry={entry} />
      </div>
      <div className="news-body">
        <h2>
          {only ? (
            title
          ) : (
            <button type="button" aria-expanded={open} onClick={(event) => {
              event.currentTarget.focus();
              setOpen(!open);
            }}>
              <Chevron />
              <span>{title}</span>
            </button>
          )}
        </h2>
        {open && (
          <div className="news-text">
            {paragraphs(entry.intro).map((p, i) => (
              <p key={i}>
                <Words tokens={p} />
              </p>
            ))}
            {jumps.length > 1 && (
              <div className="news-jumps" role="group" aria-label={`Parts of ${name}`}>
                {jumps.map((s) => (
                  <button type="button" key={s.title} className={known(s) ? 'news-known' : undefined} onClick={() => jump(s.title)}>
                    {s.title} <span className="mono">{count(s)}</span>
                  </button>
                ))}
              </div>
            )}
            {entry.sections.map((section) =>
              section.forDevelopers ? (
                <details className="news-section" key={section.title}>
                  <summary>
                    <Chevron />
                    {section.title}
                  </summary>
                  <Lists section={section} />
                </details>
              ) : (
                <section className={`news-section${known(section) ? ' news-known' : ''}`} key={section.title}>
                  <h3 tabIndex={-1} data-section={section.title}>{section.title}</h3>
                  <Lists section={section} />
                </section>
              ),
            )}
            {paragraphs(entry.outro ?? []).map((p, i) => (
              <p key={i}>
                <Words tokens={p} />
              </p>
            ))}
          </div>
        )}
      </div>
    </article>
  );
}

export function WhatsNew({ onBack, backLabel = 'About' }: { onBack: () => void; backLabel?: string }) {
  const screen = useRef<HTMLDivElement>(null);
  const back = useRef<HTMLButtonElement>(null);
  const [entries, setEntries] = useState<ChangelogEntry[] | 'loading' | 'unreadable'>('loading');

  useEffect(() => {
    const before = document.activeElement;
    back.current?.focus();
    let live = true;
    source.load().then(
      (loaded) => live && setEntries(loaded),
      () => live && setEntries('unreadable'),
    );
    return () => {
      live = false;
      if (before instanceof HTMLElement) before.focus();
    };
  }, []);

  // Keys stop here: Escape goes back to About only, and nothing reaches the desk.
  const keys = (event: KeyboardEvent) => {
    event.stopPropagation();
    if (event.key === 'Escape') {
      event.preventDefault();
      onBack();
    } else if (event.key === 'Tab') {
      const stops = [...screen.current!.querySelectorAll<HTMLElement>('button, summary')];
      const at = document.activeElement!;
      // A heading jumped to is not a stop: it is at the edge when no stop lies beyond it.
      const beyond = event.shiftKey ? Node.DOCUMENT_POSITION_PRECEDING : Node.DOCUMENT_POSITION_FOLLOWING;
      if (at === screen.current || !stops.some((stop) => stop !== at && at.compareDocumentPosition(stop) & beyond)) {
        event.preventDefault();
        (event.shiftKey ? stops[stops.length - 1] : stops[0])!.focus();
      }
    }
  };

  return (
    <div className="news" role="dialog" aria-modal="true" aria-labelledby="news-title" tabIndex={-1} ref={screen} onKeyDown={keys}>
      <div className="news-bar">
        <button type="button" className="tb" ref={back} onClick={onBack}>
          <svg className="i" viewBox="0 0 16 16" aria-hidden="true"><path d="M10 3L5 8l5 5" /></svg>
          {backLabel} <kbd>Esc</kbd>
        </button>
      </div>
      <div className="news-page">
        <header className="news-head">
          <h1 id="news-title">What’s new</h1>
          <p className="mono">You have version {version}</p>
        </header>
        {entries === 'unreadable' && (
          <p className="news-none" role="alert">Ligpit couldn’t read the list of changes in this copy of the app.</p>
        )}
        {Array.isArray(entries) && entries.length === 0 && (
          <div className="news-entry news-blank">
            <div className="news-margin" aria-hidden="true">
              <span className="news-slot" />
            </div>
            <div className="news-body">
              <h2>Nothing to list yet</h2>
              <p>This copy of Ligpit was built before the first release, so there are no release notes in it.</p>
            </div>
          </div>
        )}
        {Array.isArray(entries) &&
          entries.map((entry, i) => <Entry key={entry.version} entry={entry} first={i === 0} only={entries.length === 1} />)}
      </div>
    </div>
  );
}
