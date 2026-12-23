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
import { dirname, join, relative, resolve } from 'node:path';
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

// The owner approved PDFium on 2026-12-22 for the pinned chromium/8218 release
// only. Change this constant only after a new owner review; the license check
// fails when the manifest release, version, archive, URL or SHA-256 changes.
export const PDFIUM_APPROVAL = {
  release: 'chromium/8218',
  version: '161.0.8218.0',
  targets: {
    'aarch64-apple-darwin': {
      archive: 'pdfium-mac-arm64.tgz',
      sha256: '2252fbdd084c6691da6b53629c2c512fcbe04cd20baae1eae3c4fb573e59f18f',
    },
    'x86_64-apple-darwin': {
      archive: 'pdfium-mac-x64.tgz',
      sha256: '29112f4f2ea351b8285ca62dacbcbd825f184f914cbe8486b1de4a4c85013082',
    },
    'x86_64-pc-windows-msvc': {
      archive: 'pdfium-win-x64.tgz',
      sha256: 'b2618ee0062c49b784d42457f8ec9a7fa600f2068f3a3da29abed81966eae6ec',
    },
  },
};

// Native components are only listed in notices once they are actually
// bundled. The PDFium files are the complete license set from the pinned
// archive; the Rust standard library notice is shipped separately.
const PDFIUM_LICENSE_FILES = [
  { path: 'LICENSE', spdx: 'MIT', label: 'pdfium-binaries packaging license', inline: true },
  { path: 'licenses/pdfium.txt', spdx: 'BSD-3-Clause AND Apache-2.0', label: 'PDFium license', inline: true },
  { path: 'licenses/abseil.txt', spdx: 'Apache-2.0', label: 'Abseil', inline: true },
  { path: 'licenses/agg23.txt', spdx: 'AGG-2.3', label: 'Anti-Grain Geometry 2.3', inline: true },
  { path: 'licenses/brotli.txt', spdx: 'MIT', label: 'Brotli', inline: true },
  { path: 'licenses/dragonbox-Apache2-LLVM.txt', spdx: 'Apache-2.0 WITH LLVM-exception', label: 'Dragonbox Apache-2.0 with LLVM exception', inline: true },
  { path: 'licenses/dragonbox-Boost.txt', spdx: 'BSL-1.0', label: 'Dragonbox Boost Software License 1.0', inline: true },
  { path: 'licenses/fast_float.txt', spdx: 'MIT', label: 'fast_float', inline: true },
  { path: 'licenses/freetype.txt', spdx: 'FTL', label: 'FreeType Project License', inline: true },
  { path: 'licenses/harfbuzz.txt', spdx: 'MIT', label: 'HarfBuzz (Old MIT)', inline: true },
  { path: 'licenses/highway.txt', spdx: 'Apache-2.0', label: 'Highway', inline: true },
  { path: 'licenses/icu.txt', spdx: 'Unicode-3.0', label: 'ICU', inline: true },
  { path: 'licenses/lcms.txt', spdx: 'MIT', label: 'Little CMS', inline: true },
  { path: 'licenses/libjpeg_turbo.ijg', spdx: 'IJG', label: 'Independent JPEG Group license', inline: true },
  { path: 'licenses/libjpeg_turbo.md', spdx: 'IJG AND BSD-3-Clause AND Zlib', label: 'libjpeg-turbo licenses', inline: true },
  { path: 'licenses/libopenjpeg.txt', spdx: 'BSD-2-Clause', label: 'OpenJPEG', inline: true },
  { path: 'licenses/libyuv.txt', spdx: 'BSD-3-Clause', label: 'libyuv', inline: true },
  { path: 'licenses/llvm-libc.txt', spdx: 'Apache-2.0 WITH LLVM-exception', label: 'LLVM libc', inline: true },
  { path: 'licenses/rust-library.html', spdx: 'Apache-2.0 OR MIT (with third-party notices)', label: 'Rust standard library copyright notices', inline: false },
  { path: 'licenses/simdutf.txt', spdx: 'MIT', label: 'simdutf', inline: true },
  { path: 'licenses/zlib.txt', spdx: 'Zlib', label: 'zlib', inline: true },
];

