import { describe, expect, it } from 'vitest';
import { EMPTY, files, removed, step, type Layout, type Step } from './layout';

const open = step(EMPTY, { type: 'open', pages: [0, 1, 2, 3].map((index) => ({ paper: 'a', index, damaged: false })) });
const run = (...steps: Step[]) => steps.reduce<Layout>(step, open);
const order = (l: Layout) => files(l.sheets).map((f) => f.map((s) => s.index).join(''));

describe('pages on the desk', () => {
  it('splits, and keeps the cut in place when pages move', () => {
    const cut = run({ type: 'cut', key: 'a:2' });
    expect(order(cut)).toEqual(['01', '23']);
    expect(order(step(cut, { type: 'move', keys: ['a:3'], to: 0 }))).toEqual(['30', '12']);
  });

  it('keeps the split when the first page of a file is removed', () => {
    expect(order(run({ type: 'cut', key: 'a:2' }, { type: 'remove', keys: ['a:2'] }))).toEqual(['01', '3']);
  });

  it('keeps the arrangement when another paper is added', () => {
    const turned = run({ type: 'turn', keys: ['a:1'], by: 90 }, { type: 'remove', keys: ['a:0'] });
    const pages = [...[0, 1, 2, 3].map((index) => ({ paper: 'a', index, damaged: false })), { paper: 'b', index: 0, damaged: false }];
    const more = step(turned, { type: 'choose', pages });
    expect(more.sheets.map((s) => s.key)).toEqual(['a:1', 'a:2', 'a:3', 'b:0']);
    expect(more.sheets[0]!.turn).toBe(90);
    expect(step(more, { type: 'undo' }).sheets).toEqual(turned.sheets);
  });

  it('puts a removed page back where its paper has it', () => {
    const gone = run({ type: 'cut', key: 'a:2' }, { type: 'remove', keys: ['a:0'] }, { type: 'remove', keys: ['a:2'] });
    expect(removed(gone).map((s) => s.key)).toEqual(['a:0', 'a:2']);
    const back = step(step(gone, { type: 'restore', key: 'a:2' }), { type: 'restore', key: 'a:0' });
    expect(order(back)).toEqual(['012', '3']);
    expect(removed(back)).toEqual([]);
  });

  it('never removes every page', () => {
    expect(run({ type: 'remove', keys: ['a:0', 'a:1', 'a:2', 'a:3'] }).sheets).toHaveLength(4);
  });

  it('undoes and redoes every kind of step', () => {
    const done = run({ type: 'turn', keys: ['a:0'], by: -90 }, { type: 'move', keys: ['a:0'], to: 3 }, { type: 'cut', key: 'a:2' }, { type: 'remove', keys: ['a:1'] });
    let back = done;
    for (let i = 0; i < 4; i += 1) back = step(back, { type: 'undo' });
    expect(back.sheets).toEqual(open.sheets);
    for (let i = 0; i < 4; i += 1) back = step(back, { type: 'redo' });
    expect(back.sheets).toEqual(done.sheets);
  });
});

describe('putting the pages back together', () => {
  it('restores every removed page and joins every split, as one step', () => {
    const apart = run({ type: 'cut', key: 'a:2' }, { type: 'remove', keys: ['a:1'] }, { type: 'remove', keys: ['a:3'] });
    const whole = step(apart, { type: 'whole' });
    expect(order(whole)).toEqual(['0123']);
    expect(step(whole, { type: 'undo' }).sheets).toEqual(apart.sheets);
  });
});
