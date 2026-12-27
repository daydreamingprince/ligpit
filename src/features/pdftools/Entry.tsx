// The three ways in, drawn as they would look. The app has the desk and filed ways in; the
// drop drawing remains a picture for the owner, built from the classes 0.2 already uses.
import { useState } from 'react';
import type { PdfCore } from './core';
import { PageImage } from './PageImage';
import { PdfDesk } from './PdfDesk';
import '../intake/firstRun.css';
import './pdftools.css';

export type Way = 'desk' | 'filed' | 'drop';

export function Entry({ core, way }: { core: PdfCore; way: Way }) {
  const [start, setStart] = useState<string[] | null>(null);
  if (start) return <PdfDesk core={core} start={start} onExit={() => setStart(null)} />;
  const page = (paper: string) => <span className="pdf-entry-page"><PageImage core={core} page={{ paper, index: 0, damaged: false }} maxPx={680} /></span>;
  return (
    <div className="win pdf">
      <header className="top"><span className="word">Ligpit</span></header>
      {way === 'desk' && (
        <main className="pdf-entry">
          {page('lease')}
          <div className="pdf-entry-say">
            <p className="sentence">This is a letter from <strong>Larkspur Walk</strong>, for <strong>Important</strong>.</p>
            <div className="acts">
              <button type="button" className="primary large">File it <kbd>Enter</kbd></button>
              <button type="button" className="secondary" onClick={() => setStart(['lease'])}>PDF pages</button>
            </div>
            <p className="hint">Split it, join it, turn or remove pages.</p>
          </div>
        </main>
      )}
      {way === 'filed' && (
        <>
          <header className="preview-head pdf-entry-head">
            <div className="preview-name">
              <h1>2026-11-28_Northlight_power-bill.pdf</h1>
              <p className="mono">Bills/2026</p>
            </div>
            <span className="mono">Page 1 of 5</span>
            <button type="button" className="tb" onClick={() => setStart(['power'])}>PDF pages</button>
            <button type="button" className="tb">Show in folder</button>
            <button type="button" className="tb">Close <kbd>Esc</kbd></button>
          </header>
          <main className="pdf-entry">{page('power')}</main>
        </>
      )}
      {way === 'drop' && (
        <main className="pdf-entry">
          <div className="sheet-card">
            <h1>3 PDFs</h1>
            <ul className="pdf-entry-list mono">
              <li>tenancy-letter.pdf</li>
              <li>power-bill.pdf</li>
              <li>kettle-warranty.pdf</li>
            </ul>
            <p>Add them to your desk as they are, or join them into one new file first. Your originals are not changed.</p>
            <div className="card-acts">
              <button type="button" className="primary large">Add 3 papers</button>
              <button type="button" className="secondary" onClick={() => setStart(['lease', 'power', 'kettle'])}>Join into one</button>
            </div>
          </div>
        </main>
      )}
    </div>
  );
}
