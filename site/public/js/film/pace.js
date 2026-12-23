/* The page is read one stop at a time. One wheel notch, one swipe (with all of its tail), one press of
   an arrow or page key moves on by one stop, and the film travels there. While it travels the scroll
   position travels with it, so the scroll bar, the slips of paper and the picture never part.

   The browser still scrolls by itself where that is what is wanted: a drag of the scroll bar, find in
   page, links to a part, and any block of words taller than the window. */

/* ---------- the numbers to tune ---------- */
export const PACE = {
  /* seconds from one stop to the next, longer where there is more to see */
  seconds: { stamp: 2.3, filed: 2.8, lamp: 2.6, drawer: 2.5, search: 2.75, calendar: 2.3, night: 2.45, read: 2.2, end: 2.5, foot: 2.2 },
  far: 3.5,        // seconds for Home, End and other long jumps
  hurry: 1.3,      // how much firmer the pull is once a second stop has been asked for
  start: 2.6,      // how soon the pull reaches full strength; lower is a softer start
  tempo: .65,      // the speed of the papers, drawers and stamp, as a share of their own clock
  swipe: 30,       // px a finger moves before it counts
  nudge: 14,       // px a trackpad moves before it counts
  rest: 220,       // ms without a wheel event after which the next one is a new gesture
  settle: 350      // ms of quiet after the reader's own scrolling before the film goes to a stop
};

const clamp = (x, a, b) => Math.min(b, Math.max(a, x));

