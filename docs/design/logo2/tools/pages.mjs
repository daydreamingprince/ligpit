// Writes index.html (every test situation, offline) and proof.png, a picture of its first part.
import { writeFileSync } from 'node:fs';
import { join } from 'node:path';
import { pathToFileURL } from 'node:url';
import { chromium } from 'playwright';

const SIZES = [512, 256, 128, 64, 32, 24, 20, 16];
const WIN_SIZES = [256, 128, 96, 80, 72, 64, 60, 48, 40, 36, 32, 30, 24, 20, 16];
const img = (src, w, more = '') => `<img src="${src}" width="${w}" alt="" ${more}>`;
const mac = (n) => `icons/macos-${n}.png`, win = (n) => `icons/windows-${n}.png`;
const figure = (inner, caption) => `<figure>${inner}<figcaption>${caption}</figcaption></figure>`;

// plain stand-ins for the icons that sit beside this one, drawn here
const app = (bg, glyph) => `<svg viewBox="0 0 100 100" class="app"><rect x="10" y="10" width="80" height="80" rx="19" fill="${bg}"/>${glyph}</svg>`;
const APPS = [
  app('#2E86DE', '<circle cx="50" cy="50" r="25" fill="#fff"/><path d="M62 38L54 56 38 62 46 46z" fill="#D9483B"/>'),
  app('#34B15A', '<path d="M26 46c0-24 48-24 48 0 0 18-20 22-30 18l-14 8 4-14c-5-3-8-7-8-12z" fill="#fff"/>'),
  app('#F4F4F2', '<rect x="24" y="26" width="52" height="12" rx="3" fill="#D9483B"/><path d="M28 50h44M28 62h30" stroke="#555" stroke-width="6" stroke-linecap="round"/>'),
  app('#8E8E93', '<circle cx="50" cy="50" r="19" fill="none" stroke="#fff" stroke-width="11" stroke-dasharray="8 6"/>'),
  app('#F2B632', '<path d="M24 32h20l6 8h26v30H24z" fill="#fff"/>'),
  app('#232326', '<path d="M30 36l16 14-16 14M52 66h20" fill="none" stroke="#fff" stroke-width="7"/>'),
];
const beside = (mine, at = 3) => [...APPS.slice(0, at), mine, ...APPS.slice(at)].join('');

const css = `
@font-face{font-family:Plex;src:url(../../../src/assets/fonts/ibm-plex-sans/IBMPlexSans-Regular.woff2)}
@font-face{font-family:Plex;font-weight:600;src:url(../../../src/assets/fonts/ibm-plex-sans/IBMPlexSans-SemiBold.woff2)}
*{box-sizing:border-box}body{margin:0;padding:32px;background:#EDE7DA;color:#1F1C18;font:14px/1.45 Plex,system-ui,sans-serif;width:1200px}
h1{font-size:28px;margin:0 0 4px}h2{font-size:17px;margin:30px 0 10px}p{max-width:80ch;margin:6px 0}
img{display:block}
.row{display:flex;flex-wrap:wrap;align-items:flex-end;gap:22px;padding:20px;border-radius:12px}
.light{background:#F6F3EC;color:#1F1C18}.dark{background:#171614;color:#EFECE6}.row+.row{margin-top:10px}
figure{margin:0;display:flex;flex-direction:column;align-items:center}figcaption{font-size:11px;opacity:.75;text-align:center;margin-top:6px}
.px{image-rendering:pixelated}
.app{width:72px;height:72px;flex:none}
.wall{padding:36px 24px 14px;border-radius:12px;display:flex;justify-content:center;margin-top:10px}.wall.light{background:#AEBBB7}.wall.dark{background:#242D35}
.dock{display:flex;align-items:center;gap:6px;padding:6px 10px;border-radius:22px;background:rgb(255 255 255/.5)}.dark .dock{background:rgb(255 255 255/.14)}
.taskbar{display:flex;justify-content:center;align-items:center;gap:14px;height:48px;border-radius:8px;background:#E9EDF2;margin-top:10px}.taskbar.dark{background:#1C1F24}
.taskbar .app{width:30px;height:30px}
.browser{border-radius:10px;overflow:hidden;border:1px solid #958C7F;margin-top:10px}.tabs{display:flex;gap:4px;padding:8px 8px 0;background:#D8D5CF}
.tab{display:flex;gap:8px;align-items:center;width:200px;padding:7px 12px;border-radius:8px 8px 0 0;background:#fff;font-size:12px}
.browser.dark .tabs{background:#0C0C0B}.browser.dark .tab{background:#2C2A27}
.readme{border:1px solid #958C7F;border-radius:12px;padding:24px;background:#fff;margin-top:10px}.readme.dark{background:#0D1117}
.gray img{filter:grayscale(1)}.blur img{filter:blur(4px)}`;

