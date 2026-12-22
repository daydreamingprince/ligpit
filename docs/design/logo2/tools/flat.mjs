// Writes the flat SVGs. Small sizes are drawn on their own pixel grids; nothing is traced from the render.
import { mkdirSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import * as fontkit from 'fontkit';

const OUT = new URL('../flat/', import.meta.url);
const INK = '#1F1C18', PALE = '#EFECE6';
// honey drawer front, the dark inside of the drawer, cream paper, its other side, Ligpit's ink red
export const COLORS = { honey: '#BF833A', deep: '#33200F', cream: '#FFFAEE', back: '#EDD3A0', red: '#A63B26' };

const f = (n) => +n.toFixed(2);
const poly = (...p) => 'M' + p.map((q) => q.map(f).join(' ')).join('L') + 'Z';
const round = (x, y, w, h, r) => `M${f(x + r)} ${f(y)}h${f(w - 2 * r)}a${f(r)} ${f(r)} 0 0 1 ${f(r)} ${f(r)}v${f(h - 2 * r)}a${f(r)} ${f(r)} 0 0 1 ${f(-r)} ${f(r)}h${f(2 * r - w)}a${f(r)} ${f(r)} 0 0 1 ${f(-r)} ${f(-r)}v${f(2 * r - h)}a${f(r)} ${f(r)} 0 0 1 ${f(r)} ${f(-r)}Z`;
const path = (d, fill, more = '') => `<path fill="${fill}" d="${d}"${more}/>`;
const svg = (body, vb, w, h) => `<svg xmlns="http://www.w3.org/2000/svg" viewBox="${vb}" width="${w}" height="${h}"><title>Ligpit</title>${body}</svg>\n`;

const torn = (x, top, w, depth, n) => Array.from({ length: 2 * n + 1 }, (_, i) => [x + (w * i) / (2 * n), top + (i % 2 ? depth : 0)]);

// The flat icon in a 100 unit box: the same parts as the model in scene.js, with no grain and no brass.
export function flatIcon(c = COLORS) {
  return path(round(0, 0, 100, 100, 22), c.honey) +
    path(round(11, 8, 42, 64, 6), c.deep) +
    path(poly(...torn(17, 12, 30, 6, 4), [47, 57], [17, 87]), c.cream) +      // the stem, down to the fold
    path(poly([17, 87], [47, 57], [84, 57], [84, 87]), c.back) +              // the foot, out from under it
    path(round(79, 51, 10, 42, 5), c.deep) +                                  // the slot
    path(round(57, 13, 34, 27, 3), c.red) + path(round(63, 20, 22, 5, 2.5), c.cream) + path(round(67, 30, 14, 4, 2), c.cream);
}

// One ink, no tile: the fold is a clear gap along the diagonal and the label's lines are holes.
export function mark(ink) {
  const gap = 4.5;
  return path(poly(...torn(17, 12, 30, 6, 3), [47, 57 - gap], [17, 87 - gap]), ink) +
    path(poly([17 + gap, 87], [47 + gap, 57], [76, 57], [76, 87]), ink) +
    path(round(79, 49, 9, 46, 4.5), ink) +
    path(round(56, 12, 34, 28, 3) + round(62, 19.5, 22, 5.5, 2.7) + round(66, 30, 14, 4.5, 2.2), ink, ' fill-rule="evenodd"');
}
const MARK_BOX = '13 8 81 91';

// 16 px in one ink: whole pixels.
const s16 = (ink) => path(poly([2, 1], [3.5, 2.5], [5, 1], [6.5, 2.5], [8, 1], [8, 8], [2, 14]), ink) +
  path(poly([3, 14], [8, 9], [12, 9], [12, 14]), ink) + path(round(13, 7, 2, 9, 1), ink) + path(round(10, 1, 5, 5, 0.5), ink);

// A small icon drawn for exactly n pixels: a plain flat L with one fold. Every straight edge lands on a whole pixel.
export function tile(n, windows) {
  const R = Math.round, c = COLORS, inset = windows ? 0 : Math.max(1, R(n * 0.05)), s = n - 2 * inset;
  const m = Math.max(1, R(s * 0.06)), w = R(s * 0.31), x = inset + Math.max(2, R(s * 0.13));
  const top = inset + Math.max(2, R(s * 0.12)), base = n - inset - Math.max(2, R(s * 0.12));
  const slotW = Math.max(2, R(s * 0.1)), nx = n - inset - Math.max(1, R(s * 0.08)) - slotW, over = Math.max(1, R(s * 0.06));
  const lx = x + w + m + Math.max(1, R(s * 0.05)), lw = n - inset - Math.max(1, R(s * 0.08)) - lx, ly = top, lh = R(s * 0.27);
  const bar = Math.max(1, R(s * 0.05)), teeth = n < 24 ? [[x, top], [x + w, top]] : torn(x, top, w, 2, 2);   // too small to tear below 24
  return path(round(inset, inset, s, s, Math.max(2, R(s * (windows ? 0.12 : 0.22)))), c.honey) +
    path(round(x - m, top - m, w + 2 * m, base - w - top + 2 * m + over, m), c.deep) +
    path(poly(...teeth, [x + w, base - w], [x, base]), c.cream) +
    path(poly([x, base], [x + w, base - w], [nx + 1, base - w], [nx + 1, base]), c.back) +
    path(round(nx, base - w - over, slotW, w + 2 * over, slotW / 2), c.deep) +
    path(round(lx, ly, lw, lh, n < 24 ? 0.5 : 1), c.red) +
    path(round(lx + Math.max(1, R(lw * 0.18)), ly + R((lh - bar) / 2), lw - 2 * Math.max(1, R(lw * 0.18)), bar, 0), c.cream);
}
export const tileSvg = (n, windows, shown = n) => svg(tile(n, windows), `0 0 ${n} ${n}`, shown, shown);

// "Ligpit" in IBM Plex Sans SemiBold (SIL OFL 1.1), as outlines, in font units on the baseline y = 0.
const font = fontkit.create(readFileSync(new URL('../../../../src/assets/fonts/ibm-plex-sans/IBMPlexSans-SemiBold.woff2', import.meta.url)));
export const STEM = 132, CAP = 698;
export function word(color, x, text = 'Ligpit') {
  const run = font.layout(text);
  let pen = x, body = '';
  run.glyphs.forEach((g, i) => { body += path(g.path.scale(1, -1).translate(pen, 0).toSVG(), color); pen += run.positions[i].xAdvance - 6; });
  return { body, end: pen };
}

// Icon, then the word. In color the icon is centred on the capitals; in one ink the mark stands on the baseline.
export const LOCK = { icon: 920, space: 250, mono: 10.4, monoSpace: 220 };
export function lockup(ink, color) {
  let icon, right;
  if (color) {
    const k = LOCK.icon / 100; icon = `<g transform="translate(0 ${f(-CAP / 2 - LOCK.icon / 2)}) scale(${k})">${flatIcon()}</g>`; right = LOCK.icon + LOCK.space;
  } else {
    const k = LOCK.mono; icon = `<g transform="translate(${f(-17 * k)} ${f(-87 * k)}) scale(${k})">${mark(ink)}</g>`; right = (88 - 17) * k + LOCK.monoSpace;
  }
  const text = word(ink, right - 82);   // 82: the L's own left bearing
  return { body: icon + text.body, width: text.end + 10 };
}
export const lockupSvg = (ink, color, height = 120) => {
  const l = lockup(ink, color), y = -CAP / 2 - 540, box = 1160;
  return svg(l.body, `-10 ${y} ${f(l.width + 10)} ${box}`, Math.round((l.width + 10) / box * height), height);
};

export const LOCKUPS = { '': [INK, true], '-dark': [PALE, true], '-one-color': [INK, false], '-one-color-dark': [PALE, false] };

export function writeFlat() {
  rmSync(OUT, { recursive: true, force: true }); mkdirSync(OUT, { recursive: true });
  const put = (name, text) => writeFileSync(new URL(name, OUT), text);
  put('icon.svg', svg(flatIcon(), '0 0 100 100', 256, 256));
  put('mark-one-color.svg', svg(mark(INK), MARK_BOX, 162, 182));
  put('mark-one-color-dark.svg', svg(mark(PALE), MARK_BOX, 162, 182));
  put('mark-16-one-color.svg', svg(s16(INK), '0 0 16 16', 16, 16));
  put('mark-16-one-color-dark.svg', svg(s16(PALE), '0 0 16 16', 16, 16));
  for (const n of [16, 20, 24, 32]) for (const os of ['macos', 'windows']) put(`icon-${n}-${os}.svg`, tileSvg(n, os === 'windows'));
  put('favicon.svg', tileSvg(32, true));
  for (const [suffix, c] of Object.entries(LOCKUPS)) put(`lockup${suffix}.svg`, lockupSvg(...c));
}
