// Development only: the real components against made-up data. Not part of the app build,
// which starts from index.html alone.
import { StrictMode } from 'react';
import { createRoot } from 'react-dom/client';
import App from '../App';
import { SnapScene } from '../features/snap/scenes';
import { DESK_PX } from '../features/desk/Paper';
import { startTextSize } from '../features/shell/textSize';
import { source } from '../features/whatsnew/source';
import { Entry } from '../features/pdftools/Entry';
import { PdfDesk } from '../features/pdftools/PdfDesk';
import { pretendCore } from '../features/pdftools/pretend';
import { drawPaper } from './drawPaper';
import { installFakeCore, type FakeCore } from './fakeCore';
import type { FakePaper } from './papers';
import { PDF_SCENES } from './pdfScenes';
import { SCENES } from './scenes';

const query = new URLSearchParams(location.search);
const scene = SCENES[query.get('scene') ?? ''];
if (scene?.whatsNew) source.load = scene.whatsNew;
const theme = query.get('theme');
if (theme) document.documentElement.dataset.theme = theme;

declare global {
  interface Window {
    ligpitDev?: FakeCore;
  }
}

// The sizes the desk asks for: the paper on the desk, the pile and the empty desk.
const PAGE_SIZES = [DESK_PX, 240, 360];

const root = createRoot(document.getElementById('root')!);

const pdfScene = PDF_SCENES[query.get('scene') ?? ''];

if (pdfScene) {
  // With &size=150 the scene opens at that text size.
  if (query.has('size')) document.documentElement.style.fontSize = `${Number(query.get('size'))}%`;
  const core = pretendCore(pdfScene.core);
  root.render(
    <StrictMode>
      {pdfScene.way ? <Entry core={core} way={pdfScene.way} /> : <PdfDesk core={core} start={pdfScene.start} />}
    </StrictMode>,
  );
} else if (scene) {
  // With &predraw every made-up page is drawn before the desk opens, so that timing runs
  // measure the desk and not the drawing of pretend paper.
  const drawn = new Map<string, Promise<ArrayBuffer>>();
  const pageImage = (paper: FakePaper, maxPx: number) => {
    const key = `${paper.view.id}-${maxPx}`;
    if (!drawn.has(key)) drawn.set(key, drawPaper(paper, maxPx));
    return drawn.get(key)!.then((png) => png.slice(0));
  };
  const before = query.has('predraw')
    ? Promise.all((scene.scenario.inbox ?? []).flatMap((p) => PAGE_SIZES.map((size) => pageImage(p, size))))
    : Promise.resolve();
  void before.then(async () => {
    // With &size=150 the scene opens at that text size.
    const core = installFakeCore({ ...scene.scenario, textSize: Number(query.get('size') ?? 100), pageImage });
    window.ligpitDev = core;
    await startTextSize();
    root.render(
      <StrictMode>
        <App dev devPlace={scene.place} />
        {scene.snap && <SnapScene start={scene.snap} />}
      </StrictMode>,
    );
    // Give the window a moment to start listening.
    setTimeout(() => void scene.after?.(core), 300);
  });
} else {
  document.body.style.overflow = 'auto';
  root.render(
    <main style={{ padding: 32, height: '100vh', overflow: 'auto' }}>
      <h1>Ligpit development states</h1>
      <p>Add &amp;theme=light or &amp;theme=dark to force a theme.</p>
      <ul>
        {Object.entries({ ...SCENES, ...PDF_SCENES }).map(([id, s]) => (
          <li key={id}>
            <a href={`?scene=${id}`}>{id}</a>: {s.title}
          </li>
        ))}
      </ul>
    </main>,
  );
}
