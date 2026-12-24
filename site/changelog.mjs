// Writes the public changelog page and its feed from CHANGELOG.md, with the same reader the app uses.
// Run it after CHANGELOG.md changes:  node site/changelog.mjs
// Check that the committed files are current:  node site/changelog.mjs --check
// A badly formed entry stops it, with the line number.
import { readFile, writeFile } from 'node:fs/promises';
import { execFileSync } from 'node:child_process';
import { fileURLToPath } from 'node:url';
import { parseChangelog } from '../scripts/changelog.mjs';

const at = p => fileURLToPath(new URL(p, import.meta.url));
const SITE = 'https://ligpit.princegrivialde.dev';
const log = parseChangelog(await readFile(at('../CHANGELOG.md'), 'utf8'));

const escape = s => s.replace(/[&<>"]/g, c => ({ '&': '&amp;', '<': '&lt;', '>': '&gt;', '"': '&quot;' })[c]);
const slug = s => s.toLowerCase().replace(/[^a-z0-9]+/g, '-').replace(/^-|-$/g, '');
const words = tokens => tokens.map(t =>
  t.type === 'bold' ? `<strong>${escape(t.text)}</strong>`
  : t.type === 'code' ? `<code>${escape(t.text)}</code>`
  : t.type === 'link' ? `<a href="${escape(t.href)}">${escape(t.text)}</a>`
  : escape(t.text)).join('');
/* paragraphs are separated by a text token holding a blank line */
const paragraphs = tokens => tokens.reduce((out, t) => {
  if (t.type === 'text' && t.text === '\n\n') out.push([]); else out.at(-1).push(t);
  return out;
}, [[]]).filter(p => p.length).map(p => `<p>${words(p)}</p>`).join('\n');

const MONTHS = ['January', 'February', 'March', 'April', 'May', 'June', 'July', 'August', 'September', 'October', 'November', 'December'];
const dateWords = (date, short) => {
  const [y, m, d] = date.split('-').map(Number);
  return `${d} ${short ? MONTHS[m - 1].slice(0, 3) : MONTHS[m - 1]} ${y}`;
};
const known = s => s.title.toLowerCase() === 'known problems';
const count = s => s.groups.reduce((n, g) => n + g.items.length, s.items.length);
const idOf = e => e.date ? `v${slug(e.version)}` : 'unreleased';
const nameOf = e => e.date ? `Version ${e.version}` : 'Unreleased';

const list = items => items.length ? `<ul>\n${items.map(i => `<li>${words(i)}</li>`).join('\n')}\n</ul>` : '';
/* with an id, a long section also gets links to its groups */
const lists = (s, id) => [
  id && s.groups.length > 1 ? `<p class="jumps">${s.groups.map(g => `<a href="#${id}-${slug(g.title)}">${escape(g.title)} <span>${g.items.length}</span></a>`).join(' ')}</p>` : '',
  list(s.items),
  ...s.groups.map(g => `<h4${id ? ` id="${id}-${slug(g.title)}"` : ''}>${escape(g.title)}</h4>\n${list(g.items)}`)
].filter(Boolean).join('\n');
/* what the notes of one version say, with ids under a prefix so the page's jump links can find them */
function notes(entry, prefix) {
  const jumps = entry.sections.filter(s => !s.forDevelopers);
  return [
    paragraphs(entry.intro),
    prefix && jumps.length > 1 ? `<p class="jumps">${jumps.map(s => `<a${known(s) ? ' class="known"' : ''} href="#${prefix}-${slug(s.title)}">${escape(s.title)} <span>${count(s)}</span></a>`).join(' ')}</p>` : '',
    ...entry.sections.map(s => s.forDevelopers
      ? `<details class="section dev">\n<summary>${escape(s.title)}</summary>\n${lists(s)}\n</details>`
      : `<section class="section${known(s) ? ' known' : ''}">\n<h3${prefix ? ` id="${prefix}-${slug(s.title)}"` : ''}>${escape(s.title)}</h3>\n${lists(s, prefix && `${prefix}-${slug(s.title)}`)}\n</section>`),
    paragraphs(entry.outro ?? [])
  ].filter(Boolean).join('\n');
}

/* an Unreleased part with nothing listed, as right after a release, is not shown */
const versions = log.versions.filter(e => e.date || e.sections.length);

const stamp = e => `<div class="margin" aria-hidden="true"><p class="stamp ${e.date ? 'released' : 'draft'}">${e.date ? dateWords(e.date, true) : 'In progress'}<small>${e.date ? `version ${escape(e.version)}` : 'not released yet'}</small></p></div>`;
const entry = (e, first) => {
  const said = `<span class="sr">, ${e.date ? dateWords(e.date) : 'in progress'}</span>`;
  const body = notes(e, idOf(e));
  return `<article class="entry" id="${idOf(e)}">
${stamp(e)}
<div class="body">
${first ? `<h2>${escape(nameOf(e))}${said}</h2>\n${body}` : `<details>\n<summary><h2>${escape(nameOf(e))}${said}</h2></summary>\n${body}\n</details>`}
</div>
</article>`;
};

const page = `<!doctype html>
<!-- Written by site/changelog.mjs from CHANGELOG.md. Change that file, then run the script. -->
<html lang="en">
<head>
<meta charset="utf-8">
<meta name="viewport" content="width=device-width,initial-scale=1,viewport-fit=cover">
<title>What’s new in Ligpit</title>
<meta name="description" content="Every change you would notice in Ligpit, newest first, in plain words.">
<meta name="color-scheme" content="light dark">
<meta name="theme-color" content="#EDE7DA" media="(prefers-color-scheme: light)">
<meta name="theme-color" content="#121110" media="(prefers-color-scheme: dark)">
<link rel="canonical" href="${SITE}/changelog/">
<link rel="alternate" type="application/atom+xml" href="/changelog/feed.xml" title="What’s new in Ligpit">
<link rel="icon" href="/favicon.svg" type="image/svg+xml">
<link rel="apple-touch-icon" href="/apple-touch-icon.png">
<link rel="stylesheet" href="/css/fonts.css">
<link rel="stylesheet" href="/css/tokens.css">
<link rel="stylesheet" href="/css/plain.css">
<link rel="stylesheet" href="/css/changelog.css">
</head>
<body>
<a class="sr skip" href="#main">Skip to the page</a>
<header class="top"><a class="brand" href="/"><img src="/favicon.svg" alt="" width="24" height="24"><span>Ligpit</span></a><nav aria-label="Site"><a href="/">Home</a><a href="/get/">Get Ligpit</a><a href="/help/">Help</a><a href="/changelog/" aria-current="page">What’s new</a><a href="https://github.com/daydreamingprince/ligpit">Source code</a><a href="https://github.com/sponsors/daydreamingprince">Support</a></nav></header>
<main class="logbook" id="main" tabindex="-1">
<div class="head">
<h1>${escape(log.title.replace(/'/g, '’'))}</h1>
<p><a href="/changelog/feed.xml">Follow with a feed reader</a></p>
</div>
<div class="about">
${paragraphs(log.intro)}
</div>
${versions.map((e, i) => entry(e, i === 0)).join('\n')}
</main>
<footer class="foot"><nav aria-label="Footer"><a href="/">Home</a><a href="/get/">Get Ligpit</a><a href="/help/">Help</a><a href="/changelog/" aria-current="page">What’s new</a><a href="https://github.com/daydreamingprince/ligpit">Source code</a><a href="https://github.com/sponsors/daydreamingprince">Support</a></nav></footer>
</body>
</html>
`;

/* the feed's date for work not yet released: when the changelog was last committed */
const touched = execFileSync('git', ['log', '-1', '--format=%cI', '--', 'CHANGELOG.md'], { cwd: at('..'), encoding: 'utf8' }).trim();
const when = e => e.date ? `${e.date}T00:00:00Z` : new Date(touched).toISOString().replace('.000', '');
const feed = `<?xml version="1.0" encoding="utf-8"?>
<!-- Written by site/changelog.mjs from CHANGELOG.md. -->
<feed xmlns="http://www.w3.org/2005/Atom">
<title>${escape(log.title)}</title>
<id>${SITE}/changelog/</id>
<link href="${SITE}/changelog/"/>
<link rel="self" type="application/atom+xml" href="${SITE}/changelog/feed.xml"/>
<updated>${versions.map(when).sort().at(-1)}</updated>
<author><name>Ligpit</name></author>
${versions.map(e => `<entry>
<title>${e.date ? `Version ${escape(e.version)}` : 'In progress, not released yet'}</title>
<id>${SITE}/changelog/#${idOf(e)}</id>
<link href="${SITE}/changelog/#${idOf(e)}"/>
<updated>${when(e)}</updated>
<content type="html">${escape(notes(e, ''))}</content>
</entry>`).join('\n')}
</feed>
`;

/* the home page's row of known problems: the first sentence of each in the newest entry */
const problems = versions[0].sections.filter(known).flatMap(s => [...s.items, ...s.groups.flatMap(g => g.items)])
  .map(item => item.map(t => t.text).join('').split(/(?<=\.)\s/)[0]);
const row = problems.length ? `<div><dt>Known problem${problems.length > 1 ? 's' : ''}</dt><dd>${problems.map(escape).join(' ')}</dd></div>\n` : '';
const home = (await readFile(at('./public/index.html'), 'utf8')).replace(/(<!-- known problems: written by site\/changelog\.mjs -->\n)[\s\S]*?(<!-- end known problems -->)/, (_, a, b) => a + row + b);

const files = [['./public/changelog/index.html', page], ['./public/changelog/feed.xml', feed], ['./public/index.html', home]];
/* a commit's own time cannot be written inside it, so the check leaves the feed's times out */
const undated = text => text.replace(/<updated>[^<]*<\/updated>/g, '');
for (const [name, text] of files) {
  if (process.argv.includes('--check')) {
    if (undated(await readFile(at(name), 'utf8').catch(() => '')) !== undated(text)) { console.error(`${name} is out of date: run node site/changelog.mjs`); process.exitCode = 1; }
  } else await writeFile(at(name), text);
}
