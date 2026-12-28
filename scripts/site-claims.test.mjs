import test from 'node:test';
import assert from 'node:assert/strict';
import { readdirSync, readFileSync } from 'node:fs';
import { dirname, join, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';
import { parseChangelog } from './changelog.mjs';

const root = resolve(dirname(fileURLToPath(import.meta.url)), '..');
const site = resolve(root, 'site', 'public');
const read = (path) => readFileSync(join(root, path), 'utf8');
const squash = (text) => text.replace(/\s+/g, ' ').trim();
const SHORT = 'Your papers are never sent anywhere. Ligpit goes online only to look for a new version, and only if you allow it.';
const TRUTH = 'Your papers are never sent anywhere. Reading, filing, search, QR codes and reminders never use the internet. Snap with phone uses your own Wi-Fi, not the internet, and only while its window is open. Checking for new versions is off until you turn it on. Then Ligpit asks GitHub about once a day, and downloads a new version only when you say so. It sends nothing about your papers; GitHub sees your internet address, as with any website.';
const BANNED = /\b(calm|gentle|cozy|delightful|effortless|seamless|thoughtful|crafted|journey|elevate|peace of mind|powerful|robust|simply|just)\b/i;

test("help says the search index holds your papers' words", () => {
  const help = readFileSync(join(site, 'help', 'index.html'), 'utf8');
  const remove = help.match(/<article id="remove"[\s\S]*?<\/article>/)[0];
  assert.match(remove, /search index, which holds the words read from your papers/);
  for (const place of ['Application Support', '%APPDATA%', 'Caches', 'WebKit', '%LOCALAPPDATA%']) {
    assert.ok(remove.includes(place), place);
  }
});

test('no published page says approval is pending', () => {
  const pages = readdirSync(site, { recursive: true }).filter((path) => path.endsWith('.html'));
  assert.ok(pages.length > 0);
  for (const page of pages) {
    assert.doesNotMatch(readFileSync(join(site, page), 'utf8'), /approval:?\s+pending/i, page);
  }
});

test('CI checks the What\'s new page is current', () => {
  const root = resolve(dirname(fileURLToPath(import.meta.url)), '..');
  const ci = readFileSync(join(root, '.github', 'workflows', 'ci.yml'), 'utf8');
  const versionJob = ci.slice(ci.indexOf('  version:'), ci.indexOf('  macos:'));
  assert.match(versionJob, /node site\/changelog\.mjs --check/);
  assert.match(versionJob, /fetch-depth: 0/);
});


test('the Get page does not say Ligpit never goes online and says the update truth plainly', () => {
  const get = readFileSync(join(site, 'get', 'index.html'), 'utf8');
  assert.doesNotMatch(get, /Ligpit itself never goes online/i);
  assert.ok(squash(get).includes(SHORT));
});

test('every public page and doc says plainly what uses the internet and what never does', () => {
  for (const path of ['README.md', 'docs/install.md', 'site/public/get/index.html']) {
    assert.ok(squash(read(path)).includes(SHORT), path);
  }
  for (const path of ['README.md', 'SECURITY.md', 'site/public/index.html', 'site/public/help/index.html']) {
    assert.ok(squash(read(path)).includes(TRUTH), path);
  }
  for (const path of ['README.md', 'docs/install.md', 'SECURITY.md', 'docs/RELEASING.md', 'site/public/index.html', 'site/public/get/index.html', 'site/public/help/index.html', 'site/public/404.html']) {
    assert.doesNotMatch(read(path), /never goes online|100% offline/i, path);
  }
});

test('current public copy drops the old offline, planned and Mac-only statements', () => {
  const help = read('site/public/help/index.html');
  assert.doesNotMatch(help, /without the internet/i);
  assert.doesNotMatch(help, /Reminders are planned|Find QR codes|Remind you when something is due/i);
  assert.doesNotMatch(help, /Mac only/i);
  assert.doesNotMatch(help, /On a Mac, it also puts back/i);
  const home = read('site/public/index.html');
  assert.doesNotMatch(home, /Reminders are planned|It works offline/i);
  assert.doesNotMatch(home, /<dt>Planned<\/dt><dd>[^<]*Reminders/i);
  assert.doesNotMatch(home, /On Windows, you can't remove a paper from inside Ligpit yet/);
  const get = read('site/public/get/index.html');
  assert.doesNotMatch(get, /It works offline/i);
  assert.doesNotMatch(get, /There is a folder for each drawer, and inside it one for each year\./);
  const install = read('docs/install.md');
  assert.doesNotMatch(install, /works without the internet|It works offline/i);
  const readme = read('README.md');
  assert.doesNotMatch(readme, /- Reminders for things that expire or need paying\./);
  assert.doesNotMatch(readme, /Find and sort QR codes of every kind/);
  assert.doesNotMatch(readme, /These are not in version 0\.1\.0\./);
});

test('the Help page has short sections for each 0.2 feature in its existing form', () => {
  const help = read('site/public/help/index.html');
  for (const id of ['amounts', 'reminders', 'codes', 'login', 'updates', 'remove-paper']) {
    assert.match(help, new RegExp(`<li><a href="#${id}">[^<]+</a></li>`), `index link ${id}`);
    assert.match(help, new RegExp(`<article id="${id}"[\\s\\S]*?<h2[^>]*>[^<]+</h2>[\\s\\S]*?</article>`), `article ${id}`);
  }
  const article = (id) => help.match(new RegExp(`<article id="${id}"[\\s\\S]*?</article>`))[0];
  assert.match(article('amounts'), /receipt, bill or warranty/i);
  assert.match(article('amounts'), /Add the amount/);
  assert.match(article('amounts'), /Money out.*Money in.*Not a payment/i);
  assert.match(article('amounts'), /\.ligpit/);
  assert.match(article('reminders'), /Coming Up/);
  assert.match(article('reminders'), /Add a reminder/);
  assert.match(article('reminders'), /Show notices on this computer/);
  assert.match(article('reminders'), /When to tell you/);
  assert.match(article('reminders'), /only while Ligpit is running/i);
  assert.match(article('codes'), /QR Codes/);
  assert.match(article('codes'), /Wi-Fi/);
  assert.match(article('codes'), /Login code/);
  assert.match(article('codes'), /Show the full address/);
  assert.match(article('codes'), /Open this link/);
  assert.match(article('codes'), /safe QR code details|secrets? (are|is) not|does not write/i);
  assert.match(article('login'), /Start when I log in/);
  assert.match(article('login'), /off until you (choose|turn it on)/i);
  assert.match(article('login'), /hidden/);
  assert.match(article('login'), /Applications/);
  assert.match(article('updates'), /off until you turn it on/i);
  assert.match(article('updates'), /about once a day/i);
  assert.match(article('updates'), /Check now/);
  assert.match(article('updates'), /downloads? it only when you say so/i);
  assert.match(article('updates'), /GitHub sees your internet address/i);
  assert.match(article('remove-paper'), /Recycle Bin/);
  assert.match(article('remove-paper'), /Undo/);
  assert.match(article('remove-paper'), /asks first|asks you first/i);
  assert.ok(help.includes('<li><a href="#remove-paper">How do I remove a paper?</a></li>'));
  assert.equal(
    article('remove-paper'),
    '<article id="remove-paper" aria-labelledby="remove-paper-q"><h2 id="remove-paper-q">How do I remove a paper?</h2>' +
      '<p>Select the paper you want to remove and press <strong>Remove…</strong>, or press <kbd>R</kbd>. Ligpit asks first. ' +
      'Choose <strong>Move to Trash</strong> on a Mac, or <strong>Move to Recycle Bin</strong> on Windows.</p>' +
      '<p>Ligpit’s copy goes to the Trash or Recycle Bin, and the file you added it from is not touched. ' +
      'If Ligpit did not copy the file in, the file itself goes there and may be the only copy. ' +
      '<strong>Undo</strong> puts it back while it is still there.</p>' +
      '<p>If the drive has no Trash or Recycle Bin, or Windows is set to delete files for good, Ligpit refuses and leaves the file where it was.</p>' +
      '</article>',
  );
  const cannot = article('cannot');
  assert.doesNotMatch(cannot, /Remind you when something is due|Find QR codes/i);
  assert.doesNotMatch(cannot, /Money page/i);
  assert.match(article('money'), /T<\/kbd> key/);
  assert.match(article('money'), /not a full record of what you spend/);
  assert.match(article('money'), /Each currency has its own total/);
  assert.match(help, /<li><a href="#money">[^<]+<\/a><\/li>/);
  const keys = article('keys');
  assert.match(keys, /<dt><kbd>Q<\/kbd><\/dt>/);
  assert.match(keys, /<dt><kbd>U<\/kbd><\/dt>/);
});

test('the 0.2.0 changelog entry describes 0.2 in the 0.1.0 shape and keeps the known problems honest', () => {
  const raw = read('CHANGELOG.md');
  const parsed = parseChangelog(raw);
  const entry = parsed.versions.find((v) => v.version === '0.2.0');
  assert.ok(entry, '0.2.0 entry exists');
  assert.deepEqual(entry.sections.map((s) => s.title), ['What you can do', 'Your papers stay yours', 'Known problems']);
  const what = entry.sections[0];
  assert.ok(what.groups.length >= 4, 'features are grouped');
  assert.ok(what.groups.every((g) => g.items.length > 0));
  const text = squash(raw.slice(raw.indexOf('## [0.2.0]'), raw.indexOf('## [0.1.0]')));
  for (const needed of [
    /reads the total/i, /currency/i, /receipt, bill or warranty/i, /Coming Up/i, /notices/i, /QR code/i,
    /Start when I log in/i, /off until you/i, /only when you say so/i,
    /It sends nothing about your papers/i, /GitHub sees your internet address/i, /Recycle Bin/i,
    /version/i, /Apple Silicon/i, /not tried the Windows version by hand/i, /unsigned/i,
    /Locked PDFs/i, /no button to change your folder/i, /Money page/i, /phone photos/i, /PDF tools/i,
  ]) assert.match(text, needed);
  assert.doesNotMatch(text, /On Windows, you can't remove a paper|Reminders, phone photos, PDF tools, QR codes/i);
  assert.doesNotMatch(text, BANNED);
  const entryText = text.replace(/Kumusta!/g, '');
  assert.doesNotMatch(entryText, /!/, 'no exclamation marks outside Kumusta!');
});

test('the generated website changelog shows 0.2.0 as released and no empty Unreleased part', () => {
  const page = read('site/public/changelog/index.html');
  assert.match(page, /id="v0-2-0"/);
  assert.match(page, /<h2>Version 0\.2\.0/);
  assert.match(page, /stamp released[^<]*<small>version 0\.2\.0/);
  assert.doesNotMatch(page, /id="unreleased"|not released yet/);
  assert.match(page, /Ligpit never goes online/, 'the 0.1.0 entry stays as historical record');
});
