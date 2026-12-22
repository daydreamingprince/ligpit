// The stamp and the drop into the drawer. It runs on a copy of the page that sits on top;
// the desk has already moved on, and nothing here ever touches the file.
import { formatDate } from './format';
import type { Paper } from './paperModel';

export const TIMING = { stamp: 90, hold: 70, drop: 300 } as const;

const reduced = () => window.matchMedia?.('(prefers-reduced-motion: reduce)').matches ?? false;

function today() {
  const now = new Date();
  const two = (n: number) => String(n).padStart(2, '0');
  return formatDate(`${now.getFullYear()}-${two(now.getMonth() + 1)}-${two(now.getDate())}`);
}

/**
 * Where on the page the stamp covers the least, as fractions of the page. `wide` and `tall`
 * are the stamp's own footprint as fractions of it. Low on the page is preferred.
 */
export function emptySpot(source: HTMLCanvasElement | null, wide: number, tall: number): [number, number] {
  const fallback: [number, number] = [0.56, 0.76];
  const n = 160;
  const probe = document.createElement('canvas');
  probe.width = n;
  probe.height = n;
  const context = source?.width ? probe.getContext('2d', { willReadFrequently: true }) : null;
  if (!context) return fallback;
  context.drawImage(source!, 0, 0, n, n);
  const pixels = context.getImageData(0, 0, n, n).data;
  const light = (row: number, col: number) => {
    const i = (row * n + col) * 4;
    return (pixels[i]! + pixels[i + 1]! + pixels[i + 2]!) / 3;
  };
  const halfWide = Math.min(0.48, wide / 2);
  const halfTall = Math.min(0.48, tall / 2);
  const within = (value: number, half: number) => Math.max(half, Math.min(1 - half, value));
  // Counts edges, so a thin rule or small print counts, and a flat colored band does not.
  const busy = ([x, y]: [number, number]) => {
    let edges = 0;
    for (let row = Math.floor((y - halfTall) * n); row < Math.ceil((y + halfTall) * n) - 1; row += 1) {
      for (let col = Math.floor((x - halfWide) * n); col < Math.ceil((x + halfWide) * n) - 1; col += 1) {
        const here = light(row, col);
        if (Math.abs(here - light(row + 1, col)) > 10 || Math.abs(here - light(row, col + 1)) > 10) edges += 1;
      }
    }
    return edges;
  };
  let best = fallback;
  let least = Infinity;
  for (let y = 0.92; y > 0.04; y -= 0.02) {
    for (const x of [0.6, 0.52, 0.68, 0.44, 0.36]) {
      const place: [number, number] = [within(x, halfWide), within(y, halfTall)];
      const score = busy(place);
      // The first blank place wins, so plain pages are always stamped alike.
      if (score === 0) return place;
      if (score < least) {
        least = score;
        best = place;
      }
    }
  }
  return best;
}

function drawerFor(shelf: string) {
  return document.querySelector<HTMLElement>(`.cabinet [data-shelf="${shelf}"]`);
}

function thunk(drawer: HTMLElement | null) {
  if (!drawer) return;
  drawer.classList.remove('got');
  void drawer.offsetWidth;
  drawer.classList.add('got');
}

/** Stamps a copy of the paper on the desk and drops it into its drawer. */
export function flight(paper: Paper): { cancel: () => void } | null {
  if (!paper.shelf) return null;
  const drawer = drawerFor(paper.shelf);
  const sheet = document.querySelector<HTMLElement>('.stage .sheet');
  // With reduced motion nothing flies; the drawer it went into is still marked.
  if (reduced()) {
    thunk(drawer);
    return null;
  }
  if (!sheet || !drawer || typeof sheet.animate !== 'function') return null;

  const from = sheet.getBoundingClientRect();
  const width = sheet.offsetWidth;
  const height = sheet.offsetHeight;
  const ghost = document.createElement('div');
  ghost.className = 'ghost';
  ghost.setAttribute('aria-hidden', 'true');
  ghost.style.left = `${from.left + (from.width - width) / 2}px`;
  ghost.style.top = `${from.top + (from.height - height) / 2}px`;
  ghost.style.width = `${width}px`;
  ghost.style.height = `${height}px`;

  const source = sheet.querySelector('canvas');
  const copy = document.createElement('canvas');
  copy.width = source?.width ?? 1;
  copy.height = source?.height ?? 1;
  if (source?.width) copy.getContext('2d')?.drawImage(source, 0, 0);
  ghost.appendChild(copy);

  const stamp = document.createElement('span');
  stamp.className = `stamp p-${paper.shelf.toLowerCase()}`;
  stamp.style.fontSize = `${Math.max(12, Math.min(20, width / 24))}px`;
  stamp.textContent = paper.shelf;
  const when = document.createElement('small');
  when.textContent = `filed ${today()}`;
  stamp.appendChild(when);
  ghost.appendChild(stamp);
  document.body.appendChild(ghost);

  // The stamp is turned 11 degrees, so it needs more height than its own box.
  const turn = (11 * Math.PI) / 180;
  const wide = stamp.offsetWidth * Math.cos(turn) + stamp.offsetHeight * Math.sin(turn);
  const tall = stamp.offsetWidth * Math.sin(turn) + stamp.offsetHeight * Math.cos(turn);
  const [x, y] = emptySpot(source, (wide + 8) / width, (tall + 8) / height);
  stamp.style.left = `${x * 100}%`;
  stamp.style.top = `${y * 100}%`;

  const front = (drawer.querySelector('.front') ?? drawer).getBoundingClientRect();
  const scale = Math.min((front.width - 30) / width, 0.3, (front.height - 12) / height);
  const dx = front.left + (front.width - width * scale) / 2 - Number.parseFloat(ghost.style.left);
  const dy = front.top - Number.parseFloat(ghost.style.top) - 26;
  const total = TIMING.stamp + TIMING.hold + TIMING.drop;
  const a0 = TIMING.stamp / total;
  const a1 = (TIMING.stamp + TIMING.hold) / total;

  stamp.animate(
    [
      { transform: 'translate(-50%,-50%) rotate(-11deg) scale(1.4)', opacity: 0 },
      { transform: 'translate(-50%,-50%) rotate(-11deg) scale(1)', opacity: 1 },
    ],
    { duration: TIMING.stamp, easing: 'cubic-bezier(.3,.7,.4,1)', fill: 'both' },
  );
  const open = 'inset(0 0 0% 0)';
  const animation = ghost.animate(
    [
      { offset: 0, transform: 'none', clipPath: open },
      { offset: a0, transform: 'translate(0px,4px) scale(.988)', clipPath: open },
      { offset: a1, transform: 'translate(0px,0px) scale(1)', clipPath: open, easing: 'cubic-bezier(.45,0,.2,1)' },
      { offset: a1 + (1 - a1) * 0.72, transform: `translate(${dx}px,${dy}px) scale(${scale}) rotate(2deg)`, clipPath: open },
      { offset: 1, transform: `translate(${dx}px,${dy + 34}px) scale(${scale})`, clipPath: 'inset(0 0 100% 0)' },
    ],
    { duration: total, fill: 'forwards' },
  );
  // The drawer answers as the paper arrives.
  animation.onfinish = () => {
    ghost.remove();
    thunk(drawerFor(paper.shelf!));
  };
  return {
    cancel: () => {
      animation.cancel();
      ghost.remove();
    },
  };
}
