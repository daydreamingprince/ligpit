import test from 'node:test';
import assert from 'node:assert/strict';
import { mkdtempSync, mkdirSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { dirname, join, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';

import {
  NATIVE_COMPONENTS,
  PDFIUM_APPROVAL,
  checkPdfiumPin,
  collectIncludedNativeComponents,
  foreignNpmSources,
  isBundledFontPackage,
  isPackageRequiredForPolicy,
  renderNotices,
  validatePackageLicense,
  validatePdfiumApproval,
  webview2Notice,
} from './check-licenses.mjs';

const REPO_ROOT = resolve(dirname(fileURLToPath(import.meta.url)), '..');

const APPROVED_EXCEPTIONS = [
  ['option-ext', 'MPL-2.0'],
  ['cssparser', 'MPL-2.0'],
  ['cssparser-macros', 'MPL-2.0'],
  ['dtoa-short', 'MPL-2.0'],
  ['selectors', 'MPL-2.0'],
  ['lightningcss', 'MPL-2.0'],
  ['lightningcss-darwin-arm64', 'MPL-2.0'],
  ['lightningcss-win32-x64-msvc', 'MPL-2.0'],
  ['lru-cache', 'BlueOak-1.0.0'],
];

function escapeRegExp(text) {
  return text.replace(/[.*+?^${}()|[\]\\]/g, '\\$&');
}

test('GPL license fails', () => {
  const result = validatePackageLicense({
    name: 'copyleft-lib',
    version: '1.0.0',
    license: 'GPL-3.0-or-later',
  });
  assert.equal(result.ok, false);
  assert.match(result.reason, /GPL-3\.0-or-later/);
});

test('AGPL and standalone LGPL licenses fail', () => {
  for (const license of ['AGPL-3.0-only', 'LGPL-2.1-or-later']) {
    const result = validatePackageLicense({
      name: 'copyleft-lib',
      version: '1.0.0',
      license,
    });
    assert.equal(result.ok, false, license);
  }
});

test('MPL-2.0 license fails', () => {
  const result = validatePackageLicense({
    name: 'mpl-package',
    version: '1.0.0',
    license: 'MPL-2.0',
  });
  assert.equal(result.ok, false);
  assert.match(result.reason, /MPL-2\.0/);
});

test('MIT license passes', () => {
  const result = validatePackageLicense({
    name: 'mit-package',
    version: '1.0.0',
    license: 'MIT',
  });
  assert.equal(result.ok, true, result.reason);
});

test('missing license fails', () => {
  for (const license of [undefined, null, '', '   ']) {
    const result = validatePackageLicense({
      name: 'unlicensed-package',
      version: '1.0.0',
      license,
    });
    assert.equal(result.ok, false);
    assert.match(result.reason, /missing license/i);
  }
});

test('OFL-1.1 is rejected for a non-font package', () => {
  const result = validatePackageLicense({
    name: 'not-a-font',
    version: '1.0.0',
    license: 'OFL-1.1',
  });
  assert.equal(result.ok, false);
  assert.match(result.reason, /OFL-1\.1/);
});

test('OFL-1.1 is allowed for a bundled font package', () => {
  assert.equal(isBundledFontPackage('@ibm/plex-sans'), true);
  assert.equal(isBundledFontPackage('@ibm/plex-mono'), true);
  assert.equal(isBundledFontPackage('some-code-package'), false);

  const result = validatePackageLicense({
    name: '@ibm/plex-sans',
    version: '2.0.0',
    license: 'OFL-1.1',
  });
  assert.equal(result.ok, true, result.reason);
});

test('each owner-approved package and license pair passes', () => {
  for (const [name, license] of APPROVED_EXCEPTIONS) {
    const result = validatePackageLicense({ name, version: '1.0.0', license });
    assert.equal(result.ok, true, `${name} ${license}: ${result.reason}`);
  }
});

test('unlisted MPL-2.0 and BlueOak-1.0.0 packages fail', () => {
  for (const license of ['MPL-2.0', 'BlueOak-1.0.0']) {
    const result = validatePackageLicense({
      name: 'unlisted-package',
      version: '1.0.0',
      license,
    });
    assert.equal(result.ok, false, license);
    assert.match(result.reason, new RegExp(escapeRegExp(license)));
  }
});

test('an approved package with another denied license fails', () => {
  const cases = [
    ['option-ext', 'GPL-3.0-or-later'],
    ['cssparser', 'GPL-3.0-or-later'],
    ['lightningcss', 'BlueOak-1.0.0'],
    ['lightningcss-darwin-arm64', 'GPL-3.0-or-later'],
    ['lightningcss-win32-x64-msvc', 'GPL-3.0-or-later'],
    ['lru-cache', 'MPL-2.0'],
  ];
  for (const [name, license] of cases) {
    const result = validatePackageLicense({ name, version: '1.0.0', license });
    assert.equal(result.ok, false, `${name} ${license} should fail`);
  }
});

test('policy files pair Rust MPL-2.0 exceptions and keep them out of allowlists', () => {
  const deny = readFileSync(join(REPO_ROOT, 'deny.toml'), 'utf8');
  const about = readFileSync(join(REPO_ROOT, 'about.toml'), 'utf8');
  for (const [crate, license] of APPROVED_EXCEPTIONS.filter(([, lic]) => lic === 'MPL-2.0')) {
    if (crate.startsWith('lightningcss')) continue;
    assert.match(
      deny,
      new RegExp(`crate = "${escapeRegExp(crate)}",\\s*allow = \\["${escapeRegExp(license)}"\\]`),
      `deny.toml exception for ${crate}`,
    );
    assert.match(
      about,
      new RegExp(`\\[${escapeRegExp(crate)}\\][\\s\\S]*?accepted = \\["${escapeRegExp(license)}"\\]`),
      `about.toml exception for ${crate}`,
    );
  }
  const denyAllow = /\[licenses\][\s\S]*?allow = \[([\s\S]*?)\]/.exec(deny)?.[1] ?? '';
  assert.doesNotMatch(denyAllow, /MPL-2\.0|BlueOak-1\.0\.0/);
  const aboutGlobal = about.split(/^\s*\[/m)[0];
  assert.doesNotMatch(aboutGlobal, /MPL-2\.0|BlueOak-1\.0\.0/);
});

test('npm policy scope follows the supported targets on every OS', () => {
  assert.equal(isPackageRequiredForPolicy({ name: 'lightningcss' }), true);
  assert.equal(isPackageRequiredForPolicy({ name: 'lru-cache' }), true);
  assert.equal(
    isPackageRequiredForPolicy({
      name: 'lightningcss-darwin-arm64',
      os: ['darwin'],
      cpu: ['arm64'],
    }),
    true,
  );
  assert.equal(
    isPackageRequiredForPolicy({
      name: 'lightningcss-win32-x64-msvc',
      os: ['win32'],
      cpu: ['x64'],
    }),
    true,
  );
  for (const entry of [
    { name: 'linux-x64', os: ['linux'], cpu: ['x64'] },
    { name: 'linux-arm64', os: ['linux'], cpu: ['arm64'] },
    { name: 'darwin-x64', os: ['darwin'], cpu: ['x64'] },
    { name: 'win32-arm64', os: ['win32'], cpu: ['arm64'] },
    { name: 'android', os: ['android'], cpu: ['arm64'] },
    { name: 'freebsd', os: ['freebsd'], cpu: ['x64'] },
  ]) {
    assert.equal(isPackageRequiredForPolicy(entry), false, entry.name);
  }
});

test('notices state where to get option-ext source for the exact version', () => {
  const crate = {
    name: 'option-ext',
    version: '0.2.0',
    license: 'MPL-2.0',
    repository: 'https://github.com/soc/option-ext.git',
    licenses: [
      {
        id: 'MPL-2.0',
        name: 'Mozilla Public License 2.0',
        text: 'Mozilla Public License Version 2.0 full text',
        hash: 'h',
      },
    ],
  };
  const notices = renderNotices({ rustCrates: [crate] });
  assert.match(notices, /https:\/\/crates\.io\/crates\/option-ext\/0\.2\.0/);
  assert.match(notices, /https:\/\/crates\.io\/api\/v1\/crates\/option-ext\/0\.2\.0\/download/);
  assert.match(notices, /Mozilla Public License Version 2\.0 full text/);
  assert.equal(notices, renderNotices({ rustCrates: [crate] }));
});

test('allowed OR expressions pass and AND with a denied license fails', () => {
  assert.equal(
    validatePackageLicense({
      name: 'dual',
      version: '1.0.0',
      license: 'Apache-2.0 OR MIT',
    }).ok,
    true,
  );
  assert.equal(
    validatePackageLicense({
      name: 'mixed',
      version: '1.0.0',
      license: 'MIT AND GPL-3.0-only',
    }).ok,
    false,
  );
});

test('only included native components are rendered in notices', () => {
  assert.equal(NATIVE_COMPONENTS.length > 0, true);
  const includedNow = NATIVE_COMPONENTS.filter((component) => component.included).map((component) => component.id);
  assert.deepEqual(includedNow, ['pdfium']);
  for (const id of ['tesseract', 'leptonica', 'tessdata_fast']) {
    const component = NATIVE_COMPONENTS.find((entry) => entry.id === id);
    assert.equal(component.included, false, `${id} is not bundled yet`);
  }

  const root = mkdtempSync(join(tmpdir(), 'ligpit-notices-'));
  try {
    mkdirSync(join(root, 'native'), { recursive: true });
    writeFileSync(join(root, 'native', 'tess.txt'), 'Apache License 2.0 text\n');
    const registry = [
      {
        name: 'PDFium',
        version: 'chromium/8218',
        license: 'BSD-3-Clause',
        included: false,
        licenseFile: 'native/pdfium.txt',
      },
      {
        name: 'Tesseract',
        version: '5.5.6',
        license: 'Apache-2.0',
        included: true,
        licenseFile: 'native/tess.txt',
      },
    ];
    const included = collectIncludedNativeComponents(root, registry);
    assert.equal(included.length, 1);
    assert.equal(included[0].name, 'Tesseract');

    const notices = renderNotices({
      fonts: [],
      nativeComponents: included,
      rustCrates: [],
      npmPackages: [],
    });
    assert.match(notices, /Tesseract/);
    assert.doesNotMatch(notices, /PDFium/);
    assert.match(notices, /Apache License 2\.0 text/);
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
});

test('including a native component without its license text fails', () => {
  const root = mkdtempSync(join(tmpdir(), 'ligpit-notices-'));
  try {
    const registry = [
      {
        name: 'PDFium',
        version: 'chromium/8218',
        license: 'BSD-3-Clause',
        included: true,
        licenseFile: 'native/missing.txt',
      },
    ];
    assert.throws(
      () => collectIncludedNativeComponents(root, registry),
      /PDFium.*license text/,
    );
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
});

test('PDFium-only licenses still fail for ordinary dependencies', () => {
  for (const license of [
    'FTL',
    'IJG',
    'AGG-2.3',
    'BSL-1.0',
    'Apache-2.0 WITH LLVM-exception',
  ]) {
    const result = validatePackageLicense({
      name: 'ordinary-package',
      version: '1.0.0',
      license,
    });
    assert.equal(result.ok, false, `${license} must not pass for an ordinary package`);
  }
  const deny = readFileSync(join(REPO_ROOT, 'deny.toml'), 'utf8');
  const about = readFileSync(join(REPO_ROOT, 'about.toml'), 'utf8');
  for (const license of ['FTL', 'IJG', 'AGG-2.3', 'BSL-1.0', 'LLVM-exception']) {
    assert.doesNotMatch(deny, new RegExp(escapeRegExp(license)));
    assert.doesNotMatch(about, new RegExp(escapeRegExp(license)));
  }
});

test('PDFium approval rejects a changed release, version, target or checksum', () => {
  const manifest = JSON.parse(
    readFileSync(join(REPO_ROOT, 'src-tauri', 'pdfium-checksums.json'), 'utf8'),
  );
  assert.equal(validatePdfiumApproval(manifest), true);
  assert.ok(checkPdfiumPin(REPO_ROOT));

  const mutations = [
    ['release', (value) => ({ ...value, release: 'chromium/9999' }), /new PDFium version needs a new license review/],
    ['version', (value) => ({ ...value, version: '999.0.0.0' }), /new PDFium version needs a new license review/],
    [
      'checksum',
      (value) => ({
        ...value,
        targets: {
          ...value.targets,
          'aarch64-apple-darwin': {
            ...value.targets['aarch64-apple-darwin'],
            sha256: '0'.repeat(64),
          },
        },
      }),
      /new PDFium version or checksum needs a new license review/,
    ],
    [
      'url',
      (value) => ({
        ...value,
        targets: {
          ...value.targets,
          'aarch64-apple-darwin': {
            ...value.targets['aarch64-apple-darwin'],
            url: 'https://example.com/pdfium-mac-arm64.tgz',
          },
        },
      }),
      /new PDFium version or checksum needs a new license review/,
    ],
    [
      'targets',
      (value) => ({
        ...value,
        targets: {
          ...value.targets,
          'x86_64-unknown-linux-gnu': value.targets['aarch64-apple-darwin'],
        },
      }),
      /new PDFium version needs a new license review/,
    ],
  ];
  for (const [name, mutate, expected] of mutations) {
    assert.throws(
      () => validatePdfiumApproval(mutate(manifest)),
      expected,
      `${name} change should need review`,
    );
  }
});

test('bundled PDFium license files are complete, credited and keep the Rust notice separate', () => {
  const [pdfium] = collectIncludedNativeComponents(REPO_ROOT);
  assert.equal(pdfium.id, 'pdfium');
  assert.equal(pdfium.licenses.length, 21);
  assert.ok(pdfium.credits.some((credit) => /FreeType Team/.test(credit)));
  assert.ok(pdfium.credits.some((credit) => /Independent JPEG Group/.test(credit)));
  const notices = renderNotices({
    nativeComponents: [pdfium],
    rustCrates: [],
    npmPackages: [],
  });
  assert.match(notices, /Redistribution and use in source and binary forms/);
  assert.match(notices, /The FreeType Project LICENSE/);
  assert.match(notices, /Independent JPEG Group/);
  assert.match(notices, /Licensed under the Apache License/);
  assert.match(notices, /PDFium is bundled only at the owner-approved pinned chromium\/8218 release/);
  assert.match(notices, /docs\/licenses\/native\/pdfium\/licenses\/rust-library\.html/);
  assert.doesNotMatch(notices, /Copyright notices for The Rust Standard Library/);
  assert.doesNotMatch(notices, /GNU LESSER GENERAL PUBLIC LICENSE/);
});

test('a missing or extra PDFium archive license file fails the check', () => {
  const root = mkdtempSync(join(tmpdir(), 'ligpit-pdfium-'));
  try {
    mkdirSync(join(root, 'pkg'), { recursive: true });
    writeFileSync(join(root, 'pkg', 'LICENSE'), 'license text\n');
    const component = {
      id: 'pdfium',
      name: 'PDFium',
      version: '161.0.8218.0',
      license: 'BSD-3-Clause',
      included: true,
      packageDir: 'pkg',
      licenseFiles: [{ path: 'LICENSE', inline: true }],
    };
    const collected = collectIncludedNativeComponents(root, [component]);
    assert.equal(collected[0].licenses.length, 1);

    writeFileSync(join(root, 'pkg', 'extra.txt'), 'not from the archive\n');
    assert.throws(
      () => collectIncludedNativeComponents(root, [component]),
      /unlisted license files/,
    );
    rmSync(join(root, 'pkg', 'extra.txt'));
    rmSync(join(root, 'pkg', 'LICENSE'));
    assert.throws(
      () => collectIncludedNativeComponents(root, [component]),
      /license directory is missing|license text is missing/,
    );
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
});

test('npm packages from anywhere but the registry fail', () => {
  const lock = {
    packages: {
      '': { name: 'app' },
      'node_modules/ok': { resolved: 'https://registry.npmjs.org/ok/-/ok-1.0.0.tgz' },
      'node_modules/git': { resolved: 'git+ssh://git@example.invalid/x/y.git#abc' },
      'node_modules/url': { resolved: 'https://registry.npmjs.org.example.invalid/z.tgz' },
      'node_modules/link': { link: true, resolved: '../elsewhere' },
    },
  };
  assert.deepEqual(
    foreignNpmSources(lock).map((found) => found.key),
    ['node_modules/git', 'node_modules/url', 'node_modules/link'],
  );
});

test('the committed lockfile uses only the npm registry', () => {
  const lock = JSON.parse(readFileSync(join(REPO_ROOT, 'package-lock.json'), 'utf8'));
  assert.deepEqual(foreignNpmSources(lock), []);
});

test('Rust dependencies may only come from crates.io', () => {
  const deny = readFileSync(join(REPO_ROOT, 'deny.toml'), 'utf8');
  const sources = deny.split(/^\[sources\]\s*$/m)[1] ?? '';
  assert.match(sources, /^unknown-registry = "deny"$/m);
  assert.match(sources, /^unknown-git = "deny"$/m);
  assert.match(
    sources,
    /^allow-registry = \["https:\/\/github\.com\/rust-lang\/crates\.io-index"\]$/m,
  );
  const licenses = readFileSync(
    join(REPO_ROOT, '.github', 'workflows', 'licenses.yml'),
    'utf8',
  );
  assert.match(licenses, /cargo deny --manifest-path src-tauri\/Cargo\.toml check sources/);
});

test('notices name the WebView2 bootstrapper when the installer embeds it', () => {
  const config = JSON.parse(readFileSync(join(REPO_ROOT, 'src-tauri', 'tauri.conf.json'), 'utf8'));
  const section = webview2Notice(config.bundle.windows.webviewInstallMode.type).join('\n');
  assert.match(section, /WebView2 bootstrapper/);
  assert.match(section, /WebView2 loader/);
  const notices = readFileSync(join(REPO_ROOT, 'docs', 'licenses', 'THIRD_PARTY_NOTICES.md'), 'utf8');
  assert.ok(notices.includes(section), 'the committed notices need the WebView2 section');
  assert.deepEqual(webview2Notice('downloadBootstrapper'), []);
});

test('bundle license checker compares installed notices and PDFium files with the source tree', async () => {
  const { compareBundleLicenses } = await import('./check-bundle-licenses.mjs');
  const root = mkdtempSync(join(tmpdir(), 'ligpit-bundle-license-root-'));
  const installed = mkdtempSync(join(tmpdir(), 'ligpit-bundle-license-installed-'));
  try {
    writeFileSync(join(root, 'LICENSE'), 'Ligpit license\n');
    mkdirSync(join(root, 'docs', 'licenses', 'native', 'pdfium', 'licenses'), { recursive: true });
    writeFileSync(join(root, 'docs', 'licenses', 'THIRD_PARTY_NOTICES.md'), 'Third party notices\n');
    writeFileSync(join(root, 'docs', 'licenses', 'native', 'pdfium', 'LICENSE'), 'PDFium packaging\n');
    writeFileSync(join(root, 'docs', 'licenses', 'native', 'pdfium', 'licenses', 'pdfium.txt'), 'PDFium license\n');

    mkdirSync(join(installed, 'pdfium', 'licenses'), { recursive: true });
    writeFileSync(join(installed, 'LICENSE'), 'Ligpit license\n');
    writeFileSync(join(installed, 'THIRD_PARTY_NOTICES.md'), 'Third party notices\n');
    writeFileSync(join(installed, 'pdfium', 'LICENSE'), 'PDFium packaging\n');
    writeFileSync(join(installed, 'pdfium', 'licenses', 'pdfium.txt'), 'PDFium license\n');
    const ok = compareBundleLicenses(installed, { root });
    assert.equal(ok.ok, true, ok.errors.join('\n'));
    assert.equal(ok.files.length, 4);

    writeFileSync(join(installed, 'THIRD_PARTY_NOTICES.md'), 'Old notices\n');
    assert.match(compareBundleLicenses(installed, { root }).errors.join('\n'), /THIRD_PARTY_NOTICES\.md/);
    writeFileSync(join(installed, 'THIRD_PARTY_NOTICES.md'), 'Third party notices\n');

    writeFileSync(join(installed, 'pdfium', 'licenses', 'pdfium.txt'), 'Changed\n');
    assert.match(compareBundleLicenses(installed, { root }).errors.join('\n'), /pdfium\/licenses\/pdfium\.txt/);
    rmSync(join(installed, 'pdfium', 'licenses', 'pdfium.txt'));
    writeFileSync(join(installed, 'extra.txt'), 'extra\n');
    const bad = compareBundleLicenses(installed, { root });
    assert.equal(bad.ok, false);
    assert.match(bad.errors.join('\n'), /pdfium\/licenses\/pdfium\.txt/);
    assert.match(bad.errors.join('\n'), /extra\.txt/);
  } finally {
    rmSync(root, { recursive: true, force: true });
    rmSync(installed, { recursive: true, force: true });
  }
});
