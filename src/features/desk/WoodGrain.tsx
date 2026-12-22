// The grain on a drawer front, drawn here so that it needs no picture file. The lines follow
// the board from end to end. Each drawer is cut from its own piece, and always looks the same.
import { memo } from 'react';

function random(seed: number) {
  let state = seed;
  return () => {
    state = (state * 48271) % 2147483647;
    return state / 2147483647;
  };
}

interface Line {
  d: string;
  width: number;
  kind: 'fine' | 'streak' | 'light' | 'pore';
}

function board(seed: number) {
  const next = random(seed * 7919 + 101);
  // One slow rise and fall that every line on this piece shares, so none of them cross.
  const phase = next() * 6.3;
  const length = 34 + next() * 30;
  const height = 2.6 + next() * 3.2;
  const tilt = (next() - 0.5) * 7;
  const at = (x: number, y: number) =>
    y + (tilt * x) / 200 + Math.sin(x / length + phase) * height * (0.6 + y / 160) + Math.sin(x / 23 + phase * 3) * 0.35;
  const path = (y: number, from: number, to: number) => {
    let d = '';
    for (let x = from; ; x = Math.min(to, x + 8)) {
      d += `${d ? 'L' : 'M'}${x.toFixed(1)} ${at(x, y).toFixed(1)}`;
      if (x >= to) return d;
    }
  };

  const lines: Line[] = [];
  // The wide bands of early and late growth.
  for (let y = 4 + next() * 20; y < 104; y += 22 + next() * 26) {
    lines.push({ d: path(y, 0, 200), width: 6 + next() * 12, kind: 'streak' });
  }
  // The growth lines, close in some places and open in others.
  for (let y = -5; y < 108; y += 2.2 + next() * next() * 11) {
    lines.push({ d: path(y, 0, 200), width: 0.6 + next() * next() * 2.3, kind: next() > 0.78 ? 'light' : 'fine' });
  }
  // Pores: short dashes lying the way the grain runs.
  for (let i = 0; i < 28; i += 1) {
    const x = next() * 194;
    lines.push({ d: path(next() * 100, x, x + 1 + next() * 2.5), width: 0.7, kind: 'pore' });
  }
  return lines;
}

export const WoodGrain = memo(function WoodGrain({ seed }: { seed: number }) {
  return (
    <svg className="grain" viewBox="0 0 200 100" preserveAspectRatio="none" aria-hidden="true">
      {board(seed).map(({ d, width, kind }, i) => (
        <path key={i} d={d} className={kind} strokeWidth={width} vectorEffect="non-scaling-stroke" />
      ))}
    </svg>
  );
});