export function makePace({ view, openRange, moved, arrived }) {
  const root = document.documentElement;
  const $ = (s, r = document) => r.querySelector(s), $$ = s => [...document.querySelectorAll(s)];
  let H = 1, max = 1, stations = [], free = [], ready = false;
  /* idle: resting. travel: going to a stop, and taking the scroll bar along. chase: the reader has moved
     the page, and the film is catching up with it. */
  let mode = 'idle', x = scrollY, v = 0, g = x, w = 2.8, wWanted = 2.8, goal = null, way = 1;
  let wrote = scrollY, natural = false, held = false, finding = false, queued = false, lastOwn = 0, lastWay = 1, pending = false;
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
    const before = ready ? journey() : null, resting = mode === 'idle' && Math.abs(x - scrollY) < 2;
    H = view.clientHeight;
    max = Math.max(1, root.scrollHeight - innerHeight);
    const o = openRange(), t = PACE.seconds, mid = m => (m[0] + m[1]) / 2;
    const list = [['top', 0, t.stamp], ['stamp', o * .18, t.stamp], ['filed', o, t.filed],
      ['lamp', mid(marks.lamp), t.lamp], ['drawer', mid(marks.drawer), t.drawer], ['search', mid(marks.search), t.search], ['calendar', mid(marks.calendar), t.calendar]];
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
      if (last > marks.calendar[1] && top >= last && top + h <= last + H - m) return;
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
    put(a.y + (b.y - a.y) * (j.part < .02 ? 0 : j.part));
    cut();
  }

  function put(y) {
    scrollTo({ top: y, behavior: 'instant' });
    wrote = scrollY;
  }
  /* the film is where the page is, without travelling */
  function cut() { x = g = scrollY; wrote = scrollY; v = 0; mode = 'idle'; goal = null; pending = false; }

  /* ---------- going there ---------- */
  const after = (y, d) => d > 0 ? stations.find(s => s.y > y + 4) : [...stations].reverse().find(s => s.y < y - 4);
  function travel(to, seconds) {
    if (!to) return;
    const d = Math.sign(to.y - x) || 1;
    const k = stiffness(seconds, to.y - x);
    if (mode !== 'travel') { g = x; if (mode === 'idle' || v * d < 0) v = 0; w = k; }
    else if (v * d < 0) { v = 0; g = x; w = k; } // turning back answers at once
    mode = 'travel'; goal = to; way = d; wWanted = k; finding = false; pending = false; queued = false;
  }
  /* one gesture, one stop; a second while still on the way adds one more, and no further */
  function onward(d) {
    if (mode === 'travel' && goal && d === way) {
      const next = !queued && after(goal.y, d);
      if (!next) return;
      travel(next, Math.max(goal.secs, next.secs));
      wWanted *= PACE.hurry;
      queued = true;
      return;
    }
    const to = after(x, d);
    if (to) travel(to, d > 0 ? to.secs : (after(to.y, 1) || to).secs);
  }
  /* is this a place the browser may scroll in by itself, going this way? */
  const scrolls = (el, d) => {
    for (; el && el !== document.body && el !== root; el = el.parentElement)
      if (el.scrollHeight > el.clientHeight + 1 && /auto|scroll/.test(getComputedStyle(el).overflowY)
        && (d > 0 ? el.scrollTop + el.clientHeight < el.scrollHeight - 1 : el.scrollTop > 0)) return true;
    return false;
  };
  const loose = d => free.some(([a, b]) => d > 0 ? scrollY >= a - 2 && scrollY < b - 2 : scrollY > a + 2 && scrollY <= b + 2);

  function step(dt) {
    if (!ready || natural) { x = scrollY; return x; }
    let left = Math.min(dt, .1);
    if (mode === 'travel') {
      while (left > 1e-6) {
        const h = Math.min(left, 1 / 240);
        left -= h;
        w += (wWanted - w) * (1 - Math.exp(-h * 5));
        g += (goal.y - g) * (1 - Math.exp(-h * w * PACE.start));
        v += (w * w * (g - x) - 2 * w * v) * h;
        x += v * h;
        if ((x - goal.y) * way > 0) { x = goal.y; v = 0; }
      }
      const there = Math.abs(goal.y - x) < 1.2 && Math.abs(v) < 40;
      if (there) { x = goal.y; v = 0; mode = 'idle'; goal = null; }
      if (Math.abs(x - wrote) >= .5 || there) put(x);
      if (there) arrived(); // noted at once, so a reload right now comes back here
    } else {
      /* close behind, so the words and the picture stay together under a dragged scroll bar */
      const to = scrollY;
      x += (to - x) * (1 - Math.exp(-left * 14));
      v = 0;
      if (Math.abs(to - x) < .5) { x = to; mode = 'idle'; }
      settle();
    }
    return x;
  }

  /* after the reader's own scrolling, go on to a stop, unless they are in the middle of something */
  function settle() {
    if (!pending || held || finding || performance.now() - lastOwn < PACE.settle) return;
    pending = false;
    const y = scrollY;
    if (free.some(([a, b]) => y >= a - 2 && y <= b + 2) || stations.some(s => Math.abs(s.y - y) < 4)) return;
    const a = document.activeElement;
    if (a && a !== document.body && (a.matches('input,select,textarea') || a.matches(':focus-visible') && a.closest('.wrap,.foot'))) return;
    if (String(getSelection())) return;
    const ahead = after(y, lastWay), back = after(y, -lastWay);
    /* the nearer one, leaning the way the reader was going */
    const to = ahead && (!back || Math.abs(ahead.y - y) < Math.abs(back.y - y) * 2.5) ? ahead : back;
    if (to) travel(to, Math.min(to.secs, 1.8));
  }

  /* ---------- the visitor ---------- */
  addEventListener('scroll', () => {
    const y = scrollY;
    if (Math.abs(y - wrote) <= 2) return; // our own
    lastWay = y > wrote ? 1 : -1;
    wrote = y;
    mode = 'chase'; goal = null;
    lastOwn = performance.now();
    pending = true;
  }, { passive: true });

  /* a wheel or trackpad: the events of one gesture, tail and all, are one */
  let wheel = { at: -1e4, size: 0, way: 0, sum: 0, done: false, ours: false, began: 0, apart: true };
  addEventListener('wheel', e => {
    finding = false;
    if (!ready || natural || e.ctrlKey || Math.abs(e.deltaX) > Math.abs(e.deltaY) || !e.deltaY) return;
    /* (the event's own time: a busy page hands events over late, and must not split one swipe into two) */
    const now = e.timeStamp, dy = e.deltaY * (e.deltaMode === 1 ? 40 : e.deltaMode === 2 ? H : 1), size = Math.abs(dy), d = Math.sign(dy);
    /* a notch of a wheel reads in steps of 120; a trackpad's events read three to the pixel */
    const legacy = e.wheelDeltaY || 0;
    const notch = e.deltaMode === 1 || Math.abs(legacy) >= 120 && legacy % 120 === 0 && Math.abs(legacy + 3 * e.deltaY) > 1;
    const gap = now - wheel.at;
    /* a stall in the middle of a trackpad's fading tail does not make the rest of it a second gesture */
    const stalled = !wheel.apart && !notch && d === wheel.way && size < wheel.size && gap < 700;
    const fresh = gap > PACE.rest && !stalled || d !== wheel.way && size > 4
      /* another notch: events that have all come apart from each other are a wheel's, and a tail only ever fades */
      || wheel.apart && gap > 45 && size >= 40 && wheel.size >= 40 && (notch && size >= wheel.size || gap > 80 && size === wheel.size)
      || size >= 30 && size > wheel.size * 2.5 && now - wheel.began > 300; // a new swipe on top of a tail
    if (fresh) wheel = { at: now, size, way: d, sum: 0, done: false, ours: !loose(d) && !scrolls(e.target, d), began: now, apart: true };
    else if (gap <= 45) wheel.apart = false; // events this close together are a trackpad's
    wheel.at = now; wheel.size = size; wheel.sum += size;
    if (!wheel.ours) return;
    e.preventDefault();
    if (!wheel.done && (notch || wheel.sum >= PACE.nudge)) { wheel.done = true; onward(wheel.way); }
  }, { passive: false });

  /* a finger */
  let touch = null;
  addEventListener('touchstart', e => {
    finding = false;
    held = true;
    touch = e.touches.length === 1 ? { x: e.touches[0].clientX, y: e.touches[0].clientY, done: false, ours: null } : null;
  }, { passive: true });
  addEventListener('touchmove', e => {
    if (!ready || natural || !touch || e.touches.length !== 1) return;
    const dy = touch.y - e.touches[0].clientY, dx = touch.x - e.touches[0].clientX;
    if (touch.ours === null) {
      if (Math.abs(dy) < 2 && Math.abs(dx) < 2) { if (!loose(1) && !loose(-1)) e.preventDefault(); return; }
      touch.ours = Math.abs(dy) >= Math.abs(dx) && !loose(Math.sign(dy) || 1) && !scrolls(e.target, Math.sign(dy) || 1);
    }
    if (!touch.ours) return;
    if (e.cancelable) e.preventDefault();
    if (!touch.done && Math.abs(dy) >= PACE.swipe) { touch.done = true; onward(Math.sign(dy)); }
  }, { passive: false });
  for (const type of ['touchend', 'touchcancel']) addEventListener(type, () => { held = false; touch = null; lastOwn = performance.now(); }, { passive: true });
  addEventListener('pointerdown', e => { if (e.pointerType !== 'touch') held = true; }, { passive: true });
  for (const type of ['pointerup', 'pointercancel']) addEventListener(type, () => { held = false; lastOwn = performance.now(); }, { passive: true });

  addEventListener('keydown', e => {
    if (e.key === 'F3' || (e.metaKey || e.ctrlKey) && /^[fg]$/i.test(e.key)) { finding = true; return; }
    if (!ready || natural || e.defaultPrevented || e.metaKey || e.ctrlKey || e.altKey) return;
    if (e.target.closest?.('input, textarea, select, [contenteditable]')) return;
    if (e.key === ' ' && e.target.closest?.('button, a, summary')) return;
    if (e.key === 'Home' || e.key === 'End') {
      e.preventDefault();
      travel(e.key === 'Home' ? stations[0] : stations[stations.length - 1], PACE.far);
      return;
    }
    const d = e.key === 'ArrowDown' || e.key === 'PageDown' || e.key === ' ' && !e.shiftKey ? 1
      : e.key === 'ArrowUp' || e.key === 'PageUp' || e.key === ' ' ? -1 : 0;
    if (!d || loose(d)) return;
    e.preventDefault();
    if (!e.repeat) onward(d);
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