export const NATIVE_COMPONENTS = [
  {
    id: 'pdfium',
    name: 'PDFium',
    version: '161.0.8218.0 (bblanchon/pdfium-binaries chromium/8218)',
    license: 'BSD-3-Clause',
    included: true,
    packageDir: 'docs/licenses/native/pdfium',
    licenseFiles: PDFIUM_LICENSE_FILES,
    noticeNote:
      'PDFium is bundled only at the owner-approved pinned chromium/8218 release. FreeType, IJG, AGG-2.3, BSL-1.0 and Apache-2.0 WITH LLVM-exception are approved only as parts of PDFium and are not on the general allowlist; LGPL, GPL and MPL remain blocked. The Rust standard library notice ships separately and includes MPL-2.0 and LGPL-3.0+ entries; no trace of those crates was found in the shipped macOS arm64 or Windows x64 libraries, recorded as no trace found rather than proof.',
    credits: [
      'Portions of this software are based in part on the work of the FreeType Team (https://www.freetype.org).',
      'This software is based in part on the work of the Independent JPEG Group.',
    ],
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

export const NPM_REGISTRY = 'https://registry.npmjs.org/';

export function foreignNpmSources(lock) {
  return Object.entries(lock.packages ?? {})
    .filter(([key, entry]) => key !== '' && !entry.inBundle)
    .filter(([, entry]) => !String(entry.resolved ?? '').startsWith(NPM_REGISTRY))
    .map(([key, entry]) => ({ key, resolved: entry.resolved ?? '(none)' }));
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

function walkFiles(dir, base = dir, out = []) {
  for (const entry of readdirSync(dir, { withFileTypes: true })) {
    const full = join(dir, entry.name);
    if (entry.isDirectory()) {
      walkFiles(full, base, out);
    } else if (entry.isFile()) {
      out.push(relative(base, full).split('\\').join('/'));
    }
  }
  return out.sort();
}

export function collectIncludedNativeComponents(root, registry = NATIVE_COMPONENTS) {
  const included = [];
  for (const component of registry.filter((entry) => entry.included)) {
    if (Array.isArray(component.licenseFiles) && component.licenseFiles.length > 0) {
      if (!component.packageDir) {
        throw new Error(`${component.name} is marked included but has no license package directory`);
      }
      const packageRoot = join(root, component.packageDir);
      if (!existsSync(packageRoot)) {
        throw new Error(
          `${component.name} is marked included but its license directory is missing at ${component.packageDir}`,
        );
      }
      const actual = walkFiles(packageRoot);
      const expected = component.licenseFiles.map((entry) => entry.path).sort();
      const missing = expected.filter((entry) => !actual.includes(entry));
      const extra = actual.filter((entry) => !expected.includes(entry));
      if (missing.length > 0) {
        throw new Error(
          `${component.name} is marked included but its license text is missing at ${component.packageDir}/${missing[0]}`,
        );
      }
      if (extra.length > 0) {
        throw new Error(
          `${component.name} has unlisted license files in ${component.packageDir}: ${extra.join(', ')}`,
        );
      }
      const licenses = component.licenseFiles.map((entry) => {
        const displayPath = `${component.packageDir}/${entry.path}`;
        const raw = readFileSync(join(packageRoot, entry.path), 'utf8');
        if (raw.trim() === '') {
          throw new Error(`${component.name} license text is empty at ${displayPath}`);
        }
        return {
          ...entry,
          path: displayPath,
          archivePath: entry.path,
          licenseText: raw.replace(/\r\n/g, '\n').trim(),
        };
      });
      included.push({ ...component, licenses });
      continue;
    }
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

export function validatePdfiumApproval(manifest, approval = PDFIUM_APPROVAL) {
  if (!manifest || typeof manifest !== 'object') {
    throw new Error('PDFium manifest is missing');
  }
  if (manifest.release !== approval.release) {
    throw new Error(
      `PDFium release is "${manifest.release}", not the owner-approved "${approval.release}"; a new PDFium version needs a new license review.`,
    );
  }
  if (manifest.version !== approval.version) {
    throw new Error(
      `PDFium version is "${manifest.version}", not the owner-approved "${approval.version}"; a new PDFium version needs a new license review.`,
    );
  }
  const targets = manifest.targets && typeof manifest.targets === 'object' ? manifest.targets : {};
  const expectedTargets = Object.keys(approval.targets).sort();
  const actualTargets = Object.keys(targets).sort();
  if (JSON.stringify(actualTargets) !== JSON.stringify(expectedTargets)) {
    throw new Error(
      `PDFium build targets changed from the owner-approved ${approval.release} set; a new PDFium version needs a new license review.`,
    );
  }
  for (const target of expectedTargets) {
    const expected = approval.targets[target];
    const actual = targets[target] && typeof targets[target] === 'object' ? targets[target] : {};
    const expectedUrl = `https://github.com/bblanchon/pdfium-binaries/releases/download/${approval.release}/${expected.archive}`;
    if (
      actual.archive !== expected.archive ||
      actual.url !== expectedUrl ||
      actual.sha256 !== expected.sha256
    ) {
      throw new Error(
        `PDFium ${target} does not match the owner-approved ${approval.release} archive or SHA-256; a new PDFium version or checksum needs a new license review.`,
      );
    }
  }
  return true;
}

export function checkPdfiumPin(root, approval = PDFIUM_APPROVAL, registry = NATIVE_COMPONENTS) {
  const manifestPath = join(root, 'src-tauri', 'pdfium-checksums.json');
  let manifest;
  try {
    manifest = JSON.parse(readFileSync(manifestPath, 'utf8'));
  } catch (error) {
    throw new Error(`cannot read PDFium manifest ${manifestPath}: ${error.message}`);
  }
  validatePdfiumApproval(manifest, approval);
  const pdfium = registry.find((component) => component.id === 'pdfium');
  if (!pdfium || pdfium.included !== true) {
    throw new Error('PDFium must be marked included in the native component registry');
  }
  if (!pdfium.version.includes(approval.version) || !pdfium.version.includes(approval.release)) {
    throw new Error(
      `PDFium registry version "${pdfium.version}" does not match the approved ${approval.version} (${approval.release}) pin`,
    );
  }
  return manifest;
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
  const rootPackage = metadata.packages.find((pkg) => pkg.name === 'ligpit');
  const devDirect = new Set(
    (rootPackage?.dependencies ?? [])
      .filter((dep) => dep.kind === 'dev')
      .map((dep) => dep.name),
  );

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
      (name) => !devDirect.has(name) && !crates.some((crate) => crate.name === name),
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

// The Windows build carries two Microsoft files that no lockfile lists. Their
// licence texts are not in the Rust crates, so none is reproduced here.
export function webview2Notice(installMode) {
  if (installMode !== 'embedBootstrapper') return [];
  return [
    '## Microsoft WebView2',
    '',
    'The Windows version carries two files from Microsoft that are not covered by the licence of Ligpit:',
    '',
    '- The WebView2 bootstrapper, inside the installer. It is proprietary Microsoft software. It downloads the WebView2 Runtime from Microsoft when the PC does not have it.',
    '- The WebView2 loader, built into the app. It comes from Microsoft\'s WebView2 SDK by way of the `webview2-com-sys` crate. The MIT licence listed for that crate is not Microsoft\'s licence for the loader.',
    '',
    'Microsoft\'s licence for the loader, from its WebView2 SDK:',
    '',
    '```text',
    readFileSync(resolve(ROOT, 'docs/licenses/webview2-loader.txt'), 'utf8').trim(),
    '```',
    '',
    'The bootstrapper is given out under Microsoft\'s own terms, which are not included in this file.',
    '',
  ];
}

export function renderNotices({
  fonts = [],
  nativeComponents = [],
  rustCrates = [],
  npmPackages = [],
  webviewInstallMode = null,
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
      if (component.noticeNote) lines.push(component.noticeNote, '');
      if (Array.isArray(component.credits) && component.credits.length > 0) {
        lines.push('Credits:', '');
        for (const credit of component.credits) lines.push(`- ${credit}`);
        lines.push('');
      }
      if (Array.isArray(component.licenses) && component.licenses.length > 0) {
        for (const entry of component.licenses) {
          const spdx = entry.spdx ? ` — ${entry.spdx}` : '';
          if (entry.inline) {
            lines.push(
              `#### ${entry.label} (${entry.spdx || 'see text'}) — \`${entry.path}\``,
              '',
              entry.licenseText.trim(),
              '',
            );
          } else {
            lines.push(
              `#### ${entry.label}${spdx}`,
              '',
              `This notice ships separately at \`${entry.path}\` and is not repeated in this file.`,
              '',
            );
          }
        }
      } else if (component.licenseText) {
        lines.push(component.licenseText.trim(), '');
      }
    }
  }

  lines.push(...webview2Notice(webviewInstallMode));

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
  for (const { key, resolved } of foreignNpmSources(lock)) {
    violations.push({
      kind: 'npm',
      name: key,
      version: '',
      license: '(source)',
      reason: `comes from ${resolved}, not the npm registry`,
    });
  }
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

  try {
    checkPdfiumPin(ROOT);
  } catch (error) {
    violations.push({
      kind: 'native',
      name: 'PDFium approval',
      version: '',
      license: '',
      reason: error.message,
    });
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
    webviewInstallMode: JSON.parse(readFileSync(join(ROOT, 'src-tauri', 'tauri.conf.json'), 'utf8'))
      .bundle?.windows?.webviewInstallMode?.type,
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
