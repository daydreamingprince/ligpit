import test from 'node:test';
import assert from 'node:assert/strict';
import { mkdtempSync, mkdirSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { dirname, join, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';

import { checkVersion, isValidSemver } from './check-version.mjs';

const repoRoot = resolve(dirname(fileURLToPath(import.meta.url)), '..');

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