const sizes = (src, shade, list) => `<div class="row ${shade}">${list.map((n) => figure(img(src(n), n), n)).join('')}</div>`;
const tiny = (shade) => `<div class="row ${shade}">${[16, 20, 24, 32].map((n) => figure(img(win(n), n), `${n}`)).join('')}${[16, 20, 24, 32].map((n) => figure(img(win(n), n * 6, 'class="px"'), `${n}, 6x`)).join('')}${figure(img(mac(16), 16), 'mac 16')}${figure(img(mac(32), 32), 'mac 32')}</div>`;
const lockups = [['light', ''], ['dark', '-dark'], ['light', '-one-color'], ['dark', '-one-color-dark']]
  .map(([shade, name]) => `<div class="row ${shade}" style="align-items:center">${img(`flat/lockup${name}.svg`, 360)}</div>`).join('');

const proof = `<h1>Ligpit logo: the folded receipt on honey wood</h1>
<p>The sharp L is back, the drawer front is honey wood with an opening behind the paper, and a red label fills the top right.</p>
<div class="row light" style="justify-content:center">${img('icons/macos-1024.png', 640)}</div>
<h2>macOS, every size, true size</h2>${sizes(mac, 'light', SIZES)}${sizes(mac, 'dark', SIZES)}
<h2>Windows, every size, true size</h2>${sizes(win, 'light', WIN_SIZES)}${sizes(win, 'dark', WIN_SIZES)}
<h2>16 to 32 px, drawn for the pixel grid</h2>${tiny('light')}${tiny('dark')}
<h2>Grayscale</h2>${['light', 'dark'].map((s) => `<div class="row ${s} gray">${[256, 128, 64, 32, 16].map((n) => figure(img(mac(n), n), n)).join('')}${figure(img(win(48), 48), 'win 48')}</div>`).join('')}
<h2>Dock, taskbar and browser tab (the neighbors are plain stand-ins)</h2>
${['light', 'dark'].map((s) => `<div class="wall ${s}"><div class="dock">${beside(img(mac(256), 72))}</div></div>`).join('')}
${['light', 'dark'].map((s) => `<div class="taskbar ${s}">${beside(img(win(30), 30))}</div>`).join('')}
${['light', 'dark'].map((s) => `<div class="browser ${s}"><div class="tabs"><span class="tab">${img('web/favicon.svg', 16)}Ligpit</span></div></div>`).join('')}
<h2>Icon and wordmark: color and one ink, light and dark</h2><div style="display:grid;grid-template-columns:1fr 1fr;gap:10px">${lockups.replaceAll('class="row ', 'style="margin:0" class="row ')}</div>`;

const rest = `<h2>Top of the README</h2>
${['light', 'dark'].map((s) => `<div class="readme ${s}">${img(`header/readme-header-${s}.png`, 440)}</div>`).join('')}
<h2>Touch icon</h2><div class="row light">${img('web/apple-touch-icon.png', 180, 'style="border-radius:40px"')}</div>
<h2>Blurred</h2><div class="row light blur">${img(mac(256), 200)}${img(win(256), 200)}</div>`;

export async function writePages(root) {
  const page = (body) => `<!doctype html><html lang="en"><head><meta charset="utf-8"><title>Ligpit logo: the folded receipt</title><style>${css}</style></head><body>${body}</body></html>\n`;
  const file = join(root, 'index.html');
  writeFileSync(file, page(proof));
  // one image pixel per CSS pixel, so that the sizes on the sheet are the true ones
  const b = await chromium.launch(), p = await b.newPage({ viewport: { width: 1200, height: 800 } });
  await p.goto(pathToFileURL(file).href, { waitUntil: 'load' });
  await p.screenshot({ path: join(root, 'proof.png'), fullPage: true });
  await b.close();
  writeFileSync(file, page(proof + rest));
}
