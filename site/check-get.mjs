// Checks for the "Get Ligpit" page. Run:  node --test site/check-get.mjs   (after npm ci)
import { test, before, after } from 'node:test';
import assert from 'node:assert/strict';
import { spawn } from 'node:child_process';
import { readFile } from 'node:fs/promises';
import { fileURLToPath } from 'node:url';
import { chromium } from '@playwright/test';

const at = p => fileURLToPath(new URL(p, import.meta.url));
const html = await readFile(at('./public/get/index.html'), 'utf8');
const releases = 'https://github.com/daydreamingprince/ligpit/releases';
const UA = {
  mac: 'Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/605.1.15 (KHTML, like Gecko) Version/18.0 Safari/605.1.15',
  windows: 'Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/140.0 Safari/537.36',
  phone: 'Mozilla/5.0 (iPhone; CPU iPhone OS 18_0 like Mac OS X) AppleWebKit/605.1.15 (KHTML, like Gecko) Mobile/15E148',
};
let server, base, browser;

before(async () => {
  server = spawn(process.execPath, [at('./serve.mjs'), String(20000 + process.pid % 20000)], { stdio: ['ignore', 'pipe', 'inherit'] });
  base = await new Promise(done => server.stdout.once('data', d => done(String(d).trim().replace(/\/$/, ''))));
  browser = await chromium.launch();
});
after(async () => { await browser?.close(); server?.kill(); });

/* opens the page; `release` serves it with the switch turned the other way */
async function open({ release, ...options } = {}) {
  const context = await browser.newContext({ userAgent: UA.mac, ...options });
  const page = await context.newPage();
  const seen = { requests: [], errors: [], bytes: 0 };
  page.on('request', r => seen.requests.push(r.url()));
  page.on('console', m => m.type() === 'error' && seen.errors.push(m.text()));
  page.on('pageerror', e => seen.errors.push(e.message));
  page.on('response', async r => { if (!r.url().includes('/fonts/')) seen.bytes += (await r.body().catch(() => Buffer.alloc(0))).length; });
  if (release) await page.route(`${base}/get/`, async route => {
    const response = await route.fetch();
    await route.fulfill({ response, body: (await response.text()).replace(/data-release="\w+"/, `data-release="${release}"`) });
  });
  await page.goto(`${base}/get/`, { waitUntil: 'networkidle' });
  return { page, context, seen };
}
const shown = page => page.evaluate(() => ['mac', 'windows'].filter(id => document.getElementById(id).getClientRects().length));
const visibleText = page => page.evaluate(() => document.body.innerText.replace(/\s+/g, ' '));

