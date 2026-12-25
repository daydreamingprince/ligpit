// Development only: clicks the way to each state of the open drawer and the large preview.
import type { FakeCore } from '../../dev/fakeCore';

const wait = (ms = 250) => new Promise((done) => setTimeout(done, ms));

async function find(selector: string, text?: RegExp) {
  for (let i = 0; i < 40; i += 1) {
    const found = [...document.querySelectorAll<HTMLElement>(selector)].find(
      (el) => !text || text.test(el.getAttribute('aria-label') ?? el.textContent ?? ''),
    );
    if (found) return found;
    await wait(100);
  }
  throw new Error(`No ${selector}`);
}

/** Files the paper on the desk and chooses it in its drawer. */
async function openFiled() {
  await find('.primary.large:not([aria-disabled="true"])');
  const before = document.querySelector('[data-filename]')!.textContent!;
  const shelf = document.querySelector('.say .chip')!.textContent!;
  (await find('.primary.large')).click();
  await wait(700);
  (await find(`.drawer[data-shelf="${shelf}"]`)).click();
  await find('.filed');
  // The made-up pretend papers cannot be moved, so pick the one just filed.
  for (const row of document.querySelectorAll<HTMLElement>('.shelf-row')) {
    row.click();
    await wait(30);
    if (document.querySelector('.filed-path')?.textContent?.endsWith(before)) break;
  }
  await wait();
}

export async function edit() {
  await openFiled();
  (await find('.filed [aria-label="Name"]')).focus();
}

export async function menu() {
  await openFiled();
  (await find('.filed .chip')).click();
}

export async function refused() {
  await menu();
  (await find('.pop button', /Bills/)).click();
}

export const longName = openFiled;
export const filedAmount = openFiled;

async function look() {
  await find('.primary.large');
  (await find('button.sheet')).click();
  await find('.preview-stage .page[data-drawn="true"]');
}

/** The answer is held, so the page stays as it is shown the moment it is turned. */
export async function turned(core: FakeCore) {
  await look();
  core.hold('rotate_file');
  (await find('.preview button', /^Turn right/)).click();
}

export async function again(core: FakeCore) {
  await look();
  (await find('.preview button', /^Show the text/)).click();
  const read = await find('.preview-text button', /^Read it again/);
  core.hold('read_again');
  read.click();
}
