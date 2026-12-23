// Draws the installer pictures from this file and the approved logo:
//   node scripts/installer-art.mjs [folder for previews]
// Writes src-tauri/installer/. Needs macOS (tiffutil) and the Playwright browser the tests use.
import { chromium } from '@playwright/test';
import { execFileSync } from 'node:child_process';
import { mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { fileURLToPath } from 'node:url';

const path = (p) => fileURLToPath(new URL(`../${p}`, import.meta.url));
const data = (p, type) => `data:${type};base64,${readFileSync(path(p)).toString('base64')}`;
const out = path('src-tauri/installer');
const preview = process.argv[2];

const logo = 'docs/design/logo2';
const lockup = data(`${logo}/flat/lockup.svg`, 'image/svg+xml');
const macIcon = data(`${logo}/icons/macos-1024.png`, 'image/png');
const winIcon = data(`${logo}/icons/windows-1024.png`, 'image/png');
const fonts = [[400, 'Regular'], [600, 'SemiBold']]
  .map(([weight, name]) => `@font-face { font-family: Plex; font-weight: ${weight}; src: url(${data(`src/assets/fonts/ibm-plex-sans/IBMPlexSans-${name}.woff2`, 'font/woff2')}); }`)
  .join('');

// The app's colours (src/styles/tokens.css).
const paper = '#FDFBF7';
const desk = '#F4F0E7';
const ink = '#1F1C18';
const red = '#B24C32';
const wood = '#C6842F';
// Honey wood at the one brightness where black and white writing both reach 4.5:1.
const plate = '#A06A26';

// The drawer grain of src/features/desk/WoodGrain.tsx, on a board of the given size.
function grain(seed, width, height) {
  let state = seed * 7919 + 101;
  const next = () => (state = (state * 48271) % 2147483647) / 2147483647;
  const phase = next() * 6.3;
  const length = 34 + next() * 30;
  const rise = 2.6 + next() * 3.2;
  const tilt = (next() - 0.5) * 7;
  const line = (y, from, to) => {
    let d = '';
    for (let x = from; ; x = Math.min(to, x + 8)) {
      const at = y + (tilt * x) / 200 + Math.sin(x / length + phase) * rise * (0.6 + y / 160) + Math.sin(x / 23 + phase * 3) * 0.35;
      d += `${d ? 'L' : 'M'}${((x * width) / 200).toFixed(1)} ${((at * height) / 100).toFixed(1)}`;
      if (x >= to) return d;
    }
  };
  const dark = 'rgb(92 40 2 / 0.45)';
  const light = 'rgb(255 214 140 / 0.42)';
  const paths = [];
  const add = (d, stroke, w, opacity = 1) => paths.push(`<path d="${d}" stroke="${stroke}" stroke-width="${w.toFixed(1)}" opacity="${opacity}"/>`);
  for (let y = 4 + next() * 20; y < 104; y += 22 + next() * 26) add(line(y, 0, 200), dark, 6 + next() * 12, 0.28);
  for (let y = -5; y < 108; y += 2.2 + next() * next() * 11) {
    const w = 0.6 + next() * next() * 2.3;
    add(line(y, 0, 200), next() > 0.78 ? light : dark, w, 0.8);
  }
  for (let i = 0; i < 28; i += 1) {
    const x = next() * 194;
    add(line(next() * 100, x, x + 1 + next() * 2.5), dark, 0.7);
  }
  return `<svg width="${width}" height="${height}" viewBox="0 0 ${width} ${height}" style="position:absolute;left:0;top:0" fill="none" stroke-linecap="round">${paths.join('')}</svg>`;
}

const sheet = (width, height, background, body) => `<!doctype html><meta charset="utf-8"><style>${fonts}
  * { margin: 0; padding: 0; box-sizing: border-box; }
  body { width: ${width}px; height: ${height}px; overflow: hidden; position: relative; background: ${background}; color: ${ink}; font-family: Plex; }
  div, img, p { position: absolute; }
</style>${body}`;

// The icon spots must match appPosition and applicationFolderPosition in tauri.conf.json.
const namePlate = (x) => `<div style="left:${x - 80}px;top:234px;width:160px;height:34px;border-radius:7px;background:${plate};box-shadow:0 0 0 2px #7A5214, 0 0 0 3px #D9B86C, 0 3px 6px 2px rgb(60 30 0 / 0.22)"></div>`;

const macWindow = sheet(660, 400, desk, `
  <img src="${lockup}" style="left:273px;top:20px;width:114px">
  <p style="left:0;width:660px;top:68px;text-align:center;font-size:19px;font-weight:600">Drag Ligpit to Applications</p>
  <svg width="660" height="400" style="position:absolute;left:0;top:0" fill="none" stroke="${red}" stroke-width="7" stroke-linecap="round" stroke-linejoin="round">
    <path d="M268 170H388" stroke-dasharray="10 15"/><path d="M372 148L398 170L372 192"/>
  </svg>
  ${namePlate(170)}${namePlate(490)}
  <div style="left:0;top:296px;width:660px;height:104px;background:${wood};border-top:4px solid #784519;box-shadow:0 -3px 8px rgb(60 30 0 / 0.2)">
    ${grain(3, 660, 100)}
    <div style="left:0;top:0;width:660px;height:2px;background:rgb(255 214 140 / 0.6)"></div>
    <div style="left:285px;top:27px;width:90px;height:24px;border-radius:5px 5px 14px 14px;background:linear-gradient(#F4D88E,#B9852B 55%,#8A5F18);box-shadow:0 4px 5px rgb(40 20 0 / 0.4)"></div>
  </div>`);

const setupHeader = sheet(150, 57, '#FFFFFF', `<img src="${lockup}" style="left:13px;top:9px;width:122px">`);

const setupSide = sheet(164, 314, desk, `
  <img src="${winIcon}" style="left:22px;top:30px;width:120px;height:120px">
  <p style="left:0;width:164px;top:158px;text-align:center;font-size:26px;font-weight:600">Ligpit</p>
  <div style="left:0;top:204px;width:164px;height:110px;background:${wood};border-top:4px solid #784519">
    ${grain(5, 164, 106)}
    <div style="left:14px;top:18px;width:136px;height:66px;border-radius:4px;background:${paper};border-left:5px solid ${red};box-shadow:0 3px 6px rgb(40 20 0 / 0.35)">
      <p style="left:10px;top:12px;width:116px;font-size:13px;line-height:20px;font-weight:600">Your papers in<br>plain folders</p>
    </div>
  </div>`);

const browser = await chromium.launch();
const work = mkdtempSync(join(tmpdir(), 'ligpit-installer-art-'));

async function shot(html, width, height, scale = 1) {
  const page = await browser.newPage({ viewport: { width, height }, deviceScaleFactor: scale });
  await page.setContent(html);
  await page.evaluate(async () => {
    await document.fonts.ready;
    await Promise.all([...document.images].map((image) => image.decode()));
  });
  const png = await page.screenshot();
  await page.close();
  return png;
}

// NSIS takes 24-bit BMP: rows from the bottom up, blue first, each padded to four bytes.
async function bmp(png, width, height) {
  const page = await browser.newPage();
  const rgba = await page.evaluate(async (src) => {
    const image = new Image();
    image.src = src;
    await image.decode();
    const canvas = new OffscreenCanvas(image.width, image.height).getContext('2d');
    canvas.drawImage(image, 0, 0);
    return Array.from(canvas.getImageData(0, 0, image.width, image.height).data);
  }, `data:image/png;base64,${png.toString('base64')}`);
  await page.close();
  const row = Math.ceil((width * 3) / 4) * 4;
  const file = Buffer.alloc(54 + row * height);
  file.write('BM');
  file.writeUInt32LE(file.length, 2);
  file.writeUInt32LE(54, 10);
  file.writeUInt32LE(40, 14);
  file.writeInt32LE(width, 18);
  file.writeInt32LE(height, 22);
  file.writeUInt16LE(1, 26);
  file.writeUInt16LE(24, 28);
  file.writeUInt32LE(row * height, 34);
  file.writeInt32LE(2835, 38);
  file.writeInt32LE(2835, 42);
  for (let y = 0; y < height; y += 1) {
    for (let x = 0; x < width; x += 1) {
      const from = (y * width + x) * 4;
      file.set([rgba[from + 2], rgba[from + 1], rgba[from]], 54 + (height - 1 - y) * row + x * 3);
    }
  }
  return file;
}

try {
  mkdirSync(out, { recursive: true });

  // One TIFF holding the 1x and 2x pictures, so Finder picks the sharp one on Retina screens.
  const sizes = [];
  for (const scale of [1, 2]) {
    const png = join(work, `dmg-${scale}.png`);
    const tiff = join(work, `dmg-${scale}.tiff`);
    writeFileSync(png, await shot(macWindow, 660, 400, scale));
    execFileSync('sips', ['-s', 'format', 'tiff', '-s', 'formatOptions', 'lzw', '-s', 'dpiWidth', String(72 * scale), '-s', 'dpiHeight', String(72 * scale), png, '--out', tiff], { stdio: 'ignore' });
    sizes.push(tiff);
  }
  // Plain -cat: -cathidpicheck and a later -lzw pass both reset the 2x picture to 72 dpi.
  execFileSync('tiffutil', ['-cat', ...sizes, '-out', join(out, 'dmg-background.tiff')], { stdio: 'ignore' });

  const header = await shot(setupHeader, 150, 57);
  const side = await shot(setupSide, 164, 314);
  writeFileSync(join(out, 'nsis-header.bmp'), await bmp(header, 150, 57));
  writeFileSync(join(out, 'nsis-sidebar.bmp'), await bmp(side, 164, 314));

  if (preview) await previews(preview, header, side);
} finally {
  await browser.close();
  rmSync(work, { recursive: true, force: true });
}

// Drawn pictures of each window. They are not Finder or Windows: only the placing and colours are ours.
async function previews(folder, header, side) {
  mkdirSync(folder, { recursive: true });
  const url = (png) => `data:image/png;base64,${png.toString('base64')}`;
  const background = url(await shot(macWindow, 660, 400, 2));
  const system = 'font-family:-apple-system,Segoe UI,sans-serif';

  for (const [mode, text, bar, barText] of [['light', '#000', '#ECECEC', '#333'], ['dark', '#fff', '#36332F', '#eee']]) {
    const name = (x, label) => `<p style="left:${x - 80}px;top:269px;width:160px;text-align:center;font-size:16px;line-height:20px;color:${text};${system}">${label}</p>`;
    writeFileSync(join(folder, `mac-window-${mode}.png`), await shot(sheet(660, 400, desk, `
      <img src="${background}" style="left:0;top:28px;width:660px;height:400px">
      <div style="left:0;top:0;width:660px;height:28px;background:${bar}"></div>
      ${['#FF5F57', '#FEBC2E', '#28C840'].map((c, i) => `<div style="left:${10 + i * 20}px;top:8px;width:12px;height:12px;border-radius:6px;background:${c}"></div>`).join('')}
      <p style="left:0;width:660px;top:5px;text-align:center;font-size:13px;font-weight:600;color:${barText};${system}">Ligpit</p>
      <img src="${macIcon}" style="left:106px;top:134px;width:128px;height:128px">
      <svg width="128" height="128" viewBox="0 0 128 128" style="position:absolute;left:426px;top:134px"><path d="M10 30q0-8 8-8h30l10 10h52q8 0 8 8v60q0 8-8 8H18q-8 0-8-8Z" fill="#5BA8E0"/><path d="M10 46h108v54q0 8-8 8H18q-8 0-8-8Z" fill="#74BEEF"/><path d="M48 94L64 62L80 94M54 83h20" stroke="#3C7FB5" stroke-width="6" fill="none" stroke-linecap="round"/></svg>
      ${name(170, 'Ligpit')}${name(490, 'Applications')}`), 660, 400, 2));
  }

  const wizard = (body, buttons) => sheet(497, 390, '#F0F0F0', `
    <div style="left:0;top:0;width:497px;height:30px;background:#fff;border-bottom:1px solid #ddd"></div>
    <img src="${winIcon}" style="left:8px;top:7px;width:16px;height:16px">
    <p style="left:30px;top:7px;font-size:12px;${system}">Ligpit Setup</p>
    ${body}
    <div style="left:0;top:343px;width:497px;height:47px;background:#F0F0F0;border-top:1px solid #ccc"></div>
    ${buttons.map((label, i) => `<p style="left:${497 - (buttons.length - i) * 84}px;top:355px;width:75px;height:23px;line-height:21px;text-align:center;font-size:12px;background:#fdfdfd;border:1px solid #adadad;${system}">${label}</p>`).join('')}`);
  const words = (left, top, width, size, weight, label) => `<p style="left:${left}px;top:${top}px;width:${width}px;font-size:${size}px;font-weight:${weight};${system}">${label}</p>`;

  writeFileSync(join(folder, 'windows-welcome.png'), await shot(wizard(`
    <div style="left:0;top:30px;width:497px;height:313px;background:#fff"></div>
    <img src="${url(side)}" style="left:0;top:30px;width:164px;height:313px">
    ${words(180, 48, 300, 17, 600, 'Welcome to Ligpit Setup')}
    ${words(180, 100, 300, 12, 400, 'Setup will guide you through the installation of Ligpit.<br><br>Click Next to continue.')}`, ['Next &gt;', 'Cancel']), 497, 390, 2));
  writeFileSync(join(folder, 'windows-page.png'), await shot(wizard(`
    <div style="left:0;top:30px;width:497px;height:57px;background:#fff;border-bottom:1px solid #ccc"></div>
    <img src="${url(header)}" style="left:0;top:30px;width:150px;height:57px">
    ${words(164, 40, 320, 12, 700, 'Choose Install Location')}
    ${words(176, 58, 310, 12, 400, 'Choose the folder to install Ligpit in.')}
    ${words(20, 110, 450, 12, 400, 'Setup will install Ligpit in the following folder.')}
    <p style="left:20px;top:150px;width:455px;height:24px;background:#fff;border:1px solid #999;font-size:12px;line-height:22px;padding-left:6px;${system}">AppData\\Local\\Ligpit</p>`, ['&lt; Back', 'Install', 'Cancel']), 497, 390, 2));
}
