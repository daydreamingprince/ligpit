// The end of the landing page: the drawers, the desk's front edge and the note on it.
// Usage: node site/serve.mjs 8793 & node site/check-foot.mjs 8793   (SHOTS=<folder> also saves pictures)
import assert from 'node:assert/strict';
import { mkdirSync } from 'node:fs';
import { chromium } from '@playwright/test';

const url = `http://localhost:${process.argv[2] || 8793}/`;
const shots = process.env.SHOTS;
if (shots) mkdirSync(shots, { recursive: true });
const browser = await chromium.launch({ channel: 'chromium', args: ['--use-angle=metal', '--enable-gpu'] });
const open = async (width, height, scheme = 'light') => {
  const context = await browser.newContext({ viewport: { width, height }, colorScheme: scheme, ...(width < 600 && { hasTouch: true, isMobile: true }) });
  const page = await context.newPage();
  page.errors = [];
  page.on('pageerror', e => page.errors.push(String(e)));
  await page.goto(url, { waitUntil: 'load' });
  return page;
};
/* a picture or a measure of a page still moving shows things that are never seen at rest */
const still = page => page.waitForFunction(() => {
  const w = window;
  if (w.lastY !== scrollY || w.__film?.pace()?.moving) { w.lastY = scrollY; w.since = performance.now(); return false; }
  return performance.now() - w.since > 500;
}, null, { polling: 50 });
const toEnd = async page => {
  await page.waitForFunction(() => window.__film?.pace());
  await page.evaluate(() => scrollTo({ top: document.documentElement.scrollHeight, behavior: 'instant' }));
  await still(page);
};
/* the cabinet and the six drawer fronts on screen, by the page's own camera */
const measure = page => page.evaluate(() => {
  const { camera } = __film.world(), { drawers } = __film.probe();
  const view = document.querySelector('#film-back'), W = document.querySelector('.view').clientWidth, H = document.querySelector('.view').clientHeight;
  const at = (x, y, z) => { const p = camera.position.clone().set(x, y, z).project(camera); return [(p.x + 1) / 2 * W, (1 - p.y) / 2 * H]; };
  const around = pts => ({ left: Math.min(...pts.map(p => p[0])), right: Math.max(...pts.map(p => p[0])), top: Math.min(...pts.map(p => p[1])), bottom: Math.max(...pts.map(p => p[1])) });
  /* a front with its label and handle */
  const labels = drawers.map(d => around([-1, 1].flatMap(a => [-1, 1].map(b => at(d.home[0] + a * (d.W - .05) / 2, d.home[1] + b * (d.H - .03) / 2, d.home[2] + d.D / 2 + .03)))));
  /* the case they sit in, which stands a little past them */
  const xs = drawers.map(d => d.home[0]), ys = drawers.map(d => d.home[1]), zs = drawers.map(d => d.home[2]);
  const cabinet = around([Math.min(...xs) - .48, Math.max(...xs) + .48].flatMap(x => [Math.min(...ys) - .345, Math.max(...ys) + .35].flatMap(y => [Math.min(...zs) - .39, Math.max(...zs) + .35].map(z => at(x, y, z)))));
  return { W, H, edge: document.querySelector('.foot').getBoundingClientRect().top, foot: document.querySelector('.foot').offsetHeight, labels, cabinet, film: !!view };
});

