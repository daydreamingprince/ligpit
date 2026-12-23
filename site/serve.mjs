// Local preview of site/public with the _headers rules applied. Usage: node site/serve.mjs [port]
import { createServer } from 'node:http';
import { gzipSync } from 'node:zlib';
import { readFile, stat } from 'node:fs/promises';
import { fileURLToPath } from 'node:url';
import path from 'node:path';

const root = fileURLToPath(new URL('./public', import.meta.url));
const types = { '.html': 'text/html; charset=utf-8', '.css': 'text/css; charset=utf-8', '.js': 'text/javascript; charset=utf-8', '.svg': 'image/svg+xml', '.png': 'image/png', '.webp': 'image/webp', '.woff2': 'font/woff2', '.txt': 'text/plain; charset=utf-8', '.xml': 'application/atom+xml; charset=utf-8' };
const rules = [];
for (const line of (await readFile(path.join(root, '_headers'), 'utf8')).split('\n')) {
  if (!line.trim() || line.trim().startsWith('#')) continue;
  if (!/^\s/.test(line)) rules.push({ match: new RegExp('^' + line.trim().replace(/[.+?^${}()|[\]\\]/g, '\\$&').replace('*', '.*') + '$'), set: [] });
  else rules.at(-1).set.push(line.trim());
}
const headersFor = url => {
  const out = { 'access-control-allow-origin': '*', 'referrer-policy': 'strict-origin-when-cross-origin' };
  const mine = new Set();
  for (const rule of rules.filter(r => r.match.test(url))) for (const line of rule.set) {
    if (line.startsWith('! ')) { delete out[line.slice(2).toLowerCase()]; continue; }
    const i = line.indexOf(':'), name = line.slice(0, i).toLowerCase(), value = line.slice(i + 1).trim();
    // upgrade-insecure-requests would break plain http on localhost in some browsers
    out[name] = mine.has(name) ? `${out[name]}, ${value}` : value.replace('; upgrade-insecure-requests', '');
    mine.add(name);
  }
  delete out['strict-transport-security'];
  return out;
};
const isFile = async f => (await stat(f).catch(() => null))?.isFile();

createServer(async (req, res) => {
  const { pathname, search } = new URL(req.url, 'http://localhost');
  const redirect = to => { res.writeHead(308, { location: to + search }); res.end(); };
  // Like Cloudflare Pages: .html addresses redirect to the extensionless form.
  if (pathname.endsWith('.html')) return redirect(pathname.replace(/(index)?\.html$/, ''));
  let file = path.join(root, path.normalize(decodeURIComponent(pathname)));
  let status = 200;
  if (pathname.endsWith('/')) file = path.join(file, 'index.html');
  else if (!(await isFile(file))) {
    if (await isFile(file + '.html')) file += '.html';
    else if (await isFile(path.join(file, 'index.html'))) return redirect(pathname + '/');
  }
  if (path.basename(file) === '_headers' || !(await isFile(file))) { file = path.join(root, '404.html'); status = 404; }
  // text is compressed, as the host would, so downloads can be measured here
  let body = await readFile(file);
  const squeeze = /\.(html|css|js|svg|txt|xml)$/.test(file) && /\bgzip\b/.test(req.headers['accept-encoding'] || '');
  if (squeeze) body = gzipSync(body);
  res.writeHead(status, { ...headersFor(pathname), 'content-type': types[path.extname(file)] || 'application/octet-stream', ...(squeeze && { 'content-encoding': 'gzip' }) });
  res.end(body);
}).listen(Number(process.argv[2]) || 8788, '127.0.0.1', function () { console.log(`http://localhost:${this.address().port}/`); });
