// The paper leaving, and coming back. It is a picture on top: the desk has already moved on.
// Direction A, the one built: into a wooden basket. Direction B, kept for the owner to
// compare: lifted straight off the desk (data-away="lift" on <html>).

// Two halves, so the paper drops between them: inside it, behind the near side.
const BACK = `<svg viewBox="0 0 160 132">
  <ellipse class="shade" cx="80" cy="122" rx="68" ry="8"/>
  <ellipse class="inside" cx="80" cy="34" rx="70" ry="14"/>
  <path class="rim" d="M10 34a70 14 0 0 1 140 0"/>
  <path class="shine" d="M12 32a68 13 0 0 1 136 0"/>
</svg>`;

const FRONT = `<svg viewBox="0 0 160 132">
  <path class="wood" d="M10 34C10 42 41 48 80 48s70-6 70-14l-13 78c-2 7-26 12-57 12s-55-5-57-12z"/>
  <path class="side" d="M10 34c0 4 7 8 19 10l8 76c-8-2-13-5-14-8zM150 34c0 4-7 8-19 10l-8 76c8-2 13-5 14-8z"/>
  <path class="gap" d="M29 44l8 76M55 47l4 76M80 48v76M105 47l-4 76M131 44l-8 76"/>
  <path class="grain" d="M19 52l6 46M41 58q4 18 1 30t2 24M68 54q-2 22 1 34M93 70q3 18-1 42M117 54q-3 14-4 38M140 56l-6 40"/>
  <path class="band" d="M16 66c10 8 34 11 64 11s54-3 64-11M22 102c9 7 31 10 58 10s49-3 58-10"/>
  <rect class="label" x="60" y="82" width="40" height="19" rx="2"/>
  <path class="mark" d="M63 82v19"/>
  <path class="line" d="M71 89h21M71 94h14"/>
  <path class="rim" d="M10 34c0 8 31 14 70 14s70-6 70-14"/>
  <path class="shine" d="M13 34c3 7 32 12 67 12s64-5 67-12"/>
</svg>`;

export interface Leaving {
  go: (id: number) => void;
  drop: () => void;
}

/** The paper as the person sees it, on whichever screen is in front. */
const PICTURE = '.preview .page, .stage .sheet, .shelf-paper .page, .allview [role="option"][tabindex="0"] .thumb';

/** The last paper to leave, so that Undo brings the same one back out. */
let kept: { id: number; ghost: HTMLCanvasElement; from: DOMRect } | null = null;

const still = () => window.matchMedia?.('(prefers-reduced-motion: reduce)').matches;
const lift = () => document.documentElement.dataset.away === 'lift';
const clear = () => document.querySelectorAll('.remove-ghost, .remove-basket').forEach((part) => part.remove());

const place = (ghost: HTMLElement, at: DOMRect) =>
  Object.assign(ghost.style, { left: `${at.left}px`, top: `${at.top}px`, width: `${at.width}px`, height: `${at.height}px` });

/** Comes in from the left, above the ledge, so it never lies over the folder notices tag. */
function bringBasket(ms: number) {
  const tops = [...document.querySelectorAll('.ledge, .fn-tag')].map((part) => part.getBoundingClientRect()).filter((r) => r.height > 0);
  const floor = tops.length ? Math.min(...tops.map((r) => r.top)) : window.innerHeight;
  const halves = [BACK, FRONT].map((drawing, i) => {
    const half = document.createElement('div');
    half.className = `remove-basket ${i ? 'remove-near' : 'remove-far'}`;
    half.setAttribute('aria-hidden', 'true');
    half.innerHTML = drawing;
    half.style.bottom = `${window.innerHeight - floor + 4}px`;
    document.body.appendChild(half);
    half.animate(
      [
        { offset: 0, transform: 'translateX(-200px) rotate(-4deg)', easing: 'cubic-bezier(.2,.7,.2,1)' },
        { offset: 0.22, transform: 'none' },
        { offset: 0.62, transform: 'none', easing: 'ease-out' },
        { offset: 0.67, transform: 'translateY(2px) scale(1.03,.97)', easing: 'ease-in-out' },
        { offset: 0.74, transform: 'none', easing: 'cubic-bezier(.6,0,.8,.3)' },
        { offset: 1, transform: 'translateX(-200px) rotate(-4deg)' },
      ],
      { duration: ms, fill: 'both' },
    ).onfinish = () => half.remove();
    return half;
  });
  return halves[0]!;
}

/** Where the paper waits above the basket, and where it lies inside, as moves from `at`. */
function basketPath(basket: HTMLElement, at: DOMRect) {
  // Measured without its own slide: left and bottom say where it comes to rest.
  const left = parseFloat(getComputedStyle(basket).left) || 24;
  const top = window.innerHeight - (parseFloat(basket.style.bottom) || 0) - basket.offsetHeight;
  // Small enough to be wholly behind the near side once it is down.
  const scale = Math.min(1, 62 / at.width, 62 / at.height);
  const dx = left + 80 - (at.left + at.width / 2);
  const middle = at.top + at.height / 2;
  const above = top + 34 - (at.height * scale) / 2 - 22 - middle;
  const inside = top + 86 - middle;
  return {
    above: `translate(${dx}px,${above}px) scale(${scale}) rotate(7deg)`,
    inside: `translate(${dx}px,${inside}px) scale(${scale}) rotate(3deg)`,
  };
}

