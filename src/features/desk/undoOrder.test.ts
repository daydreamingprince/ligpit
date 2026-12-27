import { clearMocks } from '@tauri-apps/api/mocks';
import { afterEach, expect, it, vi } from 'vitest';
import { installFakeCore } from '../../dev/fakeCore';
import { fake } from '../../dev/papers';
import { createDeskStore } from './deskStore';

afterEach(() => clearMocks());

it('takes back a later reminder or amount before it brings back a removed paper', async () => {
  installFakeCore({ inbox: [fake(1, 'receipt'), fake(2, 'receipt')] });
  const store = createDeskStore();
  await store.start();
  const putBack = vi.fn(async () => {});
  await store.takenOff(store.getState().files[0]!, 'Removed.', putBack);
  const takeBackReminder = vi.fn(() => true);
  store.offerUndo(takeBackReminder);
  store.undo();
  await new Promise((done) => setTimeout(done, 0));
  expect(takeBackReminder).toHaveBeenCalledOnce();
  expect(putBack).not.toHaveBeenCalled();
  // Once that is taken back, the removed paper is next.
  store.undo();
  await new Promise((done) => setTimeout(done, 0));
  expect(putBack).toHaveBeenCalledOnce();
});
