#!/usr/bin/env node
// Checks installed npm package licenses, bundled font assets, and keeps
// docs/licenses/THIRD_PARTY_NOTICES.md in sync with the current tree.
// Rust license policy is enforced separately by `cargo deny check licenses`.

import { spawnSync } from 'node:child_process';
import { createHash } from 'node:crypto';
import {
  existsSync,
  mkdirSync,
  mkdtempSync,
  readdirSync,
  readFileSync,
  rmSync,
  writeFileSync,
} from 'node:fs';
import { homedir, tmpdir } from 'node:os';
import { dirname, join, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';
import process from 'node:process';

export const ALLOWED_LICENSES = [
  'MIT',
  'Apache-2.0',
  'BSD-2-Clause',
  'BSD-3-Clause',
  'ISC',
  'Zlib',
  'Unlicense',
  'Unicode-3.0',
];

// Per-package exceptions pair one package name with the approved license.
// Owner decision 4 (2026-12-22) allows CC0-1.0 for notify only.
// The owner approved these nine exceptions by name on 2026-12-22.
export const PACKAGE_LICENSE_EXCEPTIONS = {
  notify: ['CC0-1.0'],
  'option-ext': ['MPL-2.0'],
  cssparser: ['MPL-2.0'],
  'cssparser-macros': ['MPL-2.0'],
  'dtoa-short': ['MPL-2.0'],
  selectors: ['MPL-2.0'],
  lightningcss: ['MPL-2.0'],
  'lightningcss-darwin-arm64': ['MPL-2.0'],
  'lightningcss-win32-x64-msvc': ['MPL-2.0'],
  'lru-cache': ['BlueOak-1.0.0'],
};

// npm packages are checked from package-lock.json for the platforms Ligpit
// targets, matching the Rust policy targets in deny.toml. Other optional
// platform packages are listed in notices but are not part of the policy check.
export const NPM_TARGET_PLATFORMS = [
  { os: 'darwin', cpu: 'arm64' },
  { os: 'win32', cpu: 'x64' },
];

// OFL-1.1 is approved for bundled fonts only, never for code packages.
export const FONT_LICENSE = 'OFL-1.1';

export const BUNDLED_FONTS = [
  {
    name: 'IBM Plex Sans',
    version: 'IBM/plex v6.4.2',
    license: FONT_LICENSE,
    assetDir: 'src/assets/fonts/ibm-plex-sans',
    licenseFile: 'src/assets/fonts/OFL-IBM-Plex.txt',
  },
  {
    name: 'IBM Plex Mono',
    version: 'IBM/plex v6.4.2',
    license: FONT_LICENSE,
    assetDir: 'src/assets/fonts/ibm-plex-mono',
    licenseFile: 'src/assets/fonts/OFL-IBM-Plex.txt',
  },
];

// Native components are only listed in notices once they are actually
// bundled. Later tasks flip included to true and add the license text file.
export const NATIVE_COMPONENTS = [
  {
    id: 'pdfium',
    name: 'PDFium',
    version: 'bblanchon/pdfium-binaries chromium/8218',
    license: 'BSD-3-Clause',
    included: false,
    licenseFile: 'docs/licenses/native/PDFium-LICENSE.txt',
  },
  {
    id: 'tesseract',
    name: 'Tesseract',
    version: '5.5.6',
    license: 'Apache-2.0',
    included: false,
    licenseFile: 'docs/licenses/native/Tesseract-LICENSE.txt',
  },
  {
    id: 'leptonica',
    name: 'Leptonica',
    version: '1.87.0',
    license: 'BSD-2-Clause',
    included: false,
    licenseFile: 'docs/licenses/native/Leptonica-LICENSE.txt',
  },
  {
    id: 'tessdata_fast',
    name: 'tessdata_fast eng',
    version: '4.1 MB',
    license: 'Apache-2.0',
    included: false,
    licenseFile: 'docs/licenses/native/tessdata_fast-LICENSE.txt',
  },
];

const FONT_PACKAGE_PATTERN = /^@ibm\/plex-(sans|mono)$/;
const ROOT = resolve(dirname(fileURLToPath(import.meta.url)), '..');
const NOTICES_PATH = 'docs/licenses/THIRD_PARTY_NOTICES.md';

export function isBundledFontPackage(name) {
  return typeof name === 'string' && FONT_PACKAGE_PATTERN.test(name);
}

function normalizeLicense(license, legacyLicenses) {
  if (typeof license === 'string') return license.trim();
  if (license && typeof license === 'object' && typeof license.type === 'string') {
    return license.type.trim();
  }
  if (Array.isArray(legacyLicenses)) {
    const types = legacyLicenses
      .map((entry) =>
        typeof entry === 'string'
          ? entry
          : entry && typeof entry.type === 'string'
            ? entry.type
            : null,
      )
      .filter(Boolean);
    if (types.length > 0) return types.join(' OR ');
  }
  if (Array.isArray(license)) {
    return normalizeLicense(undefined, license);
  }
  return '';
}

function tokenizeExpression(expression) {
  const tokens = [];
  const pattern = /\(|\)|[A-Za-z0-9][A-Za-z0-9.+-]*/g;
  let lastIndex = 0;
  let match;
  while ((match = pattern.exec(expression)) !== null) {
    if (expression.slice(lastIndex, match.index).trim() !== '') {
      throw new Error(`unexpected text near "${expression.slice(lastIndex, match.index + 1)}"`);
    }
    tokens.push(match[0]);
    lastIndex = pattern.lastIndex;
  }
  if (expression.slice(lastIndex).trim() !== '') {
    throw new Error(`unexpected text near "${expression.slice(lastIndex)}"`);
  }
  return tokens;
}

function parseLicenseExpression(expression) {
  const tokens = tokenizeExpression(expression);
  let position = 0;

  function parseOr() {
    let node = parseAnd();
    while (tokens[position] === 'OR') {
      position += 1;
      node = { type: 'or', left: node, right: parseAnd() };
    }
    return node;
  }

  function parseAnd() {
    let node = parsePrimary();
    while (tokens[position] === 'AND') {
      position += 1;
      node = { type: 'and', left: node, right: parsePrimary() };
    }
    return node;
  }

  function parsePrimary() {
    const token = tokens[position];
    if (token === undefined) throw new Error('unexpected end of expression');
    if (token === '(') {
      position += 1;
      const node = parseOr();
      if (tokens[position] !== ')') throw new Error('missing closing parenthesis');
      position += 1;
      return node;
    }
    if (token === ')' || token === 'AND' || token === 'OR' || token === 'WITH') {
      throw new Error(`unexpected token "${token}"`);
    }
    position += 1;
    let id = token;
    if (tokens[position] === 'WITH') {
      position += 1;
      const exception = tokens[position];
      if (
        exception === undefined ||
        exception === ')' ||
        exception === 'AND' ||
        exception === 'OR' ||
        exception === 'WITH'
      ) {
        throw new Error(`missing exception after WITH on "${token}"`);
      }
      position += 1;
      id = `${token} WITH ${exception}`;
    }
    return { type: 'license', id };
  }

  const root = parseOr();
  if (position !== tokens.length) {
    throw new Error(`unexpected token "${tokens[position]}"`);
  }
  return root;
}

function evaluateExpression(node, allowed) {
  if (node.type === 'license') return allowed.has(node.id);
  if (node.type === 'or') {
    return evaluateExpression(node.left, allowed) || evaluateExpression(node.right, allowed);
  }
  return evaluateExpression(node.left, allowed) && evaluateExpression(node.right, allowed);
}

function collectedLicenseIds(node, ids = new Set()) {
  if (node.type === 'license') {
    ids.add(node.id);
  } else {
    collectedLicenseIds(node.left, ids);
    collectedLicenseIds(node.right, ids);
  }
  return ids;
}

export function validatePackageLicense(pkg, options = {}) {
  const name = pkg && pkg.name;
  const raw = normalizeLicense(pkg && pkg.license, pkg && pkg.licenses);
  if (!raw) return { ok: false, reason: 'missing license' };

  const allowed = new Set(options.allowed ?? ALLOWED_LICENSES);
  if (isBundledFontPackage(name)) allowed.add(FONT_LICENSE);
  for (const extra of PACKAGE_LICENSE_EXCEPTIONS[name] ?? []) allowed.add(extra);

  let parsed;
  try {
    parsed = parseLicenseExpression(raw);
  } catch (error) {
    return { ok: false, reason: `invalid license expression "${raw}": ${error.message}` };
  }

  if (evaluateExpression(parsed, allowed)) return { ok: true, reason: '' };
  const ids = [...collectedLicenseIds(parsed)].sort();
  const denied = ids.filter((id) => !allowed.has(id));
  return {
    ok: false,
    reason: `license "${raw}" is not allowed${denied.length ? ` (denied: ${denied.join(', ')})` : ''}`,
  };
}

function licenseFileNames(dir) {
  return readdirSync(dir, { withFileTypes: true })
    .filter(
      (entry) =>
        entry.isFile() && /^(licen[cs]e|copying|notice)([-._].*)?$/i.test(entry.name),
    )
    .map((entry) => entry.name)
    .sort();
}

function readLicenseTexts(dir) {
  return licenseFileNames(dir).map((name) => ({
    name,
    text: readFileSync(join(dir, name), 'utf8').replace(/\r\n/g, '\n').trim(),
  }));
}

function walkInstalledPackages(nodeModulesDir, out = []) {
  if (!existsSync(nodeModulesDir)) return out;
  const entries = readdirSync(nodeModulesDir, { withFileTypes: true }).sort((a, b) =>
    a.name < b.name ? -1 : a.name > b.name ? 1 : 0,
  );
  for (const entry of entries) {
    if (!entry.isDirectory()) continue;
    if (entry.name === '.bin' || entry.name.startsWith('.')) continue;
    const full = join(nodeModulesDir, entry.name);
    if (entry.name.startsWith('@')) {
      const scoped = readdirSync(full, { withFileTypes: true }).sort((a, b) =>
        a.name < b.name ? -1 : a.name > b.name ? 1 : 0,
      );
      for (const child of scoped) {
        if (child.isDirectory()) visitPackageDir(join(full, child.name), out);
      }
    } else {
      visitPackageDir(full, out);
    }
  }
  return out;
}

function visitPackageDir(dir, out) {
  const manifestPath = join(dir, 'package.json');
  if (!existsSync(manifestPath)) return;
  const manifest = JSON.parse(readFileSync(manifestPath, 'utf8'));
  out.push({ dir, manifest });
  const nested = join(dir, 'node_modules');
  if (existsSync(nested)) walkInstalledPackages(nested, out);
}

function matchesPlatformList(values, actual) {
  if (!Array.isArray(values) || values.length === 0) return true;
  const allowed = values.filter((value) => typeof value === 'string' && !value.startsWith('!'));
  const denied = values
    .filter((value) => typeof value === 'string' && value.startsWith('!'))
    .map((value) => value.slice(1));
  if (denied.includes(actual)) return false;
  return allowed.length === 0 || allowed.includes(actual);
}

export function isPackageRequiredForPolicy(entry, targets = NPM_TARGET_PLATFORMS) {
  const hasPlatform =
    (Array.isArray(entry.os) && entry.os.length > 0) ||
    (Array.isArray(entry.cpu) && entry.cpu.length > 0);
  if (!hasPlatform) return true;
  return targets.some(
    (target) =>
      matchesPlatformList(entry.os, target.os) &&
      matchesPlatformList(entry.cpu, target.cpu),
  );
}

function readNpmLockPackages(root) {
  const lockPath = join(root, 'package-lock.json');
  const lock = JSON.parse(readFileSync(lockPath, 'utf8'));
  const packages = [];
  for (const [key, entry] of Object.entries(lock.packages ?? {})) {
    if (!key) continue;
    const name = entry.name ?? key.split('node_modules/').pop();
    const platformSpecific =
      (Array.isArray(entry.os) && entry.os.length > 0) ||
      (Array.isArray(entry.cpu) && entry.cpu.length > 0);
    packages.push({
      name,
      version: entry.version ?? '',
      license: entry.license ?? '',
      platformSpecific,
      optional: Boolean(entry.optional),
      os: entry.os ?? null,
      cpu: entry.cpu ?? null,
      requiredForPolicy: isPackageRequiredForPolicy(entry),
    });
  }
  return packages;
}

function collectNpmInstalled(root) {
  const packages = walkInstalledPackages(join(root, 'node_modules'));
  const checked = [];
  for (const { dir, manifest } of packages) {
    const name = manifest.name ?? '(unnamed)';
    const version = manifest.version ?? '0.0.0';
    const license = normalizeLicense(manifest.license, manifest.licenses);
    const texts = readLicenseTexts(dir);
    checked.push({ name, version, license, texts, dir });
  }
  return checked;
}

function collectNpmPolicy(lockPackages) {
  const violations = [];
  let checkedCount = 0;
  for (const pkg of lockPackages) {
    if (!pkg.requiredForPolicy) continue;
    checkedCount += 1;
    const check = validatePackageLicense(pkg);
    if (!check.ok) {
      violations.push({
        kind: 'npm',
        name: pkg.name,
        version: pkg.version,
        license: pkg.license || '(missing)',
        reason: check.reason,
      });
    }
  }
  return { checkedCount, violations };
}

function collectNpmNotices(lockPackages, installedPackages) {
  const packages = lockPackages.map((pkg) => ({ ...pkg }));
  packages.sort((a, b) => {
    if (a.name !== b.name) return a.name < b.name ? -1 : 1;
    if (a.version !== b.version) return a.version < b.version ? -1 : 1;
    return 0;
  });

  // Only use license texts from packages that are not platform-specific so
  // notices are identical no matter which OS runs the generator.
  const textByPackage = new Map();
  for (const pkg of installedPackages) {
    const key = `${pkg.name}@${pkg.version}`;
    if (!textByPackage.has(key)) textByPackage.set(key, pkg.texts ?? []);
  }
  for (const pkg of packages) {
    const key = `${pkg.name}@${pkg.version}`;
    const texts = pkg.platformSpecific ? [] : (textByPackage.get(key) ?? []);
    pkg.texts = texts;
  }
  return packages;
}

function collectFonts(root) {
  const violations = [];
  const fonts = [];
  for (const font of BUNDLED_FONTS) {
    const dir = join(root, font.assetDir);
    const files = existsSync(dir)
      ? readdirSync(dir).filter((name) => name.endsWith('.woff2')).sort()
      : [];
    if (files.length === 0) {
      violations.push({
        kind: 'font',
        name: font.name,
        version: font.version,
        license: font.license,
        reason: `no .woff2 files found in ${font.assetDir}`,
      });
    }
    const licensePath = join(root, font.licenseFile);
    if (!existsSync(licensePath)) {
      violations.push({
        kind: 'font',
        name: font.name,
        version: font.version,
        license: font.license,
        reason: `license text ${font.licenseFile} is missing`,
      });
      continue;
    }
    const licenseText = readFileSync(licensePath, 'utf8').replace(/\r\n/g, '\n').trim();
    if (!/SIL OPEN FONT LICENSE/i.test(licenseText)) {
      violations.push({
        kind: 'font',
        name: font.name,
        version: font.version,
        license: font.license,
        reason: `${font.licenseFile} does not contain the SIL Open Font License text`,
      });
    }
    fonts.push({ ...font, fileCount: files.length, licenseText });
  }
  return { fonts, violations };
}

export function collectIncludedNativeComponents(root, registry = NATIVE_COMPONENTS) {
  const included = [];
  for (const component of registry.filter((entry) => entry.included)) {
    if (!component.licenseFile) {
      throw new Error(`${component.name} is marked included but has no licenseFile`);
    }
    const path = join(root, component.licenseFile);
    if (!existsSync(path)) {
      throw new Error(
        `${component.name} is marked included but its license text is missing at ${component.licenseFile}`,
      );
    }
    included.push({
      ...component,
      licenseText: readFileSync(path, 'utf8').replace(/\r\n/g, '\n').trim(),
    });
  }
  return included;
}

function parseTomlStringArray(text, key) {
  const match = new RegExp(`^\\s*${key}\\s*=\\s*\\[([\\s\\S]*?)\\]`, 'm').exec(text);
  if (!match) return [];
  const body = match[1]
    .split(/\r?\n/)
    .map((line) => line.replace(/#.*$/, ''))
    .join('\n');
  return [...body.matchAll(/"([^"]*)"/g)].map((item) => item[1]);
}

function readAboutConfig(root) {
  const text = readFileSync(join(root, 'about.toml'), 'utf8');
  const globalText = text.split(/^\s*\[/m)[0];
  const accepted = parseTomlStringArray(globalText, 'accepted');
  const targets = parseTomlStringArray(globalText, 'targets');
  if (accepted.length === 0) throw new Error('about.toml has no accepted licenses');
  if (targets.length === 0) throw new Error('about.toml has no targets');
  return { accepted, targets };
}

function findCargoAbout(root) {
  const candidates = [];
  if (process.env.CARGO_ABOUT) candidates.push(process.env.CARGO_ABOUT);
  const toolDir = join(root, 'src-tauri', 'target', 'tools', 'bin');
  candidates.push(join(toolDir, 'cargo-about'));
  candidates.push(join(toolDir, 'cargo-about.exe'));
  candidates.push('cargo-about');
  for (const candidate of candidates) {
    const result = spawnSync(candidate, ['--version'], { encoding: 'utf8' });
    if (result.status === 0) return candidate;
  }
  throw new Error(
    'cargo-about was not found. Install it with `cargo install --locked --root src-tauri/target/tools cargo-about --features cli` or put it on PATH.',
  );
}

function runCargo(args, root, description) {
  const result = spawnSync('cargo', args, {
    cwd: root,
    encoding: 'utf8',
    maxBuffer: 256 * 1024 * 1024,
  });
  if (result.error) throw new Error(`${description} failed to start: ${result.error.message}`);
  if (result.status !== 0) {
    const detail = (result.stderr || result.stdout || '').trim().split('\n').slice(-8).join('\n');
    throw new Error(`${description} failed (exit ${result.status})${detail ? `:\n${detail}` : ''}`);
  }
  return result.stdout;
}

function licenseIdsInExpression(expression) {
  const ids = new Set();
  if (typeof expression !== 'string') return ids;
  const tokens = expression.match(/[A-Za-z0-9][A-Za-z0-9.+-]*/g) ?? [];
  let afterWith = false;
  for (const token of tokens) {
    if (token === 'AND' || token === 'OR') {
      afterWith = false;
      continue;
    }
    if (token === 'WITH') {
      afterWith = true;
      continue;
    }
    if (afterWith) {
      afterWith = false;
      continue;
    }
    ids.add(token);
  }
  return ids;
}

function collectRustNotices(root) {
  const manifestPath = join(root, 'src-tauri', 'Cargo.toml');
  const about = readAboutConfig(root);

  runCargo(
    ['fetch', '--locked', '--manifest-path', manifestPath],
    root,
    'cargo fetch',
  );
  const metadata = JSON.parse(
    runCargo(
      ['metadata', '--format-version', '1', '--locked', '--manifest-path', manifestPath],
      root,
      'cargo metadata',
    ),
  );

  const accepted = new Set(about.accepted);
  accepted.add('GPL-3.0-or-later');
  for (const pkg of metadata.packages) {
    for (const id of licenseIdsInExpression(pkg.license)) accepted.add(id);
  }

  const tempDir = mkdtempSync(join(tmpdir(), 'ligpit-about-'));
  try {
    const configPath = join(tempDir, 'about.toml');
    const config = [
      `accepted = [${[...accepted].sort().map((id) => JSON.stringify(id)).join(', ')}]`,
      `targets = [${about.targets.map((target) => JSON.stringify(target)).join(', ')}]`,
      'ignore-build-dependencies = false',
      'ignore-dev-dependencies = true',
      '',
    ].join('\n');
    writeFileSync(configPath, config);

    const cargoAbout = findCargoAbout(root);
    const result = spawnSync(
      cargoAbout,
      [
        'generate',
        '--format',
        'json',
        '--manifest-path',
        manifestPath,
        '--config',
        configPath,
        '--locked',
      ],
      {
        cwd: root,
        encoding: 'utf8',
        maxBuffer: 256 * 1024 * 1024,
      },
    );
    if (result.error) {
      throw new Error(`cargo-about failed to start: ${result.error.message}`);
    }
    if (result.status !== 0) {
      const detail = (result.stderr || result.stdout || '')
        .trim()
        .split('\n')
        .slice(-8)
        .join('\n');
      throw new Error(
        `cargo-about failed (exit ${result.status})${detail ? `:\n${detail}` : ''}`,
      );
    }
    const aboutJson = JSON.parse(result.stdout);

    const licenseTextsByCrate = new Map();
    for (const license of aboutJson.licenses ?? []) {
      const text = (license.text ?? '').replace(/\r\n/g, '\n').trim();
      const entry = {
        id: license.id ?? 'UNKNOWN',
        name: license.name ?? license.id ?? 'Unknown',
        text,
        hash: createHash('sha256').update(text).digest('hex'),
      };
      for (const usedBy of license.used_by ?? []) {
        const crateId = usedBy.crate?.id;
        if (!crateId) continue;
        if (!licenseTextsByCrate.has(crateId)) licenseTextsByCrate.set(crateId, new Map());
        licenseTextsByCrate.get(crateId).set(`${entry.id}:${entry.hash}`, entry);
      }
    }

    const crates = [];
    let rootDependencies = [];
    for (const raw of aboutJson.crates ?? []) {
      const pkg = raw.package;
      if (!pkg) continue;
      if (pkg.name === 'ligpit') {
        rootDependencies = (pkg.dependencies ?? []).map((dep) => dep.name);
        continue;
      }
      const texts = [...(licenseTextsByCrate.get(pkg.id)?.values() ?? [])].sort((a, b) =>
        a.id !== b.id ? (a.id < b.id ? -1 : 1) : a.hash < b.hash ? -1 : a.hash > b.hash ? 1 : 0,
      );
      crates.push({
        name: pkg.name,
        version: pkg.version,
        license: raw.license ?? pkg.license ?? '',
        repository: pkg.repository ?? '',
        licenses: texts,
      });
    }
    crates.sort((a, b) => {
      if (a.name !== b.name) return a.name < b.name ? -1 : 1;
      if (a.version !== b.version) return a.version < b.version ? -1 : 1;
      return 0;
    });

    const missingDirect = rootDependencies.filter(
      (name) => !crates.some((crate) => crate.name === name),
    );
    if (missingDirect.length > 0) {
      throw new Error(
        `Rust notices are missing direct dependencies: ${missingDirect.join(', ')}`,
      );
    }
    return crates;
  } finally {
    rmSync(tempDir, { recursive: true, force: true });
  }
}

function licenseTextBlocks(entries) {
  const byId = new Map();
  for (const entry of entries) {
    if (!entry) continue;
    const id = entry.id || 'UNKNOWN';
    if (!byId.has(id)) byId.set(id, new Map());
    if (entry.text) byId.get(id).set(entry.hash ?? hashText(entry.text), entry);
  }
  const lines = [];
  for (const id of [...byId.keys()].sort()) {
    const texts = [...byId.get(id).values()].sort((a, b) =>
      (a.hash ?? hashText(a.text)) < (b.hash ?? hashText(b.text)) ? -1 : 1,
    );
    lines.push(`#### ${id}`, '');
    texts.forEach((entry, index) => {
      if (index > 0) lines.push('---', '');
      lines.push(entry.text.trim(), '');
    });
  }
  return lines;
}

function hashText(text) {
  return createHash('sha256').update(text).digest('hex');
}

export function renderNotices({
  fonts = [],
  nativeComponents = [],
  rustCrates = [],
  npmPackages = [],
}) {
  const lines = [];
  lines.push(
    '# Third-Party Notices',
    '',
    'Ligpit is free software licensed under GPL-3.0-or-later (see `LICENSE`). This file lists the third-party components included in the current source tree, with their license texts. It is generated by `node scripts/check-licenses.mjs --write`; do not edit it by hand.',
    '',
  );

  if (fonts.length > 0) {
    lines.push('## Bundled fonts', '');
    for (const font of fonts) {
      lines.push(
        `- ${font.name} (${font.version}) — SIL Open Font License 1.1 (${font.license}); license text: \`${font.licenseFile}\``,
      );
    }
    lines.push('');
    const seenLicenseFiles = new Set();
    for (const font of fonts) {
      if (seenLicenseFiles.has(font.licenseFile)) continue;
      seenLicenseFiles.add(font.licenseFile);
      lines.push(`### SIL Open Font License 1.1`, '', font.licenseText.trim(), '');
    }
  }

  if (nativeComponents.length > 0) {
    lines.push('## Bundled native components', '');
    lines.push('| Component | Version | License |', '| --- | --- | --- |');
    for (const component of nativeComponents) {
      lines.push(`| ${component.name} | ${component.version} | ${component.license} |`);
    }
    lines.push('');
    for (const component of nativeComponents) {
      lines.push(`### ${component.name} ${component.version} — ${component.license}`, '');
      lines.push(component.licenseText.trim(), '');
    }
  }

  if (rustCrates.length > 0) {
    lines.push(
      '## Rust crates',
      '',
      'These crates are built into Ligpit for the macOS (Apple Silicon) and Windows (x64) targets. Versions and license expressions come from the Cargo lockfile and `cargo-about`.',
      '',
      '| Crate | Version | License |',
      '| --- | --- | --- |',
    );
    for (const crate of rustCrates) {
      lines.push(`| \`${crate.name}\` | ${crate.version} | ${crate.license} |`);
    }
    lines.push('');
    const optionExt = rustCrates.find((crate) => crate.name === 'option-ext');
    if (optionExt) {
      const repository = optionExt.repository
        ? optionExt.repository.replace(/\.git$/, '')
        : null;
      lines.push(
        '### MPL-2.0 source availability',
        '',
        `Ligpit links \`option-ext\` ${optionExt.version} under MPL-2.0. The MPL-2.0 license text is included below. Source code for this exact version is available from https://crates.io/crates/option-ext/${optionExt.version} (download: https://crates.io/api/v1/crates/option-ext/${optionExt.version}/download)${repository ? `; upstream repository: ${repository}` : ''}.`,
        '',
      );
    }
    const entries = [];
    for (const crate of rustCrates) {
      for (const license of crate.licenses ?? []) entries.push(license);
    }
    if (entries.length > 0) {
      lines.push('### Rust license texts', '', ...licenseTextBlocks(entries));
    }
  }

  if (npmPackages.length > 0) {
    lines.push(
      '## npm packages',
      '',
      'These packages are installed from `package-lock.json` for development, building and testing. They are not shipped in the built application.',
      '',
      '| Package | Version | License |',
      '| --- | --- | --- |',
    );
    for (const pkg of npmPackages) {
      lines.push(`| \`${pkg.name}\` | ${pkg.version} | ${pkg.license} |`);
    }
    lines.push('');
    const platformPackages = npmPackages.filter((pkg) => pkg.platformSpecific);
    if (platformPackages.length > 0) {
      lines.push(
        'Platform-specific optional packages are listed with the license declared in `package-lock.json`; their license texts are not duplicated here.',
        '',
      );
    }
    const missingText = npmPackages.filter(
      (pkg) => !pkg.platformSpecific && (pkg.texts ?? []).length === 0,
    );
    if (missingText.length > 0) {
      lines.push(
        `License text files are not included in these installed packages: ${missingText
          .map((pkg) => `\`${pkg.name}\` ${pkg.version} (${pkg.license || 'unknown'})`)
          .join(', ')}.`,
        '',
      );
    }
    const entries = [];
    for (const pkg of npmPackages) {
      for (const text of pkg.texts ?? []) {
        entries.push({
          id: pkg.license || 'UNKNOWN',
          text: text.text,
          hash: hashText(text.text),
        });
      }
    }
    if (entries.length > 0) {
      lines.push('### npm license texts', '', ...licenseTextBlocks(entries));
    }
  }

  return `${lines.join('\n').replace(/\n{3,}/g, '\n\n').trimEnd()}\n`;
}

function main() {
  const args = process.argv.slice(2);
  const write = args.includes('--write');
  const unknown = args.filter((arg) => arg !== '--write');
  if (unknown.length > 0) {
    console.error(`unknown argument: ${unknown[0]}`);
    process.exit(2);
  }

  const violations = [];
  const npmLockPackages = readNpmLockPackages(ROOT);
  const { checkedCount: npmCheckedCount, violations: npmViolations } =
    collectNpmPolicy(npmLockPackages);
  violations.push(...npmViolations);
  const installedPackages = collectNpmInstalled(ROOT);

  const { fonts, violations: fontViolations } = collectFonts(ROOT);
  violations.push(...fontViolations);

  const packageJson = JSON.parse(readFileSync(join(ROOT, 'package.json'), 'utf8'));
  const directNpm = [
    ...Object.keys(packageJson.dependencies ?? {}),
    ...Object.keys(packageJson.devDependencies ?? {}),
  ];
  const lock = JSON.parse(readFileSync(join(ROOT, 'package-lock.json'), 'utf8'));
  const lockNames = new Set(
    Object.entries(lock.packages ?? {})
      .filter(([key]) => key !== '')
      .map(([key, entry]) => entry.name ?? key.split('node_modules/').pop()),
  );
  for (const name of directNpm) {
    if (!lockNames.has(name)) {
      violations.push({
        kind: 'npm',
        name,
        version: packageJson.dependencies?.[name] ?? packageJson.devDependencies?.[name] ?? '',
        license: '(missing)',
        reason: 'direct dependency is missing from package-lock.json',
      });
    }
  }

  let nativeComponents = [];
  try {
    nativeComponents = collectIncludedNativeComponents(ROOT);
  } catch (error) {
    violations.push({
      kind: 'native',
      name: 'native components',
      version: '',
      license: '',
      reason: error.message,
    });
  }

  let rustCrates = [];
  try {
    rustCrates = collectRustNotices(ROOT);
  } catch (error) {
    violations.push({
      kind: 'rust',
      name: 'cargo-about notices',
      version: '',
      license: '',
      reason: error.message,
    });
  }

  const npmPackages = collectNpmNotices(npmLockPackages, installedPackages);
  const notices = renderNotices({
    fonts,
    nativeComponents,
    rustCrates,
    npmPackages,
  });
  for (const forbidden of [ROOT, homedir()].filter(Boolean)) {
    if (notices.includes(forbidden)) {
      violations.push({
        kind: 'notices',
        name: NOTICES_PATH,
        version: '',
        license: '',
        reason: `generated notices contain a local path (${forbidden})`,
      });
    }
  }

  if (write) {
    mkdirSync(dirname(join(ROOT, NOTICES_PATH)), { recursive: true });
    writeFileSync(join(ROOT, NOTICES_PATH), notices);
    console.log(`wrote ${NOTICES_PATH}`);
  } else {
    const existingPath = join(ROOT, NOTICES_PATH);
    const existing = existsSync(existingPath) ? readFileSync(existingPath, 'utf8') : null;
    if (existing !== notices) {
      violations.push({
        kind: 'notices',
        name: NOTICES_PATH,
        version: '',
        license: '',
        reason: 'is out of date; run node scripts/check-licenses.mjs --write',
      });
    }
  }

  if (violations.length > 0) {
    for (const violation of violations) {
      const at = violation.version ? `${violation.name}@${violation.version}` : violation.name;
      console.error(
        `license check: ${violation.kind} ${at} uses ${violation.license || '(unknown)'}: ${violation.reason}`,
      );
    }
    console.error(`license check failed with ${violations.length} issue(s)`);
    process.exit(1);
  }

  console.log(
    `license check passed: ${npmCheckedCount} npm packages checked against policy (${lockNames.size} in lockfile), ${rustCrates.length} Rust crates, ${fonts.length} bundled fonts, ${nativeComponents.length} bundled native components; notices match.`,
  );
}

if (process.argv[1] && resolve(process.argv[1]) === fileURLToPath(import.meta.url)) {
  main();
}
