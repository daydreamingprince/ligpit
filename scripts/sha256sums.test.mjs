import test from 'node:test';
import assert from 'node:assert/strict';
import { mkdtempSync, mkdirSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { createHash } from 'node:crypto';
import { spawnSync } from 'node:child_process';
import { tmpdir } from 'node:os';
import { dirname, join, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';

import {
  Sha256SumsError,
  verifySha256Sums,
  writeSha256Sums,
} from './sha256sums.mjs';

const repoRoot = resolve(dirname(fileURLToPath(import.meta.url)), '..');
const script = join(repoRoot, 'scripts', 'sha256sums.mjs');

const HELLO_SHA256 = '5891b5b522d5df086d0ff0b110fbd9d21bb4fc7163af34d08286a2e846f6be03';
const WORLD_SHA256 = 'e258d248fda94c63753607f7c4494ee0fcbe92f1a76bfdac795c9d84101eb317';

function withDir(run) {
  const dir = mkdtempSync(join(tmpdir(), 'ligpit-sums-'));
  try {
    return run(dir);
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
}

test('writes sorted two-space SHA256 sums and skips the output file', () => {
  withDir((dir) => {
    writeFileSync(join(dir, 'b.txt'), 'hello\n');
    writeFileSync(join(dir, 'a.txt'), 'world\n');
    mkdirSync(join(dir, 'sub'));
    writeFileSync(join(dir, 'sub', 'c.txt'), 'hello\n');

    const result = writeSha256Sums(dir);
    assert.equal(result.entries, 3);

    assert.equal(
      readFileSync(join(dir, 'SHA256SUMS.txt'), 'utf8'),
      `${WORLD_SHA256}  a.txt\n${HELLO_SHA256}  b.txt\n${HELLO_SHA256}  sub/c.txt\n`,
    );

    writeFileSync(join(dir, 'd.txt'), 'world\n');
    const second = writeSha256Sums(dir);
    assert.equal(second.entries, 4);
    assert.equal(
      readFileSync(join(dir, 'SHA256SUMS.txt'), 'utf8'),
      `${WORLD_SHA256}  a.txt\n${HELLO_SHA256}  b.txt\n${WORLD_SHA256}  d.txt\n${HELLO_SHA256}  sub/c.txt\n`,
    );
  });
});

test('uses a custom output path and excludes it from the sum list', () => {
  withDir((dir) => {
    writeFileSync(join(dir, 'app.dmg'), 'hello\n');
    const out = join(dir, 'custom-sums.txt');
    const result = writeSha256Sums(dir, { output: out });
    assert.equal(result.output, out);
    assert.equal(readFileSync(out, 'utf8'), `${HELLO_SHA256}  app.dmg\n`);
  });
});

test('refuses an empty folder instead of writing an empty checksum file', () => {
  withDir((dir) => {
    assert.throws(
      () => writeSha256Sums(dir),
      (error) => {
        assert.ok(error instanceof Sha256SumsError);
        assert.match(error.message, /no files to checksum/);
        return true;
      },
    );
  });
});

test('verifies matching files', () => {
  withDir((dir) => {
    writeFileSync(join(dir, 'a.txt'), 'world\n');
    writeFileSync(join(dir, 'b.txt'), 'hello\n');
    writeSha256Sums(dir);
    const result = verifySha256Sums(dir);
    assert.equal(result.ok, true);
    assert.equal(result.checked, 2);
    assert.deepEqual(result.errors, []);
  });
});

test('verify reports a changed file, a missing file and a malformed checksum line', () => {
  withDir((dir) => {
    writeFileSync(join(dir, 'a.txt'), 'world\n');
    writeFileSync(join(dir, 'b.txt'), 'hello\n');
    writeSha256Sums(dir);
    writeFileSync(join(dir, 'a.txt'), 'changed\n');
    rmSync(join(dir, 'b.txt'));
    const changed = verifySha256Sums(dir);
    assert.equal(changed.ok, false);
    assert.match(changed.errors.join('\n'), /a\.txt: checksum mismatch/);
    assert.match(changed.errors.join('\n'), /b\.txt: file is missing/);

    writeFileSync(join(dir, 'SHA256SUMS.txt'), 'not a checksum line\n');
    assert.throws(
      () => verifySha256Sums(dir),
      (error) => {
        assert.ok(error instanceof Sha256SumsError);
        assert.match(error.message, /line 1/);
        return true;
      },
    );
  });
});

test('verify refuses checksum paths outside the folder and duplicate entries', () => {
  withDir((dir) => {
    writeFileSync(
      join(dir, 'SHA256SUMS.txt'),
      `${HELLO_SHA256}  ../outside.txt\n`,
    );
    assert.throws(
      () => verifySha256Sums(dir),
      (error) => {
        assert.ok(error instanceof Sha256SumsError);
        assert.match(error.message, /unsafe checksum path/);
        return true;
      },
    );

    writeFileSync(
      join(dir, 'SHA256SUMS.txt'),
      `${HELLO_SHA256}  a.txt\n${HELLO_SHA256}  a.txt\n`,
    );
    assert.throws(
      () => verifySha256Sums(dir),
      (error) => {
        assert.ok(error instanceof Sha256SumsError);
        assert.match(error.message, /duplicate checksum entry/);
        return true;
      },
    );
  });
});

test('CLI writes and verifies a folder', () => {
  withDir((dir) => {
    writeFileSync(join(dir, 'Ligpit_0.1.0_aarch64.dmg'), 'hello\n');
    const write = spawnSync(process.execPath, [script, dir], { encoding: 'utf8' });
    assert.equal(write.status, 0, write.stderr);
    assert.equal(
      readFileSync(join(dir, 'SHA256SUMS.txt'), 'utf8'),
      `${HELLO_SHA256}  Ligpit_0.1.0_aarch64.dmg\n`,
    );

    const verify = spawnSync(process.execPath, [script, '--verify', dir], { encoding: 'utf8' });
    assert.equal(verify.status, 0, verify.stderr);
    assert.match(verify.stdout, /checked 1 file/);
  });
});

test('CLI exits non-zero when verification fails and when given bad arguments', () => {
  withDir((dir) => {
    writeFileSync(join(dir, 'a.txt'), 'world\n');
    writeSha256Sums(dir);
    writeFileSync(join(dir, 'a.txt'), 'changed\n');
    const failed = spawnSync(process.execPath, [script, '--verify', dir], { encoding: 'utf8' });
    assert.notEqual(failed.status, 0);
    assert.match(failed.stderr, /checksum mismatch/);

    const missing = spawnSync(process.execPath, [script], { encoding: 'utf8' });
    assert.notEqual(missing.status, 0);
    assert.match(missing.stderr, /usage/i);
  });
});

test('hashes larger files in chunks without changing the digest', () => {
  withDir((dir) => {
    const content = Buffer.alloc(3 * 1024 * 1024 + 17, 0x61);
    writeFileSync(join(dir, 'large.bin'), content);
    const expected = createHash('sha256').update(content).digest('hex');
    writeSha256Sums(dir);
    assert.equal(readFileSync(join(dir, 'SHA256SUMS.txt'), 'utf8'), `${expected}  large.bin\n`);
  });
});
