import test from 'node:test';
import assert from 'node:assert/strict';
import { mkdtempSync, mkdirSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { spawnSync } from 'node:child_process';
import { tmpdir } from 'node:os';
import { dirname, join, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';

import { checkVersion, isValidSemver } from './check-version.mjs';

const repoRoot = resolve(dirname(fileURLToPath(import.meta.url)), '..');

function publicVersionFiles(version) {
  return {
    'README.md': `**Download version ${version}:** [Mac](https://github.com/daydreamingprince/ligpit/releases/download/v${version}/Ligpit_${version}_aarch64.dmg) · [Windows](https://github.com/daydreamingprince/ligpit/releases/download/v${version}/Ligpit_${version}_x64-setup.exe) · [SHA256SUMS.txt](https://github.com/daydreamingprince/ligpit/releases/download/v${version}/SHA256SUMS.txt)\n\n| Release | ${version}, an early preview. |\n\nThese are not in version ${version}.\n`,
    'docs/install.md': `Version ${version} is an early preview. The ${version} download does not run on Intel Macs.\n\n- Mac: \`Ligpit_${version}_aarch64.dmg\`\n- Windows: \`Ligpit_${version}_x64-setup.exe\`\n`,
    'site/public/index.html': `<p>Version ${version}, an early preview, unsigned.</p>\n<div><dt>Release</dt><dd><a href="/get/">${version}</a>, an early preview.</dd></div>\n`,
    'site/public/get/index.html': `<p>Version ${version} is out.</p>\n<a href="https://github.com/daydreamingprince/ligpit/releases/download/v${version}/Ligpit_${version}_aarch64.dmg">Mac</a>\n<a href="https://github.com/daydreamingprince/ligpit/releases/download/v${version}/Ligpit_${version}_x64-setup.exe">Windows</a>\n`,
    'site/public/help/index.html': `<p class="stamp">Version ${version}<small>early preview</small></p>\n<p class="note">These answers are for version ${version}, an early preview.</p>\n`,
    'site/check-get.mjs': `const files = ['Ligpit_${version}_aarch64.dmg', 'Ligpit_${version}_x64-setup.exe', 'SHA256SUMS.txt'];\nconst base = 'https://github.com/daydreamingprince/ligpit/releases/download/v${version}';\n`,
    '.github/ISSUE_TEMPLATE/bug.yml': `placeholder: "${version}"\n`,
    '.github/ISSUE_TEMPLATE/idea.yml': `placeholder: "${version}"\n`,
    'e2e/about.e2e.ts': `await expect(about).toContainText('Version ${version}');\nawait expect(news).toContainText('You have version ${version}');\n`,
  };
}

function writePublicVersionFiles(root, version, overrides = {}) {
  mkdirSync(join(root, 'docs'), { recursive: true });
  for (const [relative, text] of Object.entries({ ...publicVersionFiles(version), ...overrides })) {
    const path = join(root, relative);
    mkdirSync(join(path, '..'), { recursive: true });
    writeFileSync(path, text);
  }
}

function makeFixture(options = {}) {
  const baseVersion = options.baseVersion ?? '1.2.3';
  const {
    packageVersion = baseVersion,
    lockVersion = baseVersion,
    lockRootVersion = baseVersion,
    cargoVersion = baseVersion,
    cargoLockVersion = baseVersion,
    cargoLockLigpit = true,
    tauriVersion = baseVersion,
    changelog = null,
  } = options;

  const root = mkdtempSync(join(tmpdir(), 'ligpit-version-'));
  mkdirSync(join(root, 'src-tauri'), { recursive: true });

  writeFileSync(
    join(root, 'package.json'),
    `${JSON.stringify({ name: 'ligpit', version: packageVersion }, null, 2)}\n`,
  );
  writeFileSync(
    join(root, 'package-lock.json'),
    `${JSON.stringify(
      {
        name: 'ligpit',
        version: lockVersion,
        lockfileVersion: 3,
        packages: { '': { name: 'ligpit', version: lockRootVersion } },
      },
      null,
      2,
    )}\n`,
  );
  writeFileSync(
    join(root, 'src-tauri', 'Cargo.toml'),
    `[package]\nname = "ligpit"\nversion = "${cargoVersion}"\nlicense = "GPL-3.0-or-later"\n\n[dependencies]\nserde = "1.0"\n`,
  );
  const lockEntries = [
    'version = 4\n',
    '[[package]]\nname = "serde"\nversion = "9.9.9"\n',
  ];
  if (cargoLockLigpit) {
    lockEntries.push(
      `[[package]]\nname = "ligpit"\nversion = "${cargoLockVersion}"\ndependencies = [\n "serde",\n]\n`,
    );
  }
  writeFileSync(join(root, 'src-tauri', 'Cargo.lock'), lockEntries.join('\n'));
  writeFileSync(
    join(root, 'src-tauri', 'tauri.conf.json'),
    `${JSON.stringify({ productName: 'Ligpit', version: tauriVersion }, null, 2)}\n`,
  );
  if (changelog !== null) {
    writeFileSync(join(root, 'CHANGELOG.md'), changelog);
  }
  writePublicVersionFiles(root, baseVersion);
  return root;
}

function withFixture(options, run) {
  const root = makeFixture(options);
  try {
    return run(root);
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
}

function assertFails(result, pattern) {
  assert.equal(result.ok, false, `expected failure, got ${JSON.stringify(result)}`);
  assert.match(result.errors.join('\n'), pattern);
}

test('accepts matching versions without a tag', () => {
  withFixture({}, (root) => {
    const result = checkVersion(root);
    assert.equal(result.ok, true, result.errors.join('\n'));
    assert.equal(result.version, '1.2.3');
  });
});

test('accepts matching prerelease versions', () => {
  withFixture({ baseVersion: '1.2.3-rc.1' }, (root) => {
    const result = checkVersion(root);
    assert.equal(result.ok, true, result.errors.join('\n'));
  });
});

test('fails when package.json differs', () => {
  withFixture({ packageVersion: '1.2.4' }, (root) => {
    assertFails(checkVersion(root), /expected 1\.2\.4 to match package\.json/);
  });
});

test('fails when the top-level package-lock version differs', () => {
  withFixture({ lockVersion: '1.2.4' }, (root) => {
    assertFails(checkVersion(root), /package-lock\.json.*1\.2\.4/);
  });
});

test('fails when the root package-lock entry differs', () => {
  withFixture({ lockRootVersion: '1.2.4' }, (root) => {
    assertFails(checkVersion(root), /package-lock\.json.*packages\[""\].*1\.2\.4/);
  });
});

test('fails when Cargo.toml differs', () => {
  withFixture({ cargoVersion: '1.2.4' }, (root) => {
    assertFails(checkVersion(root), /Cargo\.toml.*1\.2\.4/);
  });
});

test('fails when the ligpit Cargo.lock entry differs', () => {
  withFixture({ cargoLockVersion: '1.2.4' }, (root) => {
    assertFails(checkVersion(root), /Cargo\.lock.*ligpit.*1\.2\.4/);
  });
});

test('fails when Cargo.lock has no ligpit entry', () => {
  withFixture({ cargoLockLigpit: false }, (root) => {
    assertFails(checkVersion(root), /Cargo\.lock.*ligpit.*missing/);
  });
});

test('fails when tauri.conf.json differs', () => {
  withFixture({ tauriVersion: '1.2.4' }, (root) => {
    assertFails(checkVersion(root), /tauri\.conf\.json.*1\.2\.4/);
  });
});

test('fails on an invalid semantic version even when files agree', () => {
  withFixture({ packageVersion: '1.2' }, (root) => {
    assertFails(checkVersion(root), /not a valid semantic version/);
  });
});

test('accepts a matching tag and changelog entry', () => {
  withFixture(
    { changelog: '# Changelog\n\n## [1.2.3] - 2026-12-22\n\n### Added\n\n- Start.\n' },
    (root) => {
      const result = checkVersion(root, { tag: 'v1.2.3' });
      assert.equal(result.ok, true, result.errors.join('\n'));
    },
  );
});

test('accepts a matching prerelease tag and prerelease changelog entry', () => {
  withFixture(
    {
      baseVersion: '1.2.3-rc.1',
      changelog: '# Changelog\n\n## [1.2.3-rc.1] - 2026-12-22\n',
    },
    (root) => {
      const result = checkVersion(root, { tag: 'v1.2.3-rc.1' });
      assert.equal(result.ok, true, result.errors.join('\n'));
    },
  );
});

test('fails when the tag does not match the version', () => {
  withFixture({ changelog: '# Changelog\n\n## [1.2.3] - 2026-12-22\n' }, (root) => {
    assertFails(checkVersion(root, { tag: 'v1.2.4' }), /tag v1\.2\.4.*1\.2\.3/);
  });
});

test('rejects a tag without a leading v', () => {
  withFixture({}, (root) => {
    assertFails(checkVersion(root, { tag: '1.2.3' }), /tag.*start with "v"/);
  });
});

test('rejects a tag that is not a valid semantic version', () => {
  withFixture({}, (root) => {
    assertFails(checkVersion(root, { tag: 'v1.2' }), /tag.*valid semantic version/);
  });
});

test('with a tag, fails when CHANGELOG.md has no entry for the version', () => {
  withFixture({ changelog: '# Changelog\n\n## [1.2.2] - 2026-12-01\n' }, (root) => {
    assertFails(checkVersion(root, { tag: 'v1.2.3' }), /CHANGELOG\.md.*1\.2\.3/);
  });
});

test('with a tag, fails when CHANGELOG.md is missing', () => {
  withFixture({}, (root) => {
    assertFails(checkVersion(root, { tag: 'v1.2.3' }), /CHANGELOG\.md.*missing/);
  });
});

test('without a tag, accepts a valid CHANGELOG.md', () => {
  withFixture(
    { changelog: '# Changelog\n\n## [9.9.9] - 2026-12-22\n\n### Added\n\n- Something.\n' },
    (root) => {
      assert.equal(checkVersion(root).ok, true);
    },
  );
});

test('without a tag, accepts a missing CHANGELOG.md', () => {
  withFixture({}, (root) => {
    assert.equal(checkVersion(root).ok, true);
  });
});

test('without a tag, fails when CHANGELOG.md is badly formed', () => {
  withFixture({ changelog: '# Changelog\n\n## [9.9.9]\n' }, (root) => {
    assertFails(checkVersion(root), /CHANGELOG\.md.*line 3.*date/);
  });
});

test('with a tag, fails when CHANGELOG.md is badly formed', () => {
  withFixture({ changelog: '# Changelog\n\n## [1.2.3] - 2026-13-01\n' }, (root) => {
    assertFails(checkVersion(root, { tag: 'v1.2.3' }), /CHANGELOG\.md.*line 3.*date/);
  });
});

test('fails cleanly on malformed JSON', () => {
  withFixture({}, (root) => {
    writeFileSync(join(root, 'src-tauri', 'tauri.conf.json'), '{ not json');
    assertFails(checkVersion(root), /tauri\.conf\.json.*valid JSON/);
  });
});

test('semantic version validation follows SemVer 2.0.0', () => {
  for (const valid of ['0.1.0', '1.2.3', '1.0.0-alpha', '1.0.0-alpha.1', '1.0.0+build.5']) {
    assert.equal(isValidSemver(valid), true, valid);
  }
  for (const invalid of ['', '1', '1.2', '01.2.3', '1.2.3-', 'v1.2.3', '1.2.3.4']) {
    assert.equal(isValidSemver(invalid), false, invalid);
  }
});

test('the repository versions agree', () => {
  const result = checkVersion(repoRoot);
  assert.equal(result.ok, true, result.errors.join('\n'));
});


test('fails when README, docs, site, help, issue templates or e2e still carry another version', () => {
  const paths = [
    'README.md',
    'docs/install.md',
    'site/public/index.html',
    'site/public/get/index.html',
    'site/public/help/index.html',
    'site/check-get.mjs',
    '.github/ISSUE_TEMPLATE/bug.yml',
    '.github/ISSUE_TEMPLATE/idea.yml',
    'e2e/about.e2e.ts',
  ];
  for (const stalePath of paths) {
    withFixture({}, (root) => {
      writePublicVersionFiles(root, '1.2.3', { [stalePath]: 'Version 0.9.9 here\nLigpit_0.9.9_aarch64.dmg\n' });
      assertFails(checkVersion(root), new RegExp(stalePath.replace(/[.*+?^${}()|[\]\\]/g, '\\$&')));
    });
  }
});

test('set-version changes every version place and leaves CHANGELOG.md alone', async () => {
  const { setVersion } = await import('./set-version.mjs');
  const { root, cleanup } = (() => {
    const dir = makeFixture({ changelog: '# Changelog\n\n## [Unreleased]\n\n### Added\n\n- One.\n' });
    return { root: dir, cleanup: () => rmSync(dir, { recursive: true, force: true }) };
  })();
  try {
    const result = setVersion(root, '0.2.0');
    assert.equal(result.from, '1.2.3');
    assert.equal(result.to, '0.2.0');
    for (const [relative, expected] of [
      ['package.json', '"version": "0.2.0"'],
      ['package-lock.json', '"version": "0.2.0"'],
      ['src-tauri/Cargo.toml', 'version = "0.2.0"'],
      ['src-tauri/Cargo.lock', 'name = "ligpit"\nversion = "0.2.0"'],
      ['src-tauri/tauri.conf.json', '"version": "0.2.0"'],
      ['README.md', 'v0.2.0/Ligpit_0.2.0_aarch64.dmg'],
      ['docs/install.md', 'Ligpit_0.2.0_x64-setup.exe'],
      ['site/public/index.html', 'Version 0.2.0'],
      ['site/public/get/index.html', 'Ligpit_0.2.0_aarch64.dmg'],
      ['site/public/help/index.html', 'for version 0.2.0'],
      ['site/check-get.mjs', 'Ligpit_0.2.0_x64-setup.exe'],
      ['.github/ISSUE_TEMPLATE/bug.yml', 'placeholder: "0.2.0"'],
      ['.github/ISSUE_TEMPLATE/idea.yml', 'placeholder: "0.2.0"'],
      ['e2e/about.e2e.ts', "Version 0.2.0"],
    ]) {
      assert.ok(readFileSync(join(root, relative), 'utf8').includes(expected), `${relative} has ${expected}`);
    }
    assert.doesNotMatch(readFileSync(join(root, 'README.md'), 'utf8'), /1\.2\.3/);
    assert.equal(readFileSync(join(root, 'CHANGELOG.md'), 'utf8'), '# Changelog\n\n## [Unreleased]\n\n### Added\n\n- One.\n');
    const check = checkVersion(root);
    assert.equal(check.ok, true, check.errors.join('\n'));
    assert.equal(check.version, '0.2.0');
    assert.throws(() => setVersion(root, 'not-a-version'), /valid semantic version|not a valid/);
  } finally {
    cleanup();
  }
});

test('set-version changes only the version line of the Tauri config', async () => {
  const { setVersion } = await import('./set-version.mjs');
  withFixture({ changelog: '# Changelog\n\n## [Unreleased]\n\n### Added\n\n- One.\n' }, (root) => {
    const config = join(root, 'src-tauri', 'tauri.conf.json');
    const before = '{\n  "version": "1.2.3",\n  "capabilities": ["default"],\n  "size": { "width": 660 }\n}\n';
    writeFileSync(config, before);
    setVersion(root, '0.2.0');
    assert.equal(readFileSync(config, 'utf8'), before.replace('1.2.3', '0.2.0'));
  });
});

test('the set-version command works on a copy through its CLI', () => {
  withFixture({ changelog: '# Changelog\n\n## [Unreleased]\n\n### Added\n\n- One.\n' }, (root) => {
    const script = join(repoRoot, 'scripts', 'set-version.mjs');
    const result = spawnSync(process.execPath, [script, '--root', root, '0.2.0'], { encoding: 'utf8' });
    assert.equal(result.status, 0, result.stderr);
    assert.match(result.stdout, /0\.2\.0/);
    assert.equal(checkVersion(root).version, '0.2.0');
  });
});
