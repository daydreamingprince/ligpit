import { afterEach, expect, it, vi } from 'vitest';
import { sampleCodes } from '../../dev/fakeQr';
import * as ipc from '../../lib/ipc';
import { createQrStore } from './qrStore';
import type { QrRecord } from './types';

afterEach(() => vi.restoreAllMocks());

const all = sampleCodes().map((code) => code.record);
const held = () => {
  const answers: ((records: QrRecord[]) => void)[] = [];
  vi.spyOn(ipc, 'qrList').mockImplementation(() => new Promise((resolve) => answers.push(resolve)));
  return answers;
};

it('keeps the newest list when an older one arrives late', async () => {
  const answers = held();
  const store = createQrStore();
  const first = store.load();
  const second = store.load();
  answers[1]!(all);
  answers[0]!(all.slice(1));
  await Promise.all([first, second]);
  expect(store.getState().records).toHaveLength(all.length);
});

it('does not bring back an old name from a list read before the name was saved', async () => {
  const answers = held();
  const store = createQrStore();
  const first = store.load();
  answers[0]!(all);
  await first;
  const renamed = { ...all[0]!, person_label: 'Lola Sample' };
  vi.spyOn(ipc, 'qrSetLabels').mockResolvedValue(renamed);
  const old = store.load();
  await store.save(renamed.sha256, renamed.kind, 'Lola Sample', '');
  answers[1]!(all);
  await old;
  expect(store.getState().records[0]!.person_label).toBe('Lola Sample');
});

it('does not answer an older reading before the newer list is there', async () => {
  const answers = held();
  const store = createQrStore();
  const first = store.read();
  const second = store.load();
  let done = false;
  void first.then(() => (done = true));
  answers[0]!(all.slice(1));
  await new Promise((later) => setTimeout(later, 0));
  expect(done).toBe(false);
  answers[1]!(all);
  await Promise.all([first, second]);
  expect(store.getState().records).toHaveLength(all.length);
});
