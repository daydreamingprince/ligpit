// Browser-test entry point: the real screens against the pretend core.
import { StrictMode } from 'react';
import { createRoot } from 'react-dom/client';
import App from '../src/App';
import { drawPaper } from '../src/dev/drawPaper';
import { sampleCodes } from '../src/dev/fakeQr';
import { installFakeCore, type Scenario } from '../src/dev/fakeCore';
import { fake, type FakePaper } from '../src/dev/papers';
import { threeVersions, longVersion } from '../src/dev/whatsNewSamples';
import { startTextSize } from '../src/features/shell/textSize';
import { source } from '../src/features/whatsnew/source';
import type { Setup } from './support';

const setup: Setup = window.__LIGPIT_SETUP__ ?? {};

if (setup.whatsNew === 'three') source.load = async () => threeVersions();
else if (setup.whatsNew === 'long') source.load = async () => longVersion();
else if (setup.whatsNew === 'empty') source.load = async () => [];
else if (setup.whatsNew === 'unreadable') source.load = () => Promise.reject(new Error('made-up bad entry'));

const inbox = setup.inbox?.map((entry) => {
  const paper: FakePaper = fake(entry.id, entry.key, entry.overrides ?? {});
  if (entry.view) paper.view = { ...paper.view, ...entry.view };
  if (entry.suggestion) paper.suggestion = { ...paper.suggestion, ...entry.suggestion };
  return paper;
});

const scenario: Scenario = {
  status: setup.status,
  windowVisible: setup.windowVisible,
  reminders: setup.reminders,
  inbox,
  shelves: setup.shelves,
  mute: setup.mute,
  syncKind: setup.syncKind,
  failures: setup.failures,
  dropped: setup.dropped,
  picked: setup.picked,
  pageCount: setup.pageCount,
  folders: setup.folders,
  nameTaken: setup.nameTaken,
  recent: setup.recent,
  qr: setup.codes ? sampleCodes() : undefined,
  stores: setup.stores,
  documents: setup.documents,
  importDelayMs: setup.importDelayMs,
  pdfSaveDelayMs: setup.pdfSaveDelayMs,
  pdfSaveWarning: setup.pdfSaveWarning,
  textSize: setup.textSize,
  onlyCopy: setup.onlyCopy,
  noTrash: setup.noTrash,
  book: setup.book,
  cancelSave: setup.cancelSave,
  pageImage: (paper, maxPx) => drawPaper(paper, maxPx),
};

const core = installFakeCore(scenario);
window.ligpitDev = core;

void startTextSize().then(() => {
  createRoot(document.getElementById('root')!).render(
    <StrictMode>
      <App dev devPlace={setup.place} />
    </StrictMode>,
  );
});
