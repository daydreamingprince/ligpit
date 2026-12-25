import assert from 'node:assert/strict';
import { execFileSync } from 'node:child_process';
import { existsSync, mkdtempSync, readFileSync, rmSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import test from 'node:test';
import { fileURLToPath } from 'node:url';

const tauri = (path) => fileURLToPath(new URL(`../src-tauri/${path}`, import.meta.url));
const { bundle } = JSON.parse(readFileSync(tauri('tauri.conf.json'), 'utf8'));
const { dmg } = bundle.macOS;
const { nsis } = bundle.windows;

test('every installer picture named in the settings is in the repository', () => {
  for (const path of [dmg.background, nsis.headerImage, nsis.sidebarImage, nsis.installerIcon]) {
    assert.ok(existsSync(tauri(path)), path);
  }
});

test('the Windows setup keeps its per-user install and WebView setting', () => {
  assert.equal(nsis.installMode, 'currentUser');
  assert.deepEqual(bundle.windows.webviewInstallMode, { type: 'embedBootstrapper' });
});

test('the uninstall hook removes the login entry only on a real removal, not on update', () => {
  const hooks = readFileSync(tauri('installer/nsis-hooks.nsh'), 'utf8');
  const lines = hooks.split(/\r?\n/).map((line) => line.trim());
  assert.ok(hooks.includes('NSIS_HOOK_POSTUNINSTALL'), 'hook is a post-uninstall macro');
  const start = lines.findIndex((line) => line === '${If} $UpdateMode <> 1');
  assert.ok(start >= 0, 'the removal must be skipped when the uninstaller runs with /UPDATE');
  const end = lines.findIndex((line, index) => index > start && line === '${EndIf}');
  assert.ok(end > start, 'the update guard must close with ${EndIf}');
  assert.doesNotMatch(lines.slice(0, start).join('\n'), /DeleteRegValue/i, 'nothing is deleted before the guard');
  const inside = lines.slice(start + 1, end);
  const deletes = inside.filter((line) => line.startsWith('DeleteRegValue '));
  assert.equal(deletes.length, 2, 'both login registry values are inside the guard');
  assert.ok(deletes.every((line) => line.includes('HKCU') && line.includes('Ligpit')), 'both values are Ligpit per-user entries');
  assert.doesNotMatch(lines.slice(end + 1).join('\n'), /DeleteRegValue/i, 'nothing is deleted after the guard');
});

test('the Windows pictures are 24-bit uncompressed BMP in the sizes NSIS asks for', () => {
  for (const [path, width, height] of [[nsis.headerImage, 150, 57], [nsis.sidebarImage, 164, 314]]) {
    const file = readFileSync(tauri(path));
    assert.equal(file.toString('latin1', 0, 2), 'BM');
    assert.equal(file.readUInt32LE(14), 40, 'BITMAPINFOHEADER');
    assert.equal(file.readInt32LE(18), width);
    assert.equal(file.readInt32LE(22), height);
    assert.equal(file.readUInt16LE(28), 24);
    assert.equal(file.readUInt32LE(30), 0, 'no compression');
    assert.equal(file.length, 54 + Math.ceil((width * 3) / 4) * 4 * height);
  }
});

test('the setup header is white at its edges, so it has no box on the white header band', () => {
  const file = readFileSync(tauri(nsis.headerImage));
  const row = Math.ceil((150 * 3) / 4) * 4;
  for (const [x, y] of [[0, 0], [149, 0], [0, 56], [149, 56]]) {
    assert.deepEqual([...file.subarray(54 + y * row + x * 3, 54 + y * row + x * 3 + 3)], [255, 255, 255]);
  }
});

const luminance = (rgb) => {
  const [r, g, b] = rgb.map((v) => (v / 255 <= 0.04045 ? v / 255 / 12.92 : ((v / 255 + 0.055) / 1.055) ** 2.4));
  return 0.2126 * r + 0.7152 * g + 0.0722 * b;
};

// Finder writes the icon names itself, black or white, just under each 128 px icon.
test('black and white icon names both read at 4.5:1 on the Mac picture, at 1x and 2x', { skip: process.platform !== 'darwin' }, () => {
  const work = mkdtempSync(join(tmpdir(), 'ligpit-art-'));
  try {
    for (const [index, scale] of [[0, 1], [1, 2]]) {
      const out = join(work, `${scale}.bmp`);
      execFileSync('tiffutil', ['-extract', String(index), tauri(dmg.background), '-out', join(work, `${scale}.tiff`)], { stdio: 'ignore' });
      execFileSync('sips', ['-s', 'format', 'bmp', join(work, `${scale}.tiff`), '--out', out], { stdio: 'ignore' });
      const file = readFileSync(out);
      const width = file.readInt32LE(18);
      const height = file.readInt32LE(22);
      const bytes = file.readUInt16LE(28) / 8;
      const row = Math.ceil((width * bytes) / 4) * 4;
      assert.equal(width, dmg.windowSize.width * scale);
      assert.equal(Math.abs(height), dmg.windowSize.height * scale);
      for (const spot of [dmg.appPosition, dmg.applicationFolderPosition]) {
        for (let y = (spot.y + 68) * scale; y < (spot.y + 92) * scale; y += 1) {
          for (let x = (spot.x - 60) * scale; x < (spot.x + 60) * scale; x += 1) {
            const at = file.readUInt32LE(10) + (height > 0 ? height - 1 - y : y) * row + x * bytes;
            const l = luminance([file[at + 2], file[at + 1], file[at]]);
            assert.ok((l + 0.05) / 0.05 >= 4.5 && 1.05 / (l + 0.05) >= 4.5, `${x},${y} at ${scale}x has luminance ${l.toFixed(3)}`);
          }
        }
      }
    }
  } finally {
    rmSync(work, { recursive: true, force: true });
  }
});

test('the Mac picture marks its second size as 144 dpi, so Retina screens use it', { skip: process.platform !== 'darwin' }, () => {
  const info = execFileSync('tiffutil', ['-info', tauri(dmg.background)], { encoding: 'utf8', stdio: ['ignore', 'pipe', 'ignore'] });
  assert.deepEqual([...info.matchAll(/Resolution: (\d+), (\d+)/g)].map((m) => Number(m[1])), [72, 144]);
});
