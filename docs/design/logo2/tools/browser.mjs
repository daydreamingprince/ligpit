// Serves this folder to a headless browser that has the GPU, and hands back a page with scene.js loaded.
import { createServer } from 'node:http';
import { readFile } from 'node:fs/promises';
import { extname, join, normalize } from 'node:path';
import { fileURLToPath } from 'node:url';
import { chromium } from 'playwright';

export const here = fileURLToPath(new URL('.', import.meta.url));
const types = { '.js': 'text/javascript', '.html': 'text/html' };
const page = `<!doctype html><script type="importmap">{"imports":{"three":"/node_modules/three/build/three.module.js"}}</script>
<script type="module">import * as S from '/scene.js'; window.S = S; window.render = S.makeRenderer();</script>`;

export async function open() {
  const server = createServer(async (req, res) => {
    if (req.url === '/') return res.writeHead(200, { 'content-type': 'text/html' }).end(page);
    try {
      const file = join(here, normalize(req.url));
      const body = await readFile(file);
      res.writeHead(200, { 'content-type': types[extname(file)] || 'application/octet-stream' }).end(body);
    } catch { res.writeHead(404).end(); }
  }).listen(0, '127.0.0.1');
  const browser = await chromium.launch({ channel: 'chromium', args: ['--use-angle=metal', '--enable-gpu', '--ignore-gpu-blocklist'] });
  const p = await browser.newPage();
  p.on('pageerror', (e) => console.error(e.message));
  p.on('console', (m) => m.type() === 'error' && console.error(m.text()));
  await p.goto(`http://127.0.0.1:${server.address().port}/`);
  await p.waitForFunction(() => window.render);
  return { page: p, close: async () => { await browser.close(); server.close(); } };
}
export const png = (url) => Buffer.from(url.split(',')[1], 'base64');
