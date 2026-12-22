// Renders everything in docs/design/logo2 again:  npm run render
// The .icns step uses iconutil, which ships with macOS, and is skipped elsewhere.
// Renders on the GPU through headless Chromium.
import { execFileSync } from 'node:child_process';
import { mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { open, png, here } from './browser.mjs';
import { writeFlat, tileSvg, word } from './flat.mjs';
import { writePages } from './pages.mjs';

const root = join(here, '..');
for (const d of ['icons', 'flat', 'web', 'header']) mkdirSync(join(root, d), { recursive: true });
writeFlat();

const { page, close } = await open();
const render = (expr, size, opts) => page.evaluate(([e, s, o]) => window.render(eval(e), s, o), [expr, size, opts]);
// A macOS .icns carries its own shape and drop shadow. The outline has to be exactly Apple's 824 px rounded
// square: macOS 26 and later shrink anything else onto a grey plate.
const shadowed = (url, size) => page.evaluate(async ([url, size]) => {
  const i = new Image(); i.src = url; await i.decode();
  const c = document.createElement('canvas'); c.width = c.height = size; const g = c.getContext('2d');
  const cut = document.createElement('canvas'); cut.width = cut.height = size; const k = cut.getContext('2d');
  k.drawImage(i, 0, 0); k.globalCompositeOperation = 'destination-in';
  const u = size / 1024, x = 100 * u, s = 824 * u, r = s * 0.2237, a = r * 1.28, e = r * 0.28, X = x + s;
  k.beginPath(); k.moveTo(x + a, x); k.lineTo(X - a, x); k.bezierCurveTo(X - e, x, X, x + e, X, x + a); k.lineTo(X, X - a);
  k.bezierCurveTo(X, X - e, X - e, X, X - a, X); k.lineTo(x + a, X); k.bezierCurveTo(x + e, X, x, X - e, x, X - a); k.lineTo(x, x + a);
  k.bezierCurveTo(x, x + e, x + e, x, x + a, x); k.fill();
  Object.assign(g, { shadowColor: 'rgba(45,25,8,0.34)', shadowBlur: size * 0.028, shadowOffsetY: size * 0.012 });
  g.drawImage(cut, 0, 0); return c.toDataURL();
}, [url, size]);
const raster = (text, w, h = w) => page.evaluate(async ([text, w, h]) => {
  const i = new Image(); i.src = 'data:image/svg+xml;charset=utf-8,' + encodeURIComponent(text); await i.decode();
  const c = document.createElement('canvas'); c.width = w; c.height = h; c.getContext('2d').drawImage(i, 0, 0, w, h); return c.toDataURL();
}, [text, w, h]);
const save = (file, url) => writeFileSync(join(root, file), png(url));

const SAMPLES = { samples: 192 };
// macOS: rendered from 64 px up, drawn by hand below that
for (const n of [1024, 512, 256, 128, 64]) save(`icons/macos-${n}.png`, await shadowed(await render('S.fold()', n, SAMPLES), n));
for (const n of [32, 24, 20, 16]) save(`icons/macos-${n}.png`, await raster(tileSvg(n, false), n));
// Windows: rendered from 48 px up, drawn by hand below that
const WIN_3D = [1024, 512, 256, 128, 96, 80, 72, 64, 60, 48], WIN_FLAT = [40, 36, 32, 30, 24, 20, 16];
for (const n of WIN_3D) save(`icons/windows-${n}.png`, await render("S.fold({shape:'win'})", n, SAMPLES));
for (const n of WIN_FLAT) save(`icons/windows-${n}.png`, await raster(tileSvg(n, true), n));
// the board run off the canvas, for systems that cut their own mask
save('web/apple-touch-icon.png', await render("S.fold({shape:'bleed'})", 180, SAMPLES));
writeFileSync(join(root, 'web/favicon.svg'), tileSvg(32, true));

// README header: the rendered icon and the wordmark, 840 px wide, twice the size it is shown
const icon = readFileSync(join(root, 'icons/macos-512.png')).toString('base64');
for (const [suffix, ink] of [['light', '#1F1C18'], ['dark', '#EFECE6']]) {
  const k = 0.17, text = word(ink, 0), first = 82, W = Math.round(300 + (text.end - first) * k + 36), H = 300;
  const head = `<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 ${W} ${H}" width="${W}" height="${H}"><image href="data:image/png;base64,${icon}" x="0" y="0" width="300" height="300"/><g transform="translate(${314 - first * k} ${150 + 698 * k / 2}) scale(${k})">${text.body}</g></svg>`;
  save(`header/readme-header-${suffix}.png`, await raster(head, 840, Math.round(840 * H / W)));
}

await close();

const tmp = mkdtempSync(join(tmpdir(), 'ligpit-icns-'));

// Windows .ico: a small header, then each size stored as the PNG it already is
const ICO = [16, 20, 24, 30, 32, 36, 40, 48, 60, 64, 72, 80, 96, 256];
const files = ICO.map((n) => readFileSync(join(root, `icons/windows-${n}.png`)));
const head = Buffer.alloc(6 + 16 * ICO.length); head.writeUInt16LE(1, 2); head.writeUInt16LE(ICO.length, 4);
let offset = head.length;
ICO.forEach((n, i) => {
  const at = 6 + 16 * i;
  head[at] = head[at + 1] = n === 256 ? 0 : n;
  head.writeUInt16LE(1, at + 4); head.writeUInt16LE(32, at + 6);
  head.writeUInt32LE(files[i].length, at + 8); head.writeUInt32LE(offset, at + 12);
  offset += files[i].length;
});
writeFileSync(join(root, 'icons/Ligpit.ico'), Buffer.concat([head, ...files]));

if (process.platform === 'darwin') {
  const set = join(tmp, 'Ligpit.iconset'); mkdirSync(set);
  for (const n of [16, 32, 128, 256, 512]) for (const x of [1, 2]) writeFileSync(join(set, `icon_${n}x${n}${x === 2 ? '@2x' : ''}.png`), readFileSync(join(root, `icons/macos-${n * x}.png`)));
  execFileSync('iconutil', ['-c', 'icns', '-o', join(root, 'icons/Ligpit.icns'), set]);
}
rmSync(tmp, { recursive: true });

await writePages(root);
