/* The page scrolls as any page does: a trackpad or a finger moves it by as far as the system says, tail
   and all, and the film follows close behind. Nothing is stopped, counted or pulled to a stop.

   A wheel with clicks and the keys are read one stop at a time: every click and every press goes one stop
   further, the film travels there, and the scroll position travels with it, so the scroll bar, the slips
   of paper and the picture never part. Any block of words taller than the window scrolls by itself. */

/* ---------- the numbers to tune ---------- */
export const PACE = {
  /* seconds from one stop to the next by click or key, longer where there is more to see */
  seconds: { stamp: 2.3, filed: 2.8, lamp: 2.6, drawer: 2.5, search: 2.75, calendar: 2.3, codes: 2.6, night: 2.45, read: 2.2, end: 2.5, foot: 2.2 },
  far: 3.5,        // seconds for Home, End and other long jumps
  follow: 40,      // how closely the film follows the page: it is behind by about one part in this of a second
  tempo: .65,      // the speed of the papers, drawers and stamp, as a share of their own clock
  kick: .4,        // how briskly a click or key sets off (above 1 it would pass its stop)
  stream: 500      // ms after a trackpad's event in which nothing is taken for a wheel's click
};

const clamp = (x, a, b) => Math.min(b, Math.max(a, x));

export function makePace({ view, openRange, moved, arrived }) {
  const root = document.documentElement;
  const $ = (s, r = document) => r.querySelector(s), $$ = s => [...document.querySelectorAll(s)];
  let H = 1, max = 1, stations = [], free = [], ready = false;
  /* idle: resting. travel: going to a stop, and taking the scroll bar along. chase: the reader has moved
     the page, and the film is catching up with it. */
  let mode = 'idle', x = scrollY, v = 0, w = 2.8, goal = null, way = 1;
  let wrote = scrollY, natural = false, held = false, lastOwn = -1e4;
  /* how stiff the pull must be to cover this far, to within a pixel or so, in this long */
  const stiffness = (seconds, far) => {
    const d = Math.max(Math.abs(far), 40) / 1.2;
    let u = 6;
    for (let i = 0; i < 8; i++) u = Math.log(d * (1 + u));
    return u / Math.max(seconds - .1, .5);
  };

  /* ---------- where the stops are ---------- */
  function layout(marks) {
    /* only where the film still agrees with the page: otherwise the reader, or a reload, has just moved it */
    const before = ready ? journey() : null;
    /* never under a finger or a trackpad's fading tail: moving the page would end their scroll */
    const resting = mode === 'idle' && !held && performance.now() - lastOwn > PACE.stream && Math.abs(x - scrollY) < 2;
    H = view.clientHeight;
    max = Math.max(1, root.scrollHeight - innerHeight);
    const o = openRange(), t = PACE.seconds, mid = m => (m[0] + m[1]) / 2;
    const list = [['top', 0, t.stamp], ['stamp', o * .18, t.stamp], ['filed', o, t.filed],
      ['lamp', mid(marks.lamp), t.lamp], ['drawer', mid(marks.drawer), t.drawer], ['search', mid(marks.search), t.search], ['calendar', mid(marks.calendar), t.calendar], ['codes', mid(marks.codes), t.codes]];
    free = [];
    const add = (name, y, secs) => { if (y > list[list.length - 1][1] + 24 && y <= max + 1) list.push([name, Math.min(y, max), secs]); };
    /* a block of words: rest where it is whole. One taller than the window scrolls as any page does */
    const block = (el, name, secs, atFoot) => {
      const r = el.getBoundingClientRect(), top = r.top + scrollY, h = r.height, m = 12;
      if (h > H - 2 * m) {
        const a = top - m, b = top + h - H + m;
        free.push([a, b]);
        add(name, a, secs);
        add(`${name}-more`, b, t.read);
        return;
      }
      /* already whole at the stop before: no stop of its own */
      const last = list[list.length - 1][1];
      if (last > marks.codes[1] && top >= last && top + h <= last + H - m) return;
      if (atFoot) {
        const s = el.parentElement.getBoundingClientRect();
        add(name, s.bottom + scrollY - H, secs);
      } else add(name, top - m, secs);
    };
    $$('.night > section > .wrap').forEach((el, i) => block(el, `night${i}`, i ? t.read : t.night, getComputedStyle(el).position === 'sticky'));
    /* the last picture has a stop of its own only where it is a real step on from the words before it */
    if (marks.end[1] - list[list.length - 1][1] > H * .4) add('end', marks.end[1], t.end);
    const foot = $('.foot');
    if (foot && max - list[list.length - 1][1] > 24) {
      const top = foot.getBoundingClientRect().top + scrollY;
      if (foot.offsetHeight > H) { free.push([top, max]); add('foot', top, t.foot); }
      add('bottom', max, t.foot);
    }
    stations = list.map(([name, y, secs]) => ({ name, y: Math.round(y), secs }));
    ready = true;
    /* the same stop as before, wherever it now is */
    if (before && resting) restore(before);
    else if (goal) goal = stations.find(s => s.name === goal.name) || null;
    if (mode === 'travel' && !goal) cut();
  }

  /* the stop the reader is at, and how far on toward the next */
  function journey() {
    if (!ready) return null;
    const at = mode === 'travel' && goal ? goal.y : x;
    let i = 0;
    while (i < stations.length - 1 && stations[i + 1].y <= at + 2) i++;
    const a = stations[i], b = stations[i + 1];
    return { name: a.name, part: b ? clamp((at - a.y) / Math.max(b.y - a.y, 1), 0, 1) : 0 };
  }
  function restore(j) {
    if (!ready || !j) return;
    let i = stations.findIndex(s => s.name === j.name);
    if (i < 0) i = 0;
    const a = stations[i], b = stations[i + 1] || a;
    const y = a.y + (b.y - a.y) * (j.part < .02 ? 0 : j.part);
    if (Math.abs(y - scrollY) > 1) put(y);
    cut();
  }

  function put(y) {
    scrollTo({ top: y, behavior: 'instant' });
    wrote = scrollY;
  }
  /* the film is where the page is, without travelling */
  function cut() { x = scrollY; wrote = scrollY; v = 0; mode = 'idle'; goal = null; }

  /* ---------- going there ---------- */
  const after = (y, d) => d > 0 ? stations.find(s => s.y > y + 4) : [...stations].reverse().find(s => s.y < y - 4);
  function travel(to, seconds) {
    if (!to) return;
    const d = Math.sign(to.y - x) || 1;
    if (mode === 'idle' || v * d < 0) v = 0; // turning back answers at once
    w = stiffness(seconds, to.y - x);
    if (!v) v = PACE.kick * w * (to.y - x);
    mode = 'travel'; goal = to; way = d;
    advance(1 / 60); // the first of the way is under the hand, not a frame or two later
  }
  /* every click and every press goes one stop further, on the way or at rest */
  function onward(d) {
    const to = after(mode === 'travel' && d === way ? goal.y : x, d);
    if (to) travel(to, d > 0 ? to.secs : (after(to.y, 1) || to).secs);
  }
  /* the reader takes the page: whatever journey there was ends where it has got to */
  function drop() { if (mode === 'travel') { mode = 'chase'; goal = null; v = 0; } }
  /* is this a place the browser may scroll in by itself, going this way? */
  const scrolls = (el, d) => {
    for (; el && el !== document.body && el !== root; el = el.parentElement)
      if (el.scrollHeight > el.clientHeight + 1 && /auto|scroll/.test(getComputedStyle(el).overflowY)
        && (d > 0 ? el.scrollTop + el.clientHeight < el.scrollHeight - 1 : el.scrollTop > 0)) return true;
    return false;
  };
  const loose = d => free.some(([a, b]) => d > 0 ? scrollY >= a - 2 && scrollY < b - 2 : scrollY > a + 2 && scrollY <= b + 2);

  /* the way to a stop: a pull that starts firmly and comes to rest without passing it */
  function advance(dt) {
    let left = dt, there = false;
    while (left > 1e-6 && !there) {
      const h = Math.min(left, 1 / 240);
      left -= h;
      v += (w * w * (goal.y - x) - 2 * w * v) * h;
      x += v * h;
      there = (x - goal.y) * way >= 0 || Math.abs(goal.y - x) < 1.2 && Math.abs(v) < 40;
    }
    if (there) { x = goal.y; v = 0; mode = 'idle'; goal = null; }
    if (Math.abs(x - wrote) >= .5 || there) put(x);
    if (there) arrived(); // noted at once, so a reload right now comes back here
  }
  function step(dt) {
    if (!ready || natural) { x = scrollY; return x; }
    if (mode === 'travel') advance(Math.min(dt, .1));
    else {
      /* close behind, so the words and the picture stay together */
      const to = scrollY;
      x += (to - x) * (1 - Math.exp(-dt * PACE.follow));
      if (Math.abs(to - x) < .5) { x = to; mode = 'idle'; }
      else mode = 'chase';
    }
    return x;
  }

  /* ---------- the visitor ---------- */
  addEventListener('scroll', () => {
    const y = scrollY;
    if (Math.abs(y - wrote) <= 2) return; // our own
    wrote = y;
    mode = 'chase'; goal = null; v = 0;
    lastOwn = performance.now();
  }, { passive: true });

  /* A wheel with clicks goes a stop for each. Anything else, or anything in doubt, is a trackpad and
     scrolls the page by itself: that never feels broken. */
  let pad = -1e4;
  addEventListener('wheel', e => {
    /* a click reads in steps of 120 that are not three to the pixel, or in lines; a trackpad's events read
       three to the pixel. (The event's own time: a busy page hands events over late.) */
    const legacy = e.wheelDeltaY || 0;
    const notch = e.deltaMode === 1 || Math.abs(legacy) >= 120 && legacy % 120 === 0 && Math.abs(legacy + 3 * e.deltaY) > 1;
    const stream = e.timeStamp - pad < PACE.stream;
    if (!notch) pad = e.timeStamp;
    const d = Math.sign(e.deltaY);
    if (!ready || natural || !notch || stream || e.ctrlKey || !d || Math.abs(e.deltaX) > Math.abs(e.deltaY)
      || mode !== 'travel' && loose(d) || scrolls(e.target, d)) { drop(); return; }
    e.preventDefault();
    onward(d);
  }, { passive: false });

  addEventListener('touchstart', () => { held = true; drop(); }, { passive: true });
  for (const type of ['touchend', 'touchcancel']) addEventListener(type, e => { held = e.touches.length > 0; lastOwn = performance.now(); }, { passive: true });
  addEventListener('pointerdown', e => { drop(); if (e.pointerType !== 'touch') held = true; }, { passive: true });
  for (const type of ['pointerup', 'pointercancel']) addEventListener(type, e => { if (e.pointerType !== 'touch') held = false; }, { passive: true });

  addEventListener('keydown', e => {
    const d = e.key === 'ArrowDown' || e.key === 'PageDown' || e.key === ' ' && !e.shiftKey ? 1
      : e.key === 'ArrowUp' || e.key === 'PageUp' || e.key === ' ' ? -1 : 0;
    const jump = e.key === 'Home' || e.key === 'End';
    const ours = (d || jump) && ready && !natural && !e.defaultPrevented && !e.metaKey && !e.ctrlKey && !e.altKey
      && !e.target.closest?.('input, textarea, select, [contenteditable]')
      && !(e.key === ' ' && e.target.closest?.('button, a, summary'));
    if (!ours || !jump && mode !== 'travel' && loose(d)) { drop(); return; }
    e.preventDefault();
    if (jump) travel(e.key === 'Home' ? stations[0] : stations[stations.length - 1], PACE.far);
    else if (!e.repeat) onward(d);
  });

  /* tabbing to a control brings its stop with it, at once: focus is never off the screen */
  addEventListener('focusin', e => {
    if (!ready || natural || !e.target.matches(':focus-visible')) return;
    const el = e.target, top = el.getBoundingClientRect().top + scrollY;
    let to = null;
    if (el.closest('.view, .bar')) { if (scrollY > openRange() + 2) to = 0; }
    else {
      const stop = el.closest('[data-stop]');
      const s = stop && stations.find(s => s.name === stop.dataset.stop);
      if (s) to = s.y;
      else {
        const r = el.getBoundingClientRect();
        /* the latest stop that shows the whole control */
        const fit = [...stations].reverse().find(s => s.y > openRange() && top - s.y > 8 && top + r.height - s.y < H - 8);
        if (fit && !free.some(([a, b]) => scrollY >= a && scrollY <= b)) to = fit.y;
        else if (r.top < 0 || r.bottom > H) to = clamp(top - H * .4, 0, max);
      }
    }
    if (to !== null && Math.abs(scrollY - to) > 2) put(to);
    if (to !== null || mode === 'travel') cut();
  });

  return {
    layout, step, restore, cut,
    place() {}, release() {},
    /* for checks: the film follows the scroll exactly */
    plain(on) { natural = on; cut(); moved(); },
    get film() { return x; },
    get moving() { return mode !== 'idle'; },
    get journey() { return journey(); },
    get stations() { return stations.map(s => [s.name, s.y]); }
  };
}
