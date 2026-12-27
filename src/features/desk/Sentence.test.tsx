import { cleanup, fireEvent, render, screen } from '@testing-library/react';
import { useState } from 'react';
import { afterEach, describe, expect, it, vi } from 'vitest';
import { fake, type FakePaper } from '../../dev/papers';
import { fileNameFor, parseDate, safeName, titleFromFilename } from './format';
import { MESSAGES } from './messages';
import { buildPaper, editsForEngine, type Edits } from './paperModel';
import { Sentence } from './Sentence';

afterEach(cleanup);

function Harness({ paper, onFile = () => {}, onPdfPages }: { paper: FakePaper; onFile?: () => void; onPdfPages?: () => void }) {
  const [edits, setEdits] = useState<Edits>({});
  const model = buildPaper(paper.view, paper.suggestion, edits, false);
  return (
    <Sentence
      paper={model} edits={edits} menuOpen={false} nudge={false} slowRead={false} onPdfPages={onPdfPages}
      onEdit={(patch) => setEdits((now) => ({ ...now, ...patch }))} onRestore={setEdits}
      onShelf={(shelf) => setEdits((now) => ({ ...now, shelf }))} onMenu={() => {}} onByHand={() => {}} onFile={onFile} onDone={() => {}}
    />
  );
}

const sentence = () => document.querySelector('.sentence')!.textContent!.trim();
const type = (name: string | RegExp, value: string) => {
  const box = screen.getByRole('textbox', { name });
  fireEvent.focus(box);
  box.textContent = value;
  fireEvent.input(box);
  return box;
};