/** Takes the picture of the paper while it is still there; `go` sends it on its way. */
export function takePicture(): Leaving | null {
  kept = null;
  if (still()) return null;
  const source = document.querySelector<HTMLElement>(PICTURE);
  if (!source || typeof source.animate !== 'function') return null;
  const page = source.querySelector('canvas');
  const from = (page?.width ? page : source).getBoundingClientRect();
  const ghost = document.createElement('canvas');
  ghost.className = 'remove-ghost';
  ghost.setAttribute('aria-hidden', 'true');
  ghost.width = page?.width || 1;
  ghost.height = page?.height || 1;
  if (page?.width) ghost.getContext('2d')?.drawImage(page, 0, 0);
  place(ghost, from);

  const go = (id: number) => {
    clear();
    kept = { id, ghost, from };
    if (lift()) {
      document.body.appendChild(ghost);
      ghost.animate(
        [
          { transform: 'translate(0,0) rotate(0deg) scale(1)', opacity: 1 },
          { offset: 0.35, transform: 'translate(0,-14px) rotate(-2deg) scale(1.03)', opacity: 1 },
          { transform: `translate(30px,${-from.height * 0.55}px) rotate(5deg) scale(.96)`, opacity: 0 },
        ],
        { duration: 420, easing: 'cubic-bezier(.45,0,.2,1)', fill: 'forwards' },
      ).onfinish = () => ghost.remove();
      return;
    }
    const basket = bringBasket(1150);
    document.body.appendChild(ghost);
    const path = basketPath(basket, from);
    ghost.animate(
      [
        { offset: 0, transform: 'translate(0,0) scale(1) rotate(0deg)', easing: 'cubic-bezier(.45,0,.3,1)' },
        { offset: 0.6, transform: path.above, easing: 'cubic-bezier(.55,0,.9,.6)' },
        // Down, then carried off with the basket.
        { offset: 1, transform: path.inside },
      ],
      { duration: 710, fill: 'forwards' },
    ).onfinish = () => {
      // Behind the near side by now: it leaves with the basket.
      ghost.animate([{ transform: path.inside }, { transform: `translateX(-200px) ${path.inside}` }], {
        duration: 299, easing: 'cubic-bezier(.6,0,.8,.3)', fill: 'forwards',
      }).onfinish = () => ghost.remove();
    };
  };
  return { go, drop: () => ghost.remove() };
}

/** After Undo: the same picture rises out of the basket and lies down where the paper now is. */
export function comeBack(id: number) {
  const last = kept;
  if (!last || last.id !== id || still() || lift()) return;
  kept = null;
  clear();
  // One frame, so the paper put back has been drawn.
  requestAnimationFrame(() => {
    // In See all it has its own card, marked or not. Elsewhere it is the one with its Remove button.
    const card = document.querySelector<HTMLElement>(`.allview [data-paper="${id}"] .thumb`);
    const here = card ?? (document.querySelector(`[data-remove="${id}"]`) ? document.querySelector<HTMLElement>(PICTURE) : null);
    const page = here?.querySelector('canvas');
    let to = here ? (page?.width ? page : here).getBoundingClientRect() : last.from;
    // A card just drawn may have no picture yet, so it lands the size it left, in the middle of the card.
    if (card) {
      const box = card.getBoundingClientRect();
      const { width, height } = last.from;
      to = new DOMRect(box.left + (box.width - width) / 2, box.top + (box.height - height) / 2, width, height);
    }
    const { ghost } = last;
    ghost.getAnimations?.().forEach((a) => a.cancel());
    place(ghost, to);
    const basket = bringBasket(1150);
    document.body.appendChild(ghost);
    const path = basketPath(basket, to);
    // The paper is not in two places at once.
    if (here) here.style.visibility = 'hidden';
    const land = () => {
      ghost.remove();
      if (here) here.style.visibility = '';
    };
    const flight = ghost.animate(
      [
        { offset: 0, transform: `translateX(-200px) ${path.inside}`, easing: 'cubic-bezier(.2,.7,.2,1)' },
        { offset: 0.3, transform: path.inside, easing: 'cubic-bezier(.2,.5,.4,1)' },
        { offset: 0.55, transform: path.above, easing: 'cubic-bezier(.45,0,.25,1)' },
        { offset: 1, transform: 'translate(0,0) scale(1) rotate(0deg)', opacity: here ? 1 : 0 },
      ],
      { duration: 820, fill: 'both' },
    );
    flight.onfinish = land;
    flight.oncancel = land;
  });
}