test('one switch, set to out', () => {
  assert.equal([...html.matchAll(/data-release="/g)].length, 1);
  assert.match(html, /<html[^>]* data-release="out"/);
});

test('a page turned to "out" has its sizes filled in', () => {
  if (/<html[^>]* data-release="out"/.test(html)) assert.doesNotMatch(html, /SIZE NOT FILLED/);
});

test('once the page is "out", nothing else says there is no release', async () => {
  if (!/<html[^>]* data-release="out"/.test(html)) return;
  for (const file of ['../SECURITY.md', '../README.md', '../docs/install.md', './public/index.html', './public/help/index.html'])
    assert.doesNotMatch(await readFile(at(file), 'utf8'), /no releases yet|nothing to download|not out yet|not released/i, file);
});

test('plain words, no inline style or script, under 150 KB with no outside request', async () => {
  const { context, seen } = await open();
  await context.close();
  assert.doesNotMatch(html.replace(/<[^>]+>/g, ' '), /\b(calm|gentle|cozy|delightful|effortless|seamless|thoughtful|crafted|journey|elevate|peace of mind)/i);
  assert.doesNotMatch(html, /\sstyle=|<style|<script(?![^>]*\ssrc=)|\son\w+=/);
  assert.deepEqual(seen.errors, []);
  assert.deepEqual(seen.requests.filter(u => !u.startsWith(base)), []);
  assert.ok(seen.bytes > 0 && seen.bytes < 150 * 1024, `page is ${seen.bytes} bytes`);
});

test('keeps every caution from the install guide', async () => {
  const { page, context } = await open({ javaScriptEnabled: false });
  await page.evaluate(() => document.querySelectorAll('details').forEach(d => d.open = true));
  const text = await visibleText(page);
  for (const needed of [
    /only download Ligpit from .{0,30}official Releases page/i, /do not turn off Gatekeeper/i, /from anywhere/i,
    /do not turn off SmartScreen, Smart App Control, Microsoft Defender/i, /no way to let one app through/i,
    /Move to Trash/, /Open Anyway/, /Run anyway/, /User Account Control/, /click No/i, /company.{0,60}block/i,
    /has not been tried by hand/i, /Intel Macs/, /WebView2/, /macOS 13 or later/,
    /shasum -a 256 Ligpit_0\.1\.0_aarch64\.dmg/, /Get-FileHash \.\\Ligpit_0\.1\.0_x64-setup\.exe -Algorithm SHA256/,
    /do not open the file/i, /do not attach any real papers/i, /\.ligpit/,
    /Application Support\/app\.ligpit\.desktop/, /%APPDATA%\\app\.ligpit\.desktop/,
  ]) assert.match(text, needed);
  await context.close();
});

test('with JavaScript off both systems can be read', async () => {
  const { page, context } = await open({ javaScriptEnabled: false });
  assert.deepEqual(await shown(page), ['mac', 'windows']);
  await context.close();
});

test('shows your own system first, the other one click away', async () => {
  for (const [ua, mine, other] of [['mac', 'mac', 'windows'], ['windows', 'windows', 'mac']]) {
    const { page, context } = await open({ userAgent: UA[ua] });
    assert.deepEqual(await shown(page), [mine]);
    await page.locator(`.pick a[href="#${other}"]`).focus();
    await page.keyboard.press('Enter');
    assert.deepEqual(await shown(page), [other]);
    assert.equal(await page.locator(`.pick a[href="#${other}"]`).getAttribute('aria-current'), 'true');
    await context.close();
  }
  const { page, context } = await open({ userAgent: UA.phone });
  assert.deepEqual(await shown(page), ['mac', 'windows']);
  await context.close();
});

test('not out: no download link. Out: both downloads from the official page', async () => {
  const downloads = page => page.evaluate(() => [...document.querySelectorAll('a[href*="/releases/download/"]')].filter(a => a.getClientRects().length).map(a => a.href));
  const soon = await open({ javaScriptEnabled: false, release: 'soon' });
  assert.deepEqual(await downloads(soon.page), []);
  assert.match(await visibleText(soon.page), /nothing to download yet/i);
  assert.doesNotMatch(await visibleText(soon.page), /SIZE NOT FILLED/);
  await soon.context.close();
  const out = await open({ javaScriptEnabled: false, release: 'out' });
  const links = await downloads(out.page);
  for (const name of ['Ligpit_0.1.0_aarch64.dmg', 'Ligpit_0.1.0_x64-setup.exe', 'SHA256SUMS.txt'])
    assert.ok(links.includes(`${releases}/download/v0.1.0/${name}`), name);
  assert.doesNotMatch(await visibleText(out.page), /nothing to download yet/i);
  await out.context.close();
});

test('headings in order and every drawing described', async () => {
  const { page, context } = await open({ javaScriptEnabled: false });
  const levels = await page.$$eval('h1,h2,h3,h4', hs => hs.map(h => +h.tagName[1]));
  assert.equal(levels.filter(l => l === 1).length, 1);
  levels.reduce((last, l) => (assert.ok(l <= last + 1, `h${l} after h${last}`), l));
  const drawings = await page.$$eval('[role="img"]', d => d.map(x => x.getAttribute('aria-label') || ''));
  assert.ok(drawings.length >= 12);
  drawings.forEach(label => assert.ok(label.length > 30, label));
  await context.close();
});

for (const width of [360, 390, 768, 1200, 1680]) test(`nothing runs off a ${width} wide screen, at normal and double text`, async () => {
  const { page, context } = await open({ viewport: { width, height: 900 }, javaScriptEnabled: true, bypassCSP: true, userAgent: UA.phone });
  await page.evaluate(() => document.querySelectorAll('details').forEach(d => d.open = true));
  for (const size of ['100%', '200%']) {
    await page.evaluate(s => document.documentElement.style.fontSize = s, size);
    const wide = await page.evaluate(() => [...document.querySelectorAll('body *:not(.sr)')]
      .filter(e => !e.closest('pre,svg') && e.getClientRects().length && (e.getBoundingClientRect().right > innerWidth + 1 || e.getBoundingClientRect().left < -1))
      .map(e => `${e.tagName}.${e.className}`).slice(0, 5));
    assert.deepEqual(wide, [], `${width} at ${size}`);
    assert.ok(await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth), `scrolls sideways at ${size}`);
  }
  await context.close();
});

for (const colorScheme of ['light', 'dark']) for (const release of ['soon', 'out']) test(`text contrast is at least 4.5 to 1 (${colorScheme}, ${release})`, async () => {
  const { page, context } = await open({ colorScheme, release, userAgent: UA.phone });
  await page.evaluate(() => document.querySelectorAll('details').forEach(d => d.open = true));
  const poor = await page.evaluate(() => {
    const canvas = document.createElement('canvas').getContext('2d', { willReadFrequently: true });
    const rgb = c => { canvas.clearRect(0, 0, 1, 1); canvas.fillStyle = c; canvas.fillRect(0, 0, 1, 1); return [...canvas.getImageData(0, 0, 1, 1).data]; };
    const light = ([r, g, b]) => [r, g, b].map(v => (v /= 255, v <= .04045 ? v / 12.92 : ((v + .055) / 1.055) ** 2.4)).reduce((s, v, i) => s + v * [.2126, .7152, .0722][i], 0);
    const behind = e => { for (; e; e = e.parentElement) { const c = rgb(getComputedStyle(e).backgroundColor); if (c[3] > 250) return c; } return rgb(getComputedStyle(document.body).backgroundColor); };
    return [...document.querySelectorAll('body *')].filter(e => e.getClientRects().length && !e.closest('.sr,svg') && [...e.childNodes].some(n => n.nodeType === 3 && n.textContent.trim())).flatMap(e => {
      const [a, b] = [light(rgb(getComputedStyle(e).color)), light(behind(e))];
      const ratio = (Math.max(a, b) + .05) / (Math.min(a, b) + .05);
      return ratio < 4.5 ? [`${ratio.toFixed(2)} ${e.tagName}.${e.className} ${e.textContent.trim().slice(0, 30)}`] : [];
    });
  });
  assert.deepEqual(poor, []);
  await context.close();
});

for (const system of ['mac', 'windows']) test(`prints on one or two sheets (${system})`, async () => {
  for (const release of ['soon', 'out']) {
    const { page, context } = await open({ userAgent: UA[system], release });
    for (const format of ['A4', 'Letter']) {
      const pdf = (await page.pdf({ format, printBackground: false })).toString('latin1');
      const sheets = [...pdf.matchAll(/\/Type\s*\/Page\b/g)].length;
      assert.ok(sheets >= 1 && sheets <= 2, `${release} ${format}: ${sheets} sheets`);
    }
    await context.close();
  }
});