const SIZES = [[1454, 700], [1408, 735], [1280, 720], [1366, 650], [1440, 900], [1920, 1080], [2560, 1300], [1024, 768], [390, 844], [820, 1180], [600, 960], [800, 600], [844, 390]];
const checks = {};
for (const [width, height] of SIZES) {
  checks[`at ${width} by ${height} the desk's edge cuts no drawer`] = async () => {
    const page = await open(width, height);
    await toEnd(page);
    const m = await measure(page);
    if (shots) await page.screenshot({ path: `${shots}/end-${width}x${height}.png` });
    const cut = m.labels.filter(l => m.edge > l.top + 1 && m.edge < l.bottom - 1 && l.bottom > 0);
    assert.equal(cut.length, 0, `the edge at ${Math.round(m.edge)} cuts ${cut.length} drawers, the first from ${Math.round(cut[0]?.top)} to ${Math.round(cut[0]?.bottom)}`);
    if (width >= 1000) {
      const c = m.cabinet, seen = JSON.stringify(Object.fromEntries(Object.entries(c).map(([k, v]) => [k, Math.round(v)])));
      assert.ok(c.left >= 0 && c.right <= m.W && c.top >= 0 && c.bottom <= m.edge, `the whole cabinet is not above the edge at ${Math.round(m.edge)}: ${seen}`);
      assert.ok((c.right - c.left) / m.labels.length >= 96, `the drawers are too small to read: ${seen}`);
    }
    assert.deepEqual(page.errors, []);
  };
}
for (const [width, height] of [[760, 900], [1454, 700], [1920, 1080], [2560, 1300], [3440, 1440]]) {
  for (const text of [16, 32]) {
    checks[`at ${width} wide with ${text} px text the stamp leaves the words alone`] = async () => {
      const page = await open(width, height);
      const cdp = await page.context().newCDPSession(page);
      await cdp.send('Page.enable');
      await cdp.send('Page.setFontSizes', { fontSizes: { standard: text } });
      await page.locator('#stamper').scrollIntoViewIfNeeded();
      await page.locator('#stamper').evaluate(b => b.click());
      await page.waitForTimeout(700);
      const r = await page.evaluate(() => {
        const note = document.querySelector('.made'), range = document.createRange();
        range.selectNodeContents(note.firstChild);
        const words = [...range.getClientRects()], ink = note.querySelector('.ink').getBoundingClientRect(), paper = note.getBoundingClientRect();
        /* how far the two boxes run into each other, on the narrower side */
        const into = Math.max(0, ...words.map(w => Math.min(Math.min(w.right, ink.right) - Math.max(w.left, ink.left), Math.min(w.bottom, ink.bottom) - Math.max(w.top, ink.top))));
        return { into, size: parseFloat(getComputedStyle(note).fontSize), stamped: note.querySelector('.ink').textContent, over: ink.right - paper.right, page: document.documentElement.scrollWidth - document.documentElement.clientWidth };
      });
      assert.equal(r.stamped, 'Salamat');
      assert.ok(r.into < 1, `the stamp covers ${r.into.toFixed(1)} px of the words (${r.size} px type)`);
      assert.ok(r.over < 3, `the stamp runs ${r.over.toFixed(1)} px off its paper`);
      assert.ok(r.page <= 0, `the page is ${r.page} px wider than the window`);
    };
  }
}
/* A fast scroll can show the footer before its ground is painted, and what the browser draws then is the
   flat colour of the board under it. So the board has none: the room stays in view for that moment. With
   the ground taken away, which stands in for it not being painted, no flat block may be left. */
for (const scheme of ['light', 'dark']) {
  checks[`a footer not painted yet is never a flat block (${scheme})`] = async () => {
    const page = await open(1408, 735, scheme);
    await toEnd(page);
    await page.locator('.foot>.ground').evaluate(e => { e.style.visibility = 'hidden'; });
    await page.waitForTimeout(300);
    const top = await page.locator('.foot').evaluate(e => e.getBoundingClientRect().top);
    const png = await page.screenshot({ clip: { x: 0, y: top, width: 1408, height: 735 - top } });
    if (shots) await page.screenshot({ path: `${shots}/unpainted-${scheme}.png` });
    const colours = await page.evaluate(async b64 => {
      const img = await createImageBitmap(new Blob([Uint8Array.from(atob(b64), c => c.charCodeAt(0))], { type: 'image/png' }));
      const g = new OffscreenCanvas(img.width, img.height).getContext('2d');
      g.drawImage(img, 0, 0);
      const seen = new Set();
      for (let x = 40; x < img.width; x += 110) for (let y = 30; y < img.height; y += 70) seen.add(String(g.getImageData(x, y, 1, 1).data.slice(0, 3)));
      return seen.size;
    }, png.toString('base64'));
    assert.ok(colours > 8, `a flat block stands where the footer will be (${colours} colours)`);
  };
}
checks['a trackpad cannot bounce past the end of the desk'] = async () => {
  const page = await open(1408, 735);
  await page.waitForFunction(() => window.__film?.pace());
  assert.equal(await page.evaluate(() => getComputedStyle(document.documentElement).overscrollBehaviorY), 'none');
  await page.mouse.move(700, 400);
  await page.mouse.wheel(0, 120);
  await page.waitForFunction(() => scrollY > 50);
};

let failed = 0;
const only = process.env.ONLY;
for (const [name, check] of Object.entries(checks)) {
  if (only && !name.includes(only)) continue;
  try { await check(); console.log('ok  ', name); } catch (e) { failed++; console.log('FAIL', name, '-', e.message.split('\n')[0]); }
  for (const c of browser.contexts()) await c.close();
}
await browser.close();
process.exit(failed ? 1 : 0);
