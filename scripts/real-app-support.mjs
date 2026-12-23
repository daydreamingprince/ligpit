// Small, dependency-free helpers shared by the installed-app checks.
import { createHash } from 'node:crypto';
import { appendFileSync, mkdirSync, readFileSync, writeFileSync } from 'node:fs';
import { join } from 'node:path';

export function sha256(bytes) {
  return createHash('sha256').update(bytes).digest('hex');
}

export function sha256File(path) {
  return sha256(readFileSync(path));
}

export function sleep(ms) {
  return new Promise((resolve) => setTimeout(resolve, ms));
}

export async function waitFor(what, timeoutMs, check, everyMs = 200) {
  const deadline = Date.now() + timeoutMs;
  let lastError = null;
  for (;;) {
    try {
      const value = await check();
      if (value) return value;
    } catch (error) {
      lastError = error;
    }
    if (Date.now() >= deadline) {
      const detail = lastError ? ` Last error: ${lastError.message ?? lastError}` : '';
      throw new Error(`timed out after ${timeoutMs} ms waiting for ${what}.${detail}`);
    }
    await sleep(everyMs);
  }
}

/** Reads one `.ligpit/ocr/<sha>.txt` record; returns null until it exists and parses. */
export function readOcrRecord(vault, hash) {
  let raw;
  try {
    raw = readFileSync(join(vault, '.ligpit', 'ocr', `${hash}.txt`), 'utf8');
  } catch {
    return null;
  }
  const split = raw.indexOf('\n\n');
  if (split < 0) return null;
  const headers = raw.slice(0, split).split(/\r?\n/);
  const fields = {};
  for (const line of headers) {
    const at = line.indexOf(':');
    if (at > 0) fields[line.slice(0, at).trim()] = line.slice(at + 1).trim();
  }
  if (!fields.state) return null;
  return {
    engine: fields.engine && fields.engine !== 'none' ? fields.engine : null,
    state: fields.state,
    rotation: fields.rotation ? Number(fields.rotation) : null,
    text: raw.slice(split + 2),
    raw,
  };
}

export function makeLog(artifactDir, fileName = 'log.txt') {
  mkdirSync(artifactDir, { recursive: true });
  const path = join(artifactDir, fileName);
  writeFileSync(path, '', 'utf8');
  const write = (line) => {
    const text = `[${new Date().toISOString()}] ${line}`;
    appendFileSync(path, `${text}\n`, 'utf8');
    console.log(text);
  };
  return { log: write, path };
}

export function safeName(name) {
  return String(name).toLowerCase().replace(/[^a-z0-9]+/g, '-').replace(/^-+|-+$/g, '').slice(0, 80) || 'step';
}

export async function capturePage(page, artifactDir, name) {
  const base = safeName(name);
  const shot = join(artifactDir, `${base}.png`);
  const text = join(artifactDir, `${base}.txt`);
  await page.screenshot({ path: shot, timeout: 10_000 });
  const body = await page.locator('body').innerText({ timeout: 5_000 }).catch(() => '');
  writeFileSync(text, `${body}\n`, 'utf8');
  return shot;
}

export function makeSteps({ log, artifactDir, page, timeoutMs = 30_000 }) {
  let count = 0;
  const failures = [];
  async function step(name, fn, limitMs = timeoutMs) {
    count += 1;
    const label = `${String(count).padStart(2, '0')} ${name}`;
    const started = Date.now();
    log(`STEP ${label} start (limit ${limitMs} ms)`);
    let timer;
    const work = Promise.resolve().then(fn);
    work.catch(() => {});
    const timeout = new Promise((_, reject) => {
      timer = setTimeout(() => reject(new Error(`step "${name}" exceeded ${limitMs} ms`)), limitMs);
    });
    try {
      const result = await Promise.race([work, timeout]);
      log(`STEP ${label} PASS (${Date.now() - started} ms)`);
      return result;
    } catch (error) {
      log(`STEP ${label} FAIL (${Date.now() - started} ms): ${error?.stack ?? error}`);
      try {
        const current = page?.();
        if (current) {
          await capturePage(current, artifactDir, `FAIL-${label}`);
          log(`  failure screenshot and window text saved for ${label}`);
        }
      } catch (captureError) {
        log(`  could not capture failure screen: ${captureError?.message ?? captureError}`);
      }
      failures.push({ label, error });
      throw error;
    } finally {
      clearTimeout(timer);
    }
  }
  return {
    step,
    failures,
    get count() {
      return count;
    },
  };
}