describe('Sentence', () => {
  it('is whole messages with the words in named slots', () => {
    render(<Harness paper={fake(1, 'warranty')} />);
    expect(sentence()).toBe('This is a warranty for the hedge trimmer from Harbourside, bought 4 Mar 2026. Put it in Warranties. Cover ends on 4 Mar 2028.');
    for (const key of Object.values(MESSAGES)) expect(key).not.toMatch(/\ba \{|\ban \{/);
  });

  it('does not point to other papers while none of them is ready', () => {
    const p = fake(1, 'reading');
    render(
      <Sentence
        paper={buildPaper(p.view, p.suggestion, {}, false)} edits={{}} menuOpen={false} nudge={false} slowRead={false} alone
        onEdit={() => {}} onRestore={() => {}} onShelf={() => {}} onMenu={() => {}} onByHand={() => {}} onFile={() => {}} onDone={() => {}}
      />,
    );
    expect(sentence()).toBe('Still reading this one. You can wait, or fill it in by hand.');
  });

  it('updates "Saved as" as a word is edited, and Esc restores it', () => {
    render(<Harness paper={fake(1, 'warranty')} />);
    const box = type('Item', 'leaf blower');
    expect(screen.getByText('2026-03-04_Harbourside_leaf-blower-warranty.pdf')).toBeInTheDocument();
    fireEvent.keyDown(box, { key: 'Escape' });
    fireEvent.blur(box);
    expect(screen.getByText('2026-03-04_Harbourside_hedge-trimmer-warranty.pdf')).toBeInTheDocument();
  });

  it('flags a doubtful date in place and can swap the readings', () => {
    render(<Harness paper={fake(1, 'doubtful')} />);
    expect(screen.getByRole('textbox', { name: 'Date, please check' })).toHaveClass('doubt');
    fireEvent.click(screen.getByRole('button', { name: 'Use 3 Apr 2026 instead' }));
    expect(screen.getByRole('textbox', { name: 'Date' })).toHaveTextContent('3 Apr 2026');
  });

  it.each([
    ['Date', 'Date, please check'],
    ['Date to remember', 'Date to remember, please check'],
  ])('keeps an unreadable %s in its slot, marked, and will not file it', (name, marked) => {
    render(<Harness paper={fake(1, 'warranty')} />);
    fireEvent.blur(type(name, '31 Feb 2026'));
    const box = screen.getByRole('textbox', { name: marked });
    expect(box).toHaveTextContent('31 Feb 2026');
    expect(box).toHaveClass('doubt');
    expect(screen.getByText(/can’t read that date/)).toBeInTheDocument();
    expect(screen.getByRole('button', { name: /File it/ })).toHaveAttribute('aria-disabled', 'true');
    expect(document.querySelector('.hint')).toHaveTextContent('Change the date, or press Esc to put the old one back.');
  });

  it('brings the old date back with Esc, and accepts a readable one', () => {
    render(<Harness paper={fake(1, 'warranty')} />);
    fireEvent.blur(type('Date', '31 Feb 2026'));
    const box = screen.getByRole('textbox', { name: 'Date, please check' });
    fireEvent.focus(box);
    fireEvent.keyDown(box, { key: 'Escape' });
    fireEvent.blur(box);
    expect(screen.getByRole('textbox', { name: 'Date' })).toHaveTextContent('4 Mar 2026');
    fireEvent.blur(type('Date', '30 Feb 2026'));
    fireEvent.blur(type('Date, please check', '28 Feb 2026'));
    expect(screen.getByRole('button', { name: /File it/ })).toHaveAttribute('aria-disabled', 'false');
  });

  it('shows the placeholder again when a word is emptied, even if the browser leaves a line break', () => {
    render(<Harness paper={fake(1, 'warranty')} />);
    const box = screen.getByRole('textbox', { name: 'Store or issuer' });
    fireEvent.focus(box);
    box.innerHTML = '<br>';
    fireEvent.input(box);
    fireEvent.blur(box);
    expect(box.childNodes).toHaveLength(0);
    expect(box).toHaveAttribute('data-placeholder', 'who from?');
  });

  it.each([
    ['warranty', 'Cover ends on 4 Mar 2028.'],
    ['bill', 'Pay by 29 Dec 2026.'],
    ['idcard', 'It runs out on 17 Jan 2027.'],
  ])('says what is true about the %s date, and promises no reminder', (key, words) => {
    render(<Harness paper={fake(1, key)} />);
    expect(sentence()).toContain(words);
    expect(sentence()).not.toMatch(/remind/i);
  });

  it('promises no reminder in any sentence it can write', () => {
    for (const words of Object.values(MESSAGES)) expect(words).not.toMatch(/remind me|we.ll remind|reminder/i);
    expect(MESSAGES['filed.remind']).toBe('Date to remember: {remind}.');
  });

  it('shows placeholders, and keeps the chip and File it honest without a drawer', () => {
    render(<Harness paper={fake(1, 'missing', { shelf: undefined })} />);
    expect(screen.getByRole('textbox', { name: 'Item, which item?' })).toHaveAttribute('data-placeholder', 'which item?');
    expect(screen.getByRole('button', { name: 'which drawer? Drawer not chosen' })).toHaveTextContent('which drawer?');
    expect(screen.getByRole('button', { name: /File it/ })).toHaveAttribute('aria-disabled', 'true');
  });

  it.each([
    ['noText', 'No words were found on this one.'],
    ['locked', 'This PDF needs its password. You can still file it.'],
    ['unreadable', 'Couldn’t read this page. Try a clearer photo or enter the details by hand.'],
    ['unsupported', 'Ligpit can’t read this type of file.'],
  ])('says %s in ordinary words with no alarm', (key, words) => {
    render(<Harness paper={fake(1, key)} />);
    expect(document.body).toHaveTextContent(words);
    expect(screen.queryByRole('alert')).toBeNull();
  });

  it('says a PDF could not be read as a PDF, with no photo advice', () => {
    render(<Harness paper={fake(1, 'unreadable', { ext: 'pdf' })} />);
    expect(sentence()).toContain('Ligpit couldn’t read this PDF.');
    expect(document.body).toHaveTextContent('Couldn’t read this PDF. You can enter the details by hand.');
    expect(document.body).not.toHaveTextContent(/clearer photo/);
  });

  it('keeps the editable name clean when the saved filename has a suffix', () => {
    const p = fake(1, 'locked');
    p.suggestion = {
      ...p.suggestion,
      filename: '2026-12-02_statement-november (2).pdf',
      baseFilename: '2026-12-02_statement-november.pdf',
    };
    render(<Harness paper={p} />);
    expect(screen.getByRole('textbox', { name: 'Name' })).toHaveTextContent(/^statement-november$/);
    expect(document.querySelector('[data-filename]')).toHaveTextContent('2026-12-02_statement-november (2).pdf');
  });

  it('ignores the second click of a double click', () => {
    const onFile = vi.fn();
    render(<Harness paper={fake(1, 'warranty')} onFile={onFile} />);
    const button = screen.getByRole('button', { name: /File it/ });
    fireEvent.click(button, { detail: 1 });
    fireEvent.click(button, { detail: 2 });
    expect(onFile).toHaveBeenCalledOnce();
  });

  it('asks for no amount yet', () => {
    render(<Harness paper={fake(1, 'receipt')} />);
    expect(sentence()).not.toMatch(/amount|\$/i);
  });

  it('offers PDF pages with its hint, keeping the drawer hint first', () => {
    const onPdfPages = vi.fn();
    render(<Harness paper={fake(1, 'warranty')} onPdfPages={onPdfPages} />);
    fireEvent.click(screen.getByRole('button', { name: 'PDF pages' }));
    expect(onPdfPages).toHaveBeenCalledOnce();
    expect(document.querySelector('.hint')).toHaveTextContent('Split it, join it, turn or remove pages.');
    cleanup();

    render(<Harness paper={fake(1, 'missing', { shelf: undefined, ext: 'pdf' })} onPdfPages={onPdfPages} />);
    expect(screen.getByRole('button', { name: 'PDF pages' })).toBeInTheDocument();
    expect(document.querySelector('.hint')).toHaveTextContent('Press 1 to 6 to choose a drawer.');
  });

  it('keeps the usual hint and no PDF pages button when not asked', () => {
    render(<Harness paper={fake(1, 'warranty')} />);
    expect(screen.queryByRole('button', { name: 'PDF pages' })).toBeNull();
    expect(document.querySelector('.hint')).toHaveTextContent('Underlined words can be changed.');
  });
});

describe('a paper that cannot be read yet', () => {
  it('never shows the reader’s own reason', () => {
    const paper = fake(1, 'waiting');
    paper.view = { ...paper.view, ocrDetail: 'index is not available' };
    render(<Harness paper={paper} />);
    expect(document.body).not.toHaveTextContent('index is not available');
  });
});

describe('what goes to the engine', () => {
  it('is the drawer and only what was changed', () => {
    const paper = fake(1, 'warranty');
    expect(editsForEngine(buildPaper(paper.view, paper.suggestion, {}, false), {})).toEqual({ shelf: 'Warranties' });
    const edits = { store: 'Quay Lane' };
    expect(editsForEngine(buildPaper(paper.view, paper.suggestion, edits, false), edits)).toEqual({ shelf: 'Warranties', store: 'Quay Lane' });
  });

  it('does not send a past suggestion date when the person left the reminder alone', () => {
    const paper = fake(1, 'warranty');
    paper.suggestion.reminder!.isPast = true;
    expect(editsForEngine(buildPaper(paper.view, paper.suggestion, {}, false), {})).toEqual({ shelf: 'Warranties' });
    const edits = { remind: '' };
    expect(editsForEngine(buildPaper(paper.view, paper.suggestion, edits, false), edits)).toEqual({ shelf: 'Warranties', dueDate: '' });
  });

  it('sends the file name when the person named the paper', () => {
    const paper = fake(1, 'noText');
    const edits = { name: 'Garden wall', shelf: 'Important' as const };
    expect(editsForEngine(buildPaper(paper.view, paper.suggestion, edits, false), edits).filename).toBe('2026-12-12_Garden-wall.jpg');
  });
});

describe('dates and names', () => {
  it('reads only unambiguous dates', () => {
    expect(parseDate('4 Mar 2026')).toBe('2026-03-04');
    expect(parseDate('March 4, 2026')).toBe('2026-03-04');
    expect(parseDate('31 Feb 2026')).toBeNull();
    expect(parseDate('03/04/2026')).toBeNull();
  });

  it('matches the engine’s naming', () => {
    expect(fileNameFor('2026-12-18', 'Fennel & Rye', 'Groceries', 'receipt', 'jpg')).toBe('2026-12-18_Fennel-and-Rye_groceries-receipt.jpg');
    expect(titleFromFilename('2026-03-14_Acme-Hardware_claw-hammer-receipt.png')).toBe('Claw hammer receipt, Acme Hardware');
    expect(titleFromFilename('2026-12-18_groceries-receipt.jpg')).toBe('Groceries receipt');
  });

  it('keeps a camera, scanner or arbitrary name as it is without its extension', () => {
    expect(titleFromFilename('IMG_4801.jpg')).toBe('IMG_4801');
    expect(titleFromFilename('statement-november.pdf')).toBe('statement november');
    expect(titleFromFilename('scan-2026-12-01.pdf')).toBe('scan-2026-12-01');
    expect(titleFromFilename('scan 7.pdf')).toBe('scan 7');
    expect(titleFromFilename('PXL_20261212_101112.png')).toBe('PXL_20261212_101112');
    expect(titleFromFilename('Screenshot 2026-12-01 at 10.11.12.png')).toBe('Screenshot 2026-12-01 at 10.11.12');
  });

  it('hides direction marks and line breaks in shown names', () => {
    expect(safeName('Bill\u202e 12:05\nחשבון.pdf')).toBe('Bill 12:05 חשבון.pdf');
    const shown = titleFromFilename('2026-03-14_Acme\u202e\n_receipt.pdf');
    expect(shown).not.toMatch(/[\u202e\n]/);
    expect(fileNameFor('2026-12-18', 'Fennel\u202e & Rye', 'Groceries', 'receipt', 'jpg')).not.toContain('\u202e');
  });
});

describe('why File it is off', () => {
  it('is read with the button', () => {
    render(<Harness paper={fake(1, 'unknown')} />);
    const button = screen.getByRole('button', { name: /File it/ });
    expect(button).toHaveAttribute('aria-disabled', 'true');
    expect(button).toHaveAccessibleDescription(/choose a drawer/);
  });
});
