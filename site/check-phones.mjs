// The landing page on phones. Usage: node site/serve.mjs 8793 & node site/check-phones.mjs 8793
import assert from 'node:assert/strict';
import { chromium } from '@playwright/test';

const url = `http://localhost:${process.argv[2] || 8793}/`;
const browser = await chromium.launch({ channel: 'chromium', args: ['--use-angle=metal', '--enable-gpu'] });
const open = async (width, height, init) => {
  const context = await browser.newContext({ viewport: { width, height }, hasTouch: true, isMobile: true });
  if (init) await context.addInitScript(init);
  const page = await context.newPage();
  page.asked = []; page.errors = [];
  page.on('request', r => page.asked.push(r.url()));
  page.on('pageerror', e => page.errors.push(String(e)));
  await page.goto(url, { waitUntil: 'load' });
  return page;
};
const checks = {
  async 'a phone on its side keeps the two buttons on the screen'() {
    const page = await open(844, 390);
    await page.waitForFunction(() => window.__film?.pace());
    for (const id of ['#film-file', '#film-rest']) {
      const box = await page.locator(id).boundingBox();
      assert.ok(box.y + box.height <= 390 && box.height >= 43.5, `${id} ${JSON.stringify(box)}`);
    }
    assert.deepEqual(page.errors, []);
  },
  async 'a finger has 44 px on the links and the small buttons'() {
    const page = await open(390, 844);
    for (const s of ['#sound', '.intro .textlink', '.tries button', '.night .textlink', '.night dd a']) {
      const h = await page.locator(s).first().evaluate(e => e.getBoundingClientRect().height);
      assert.ok(h >= 43.5, `${s} is ${h}`);
    }
  },
  async 'asking to use less data shows the still pictures and never fetches three.js'() {
    const page = await open(390, 844, () => Object.defineProperty(navigator, 'connection', { value: { saveData: true } }));
    assert.equal(await page.evaluate(() => document.documentElement.className), 'still');
    assert.deepEqual(page.asked.filter(u => /three|film\/main/.test(u)), []);
    assert.deepEqual(page.errors, []);
  },
  async 'bars sliding away do not lay the room out again'() {
    const page = await open(390, 844);
    await page.waitForFunction(() => window.__film?.pace());
    await page.evaluate(() => { document.querySelector('.view').style.height = '780px'; dispatchEvent(new Event('resize')); });
    await page.waitForTimeout(400);
    const canvas = () => page.evaluate(() => { const c = document.querySelector('#film-back'); return [c.width, c.height]; });
    const before = await canvas();
    // the window grows as a bar leaves; the view (svh) does not
    await page.evaluate(() => { window.sets = 0; const c = document.querySelector('#film-back'); new MutationObserver(() => window.sets++).observe(c, { attributes: true }); });
    await page.setViewportSize({ width: 390, height: 900 });
    await page.waitForTimeout(400);
    assert.deepEqual(await canvas(), before);
    assert.equal(await page.evaluate(() => window.sets), 0);
  },
  async 'a film script that does not come shows the still desk'() {
    const context = await browser.newContext({ viewport: { width: 390, height: 844 } });
    await context.route('**/film/main.js', r => r.abort());
    const page = await context.newPage();
    await page.goto(url);
    await page.waitForFunction(() => document.documentElement.classList.contains('still'));
  }
};
let failed = 0;
for (const [name, check] of Object.entries(checks)) {
  try { await check(); console.log('ok  ', name); } catch (e) { failed++; console.log('FAIL', name, '-', e.message.split('\n')[0]); }
}
await browser.close();
process.exit(failed ? 1 : 0);
