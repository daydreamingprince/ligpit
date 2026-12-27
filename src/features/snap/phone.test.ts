// The phone page on an older phone's browser.
// @ts-ignore: tests run in Node, the app's types do not.
import { readFileSync } from 'node:fs';
import { fireEvent } from '@testing-library/react';

const html = readFileSync('src/features/snap/phone/index.html', 'utf8');
const body = /<body[^>]*>([\s\S]*)<\/body>/.exec(html)![1];

beforeEach(() => {
  vi.resetModules();
  document.body.innerHTML = body;
});

afterEach(() => {
  vi.restoreAllMocks();
  delete (window as unknown as { ligpitSend?: unknown }).ligpitSend;
});

describe('the phone page on an older phone', () => {
  it('shows why a photo was refused without Object.hasOwn', async () => {
    (window as unknown as { ligpitSend: () => Promise<never> }).ligpitSend = () =>
      Promise.reject({ reason: 'expired' });
    // @ts-expect-error a plain script for the phone, with no types
    await import('./phone/phone.js');

    const camera = document.getElementById('camera') as HTMLInputElement;
    const picture = new File([new Uint8Array([0xff, 0xd8, 0xff])], 'receipt.jpg', { type: 'image/jpeg' });
    Object.defineProperty(camera, 'files', { value: [picture], configurable: true });
    fireEvent.change(camera);
    expect(document.body.dataset.state).toBe('look');

    const holder = Object;
    const saved = holder.hasOwn;
    delete (holder as { hasOwn?: unknown }).hasOwn;
    try {
      fireEvent.click(document.getElementById('first')!);
      await Promise.resolve();
      await Promise.resolve();
    } finally {
      holder.hasOwn = saved;
    }
    expect(document.body.dataset.state).toBe('expired');
  });
});
