// Scrolling the landing page: it moves with the hand, at once and by as far as the hand asked.
// Usage: node site/serve.mjs 8793 & node site/check-scroll.mjs 8793   (REPORT=<file> saves the numbers, ONLY=<words> picks checks)
import assert from 'node:assert/strict';
import { writeFileSync } from 'node:fs';
import { chromium } from '@playwright/test';

const url = `http://localhost:${process.argv[2] || 8793}/`;
const browser = await chromium.launch({ channel: 'chromium', args: ['--use-angle=metal', '--enable-gpu'] });
const numbers = {};

const opened = async (more = {}) => {
  const context = await browser.newContext({ viewport: { width: 1440, height: 820 }, ...more });
  const page = await context.newPage();
  page.errors = [];
  page.on('pageerror', e => page.errors.push(String(e)));
  await page.goto(url, { waitUntil: 'load' });
  await page.waitForFunction(() => window.__film?.pace(), null, { timeout: 20000 });
  await page.waitForTimeout(800);
  page.cdp = await context.newCDPSession(page);
  return page;
};
/* every frame: the time, where the page is, where the film is */
const record = page => page.evaluate(() => {
  const log = window.log = [];
  const f = () => { if (window.log !== log) return; log.push([performance.now(), scrollY, __film.pace().film]); requestAnimationFrame(f); };
  f();
});
const logged = page => page.evaluate(() => { const l = window.log; window.log = null; return l; });
/* from the moment the browser was given the input to the first frame that had moved */
const firstMove = async (page, send) => {
  await page.evaluate(() => {
    window.first = null;
    const types = ['wheel', 'keydown', 'touchmove'], from = scrollY;
    const seen = e => {
      for (const t of types) removeEventListener(t, seen, true);
      const t0 = e.timeStamp;
      const f = () => { if (Math.abs(scrollY - from) >= .5) window.first = performance.now() - t0; else if (performance.now() - t0 < 3000) requestAnimationFrame(f); else window.first = 9999; };
      requestAnimationFrame(f);
    };
    for (const t of types) addEventListener(t, seen, true);
  });
  await send();
  await page.waitForFunction(() => window.first !== null, null, { timeout: 5000 }).catch(() => {});
  return Math.round(await page.evaluate(() => window.first ?? 9999));
};
const rested = page => page.waitForFunction(() => {
  if (window.lastY !== scrollY || __film.pace().moving) { window.lastY = scrollY; window.since = performance.now(); return false; }
  return performance.now() - window.since > 500;
}, null, { polling: 50, timeout: 20000 });
/* how far the film ever is behind the page, in milliseconds: the age of the newest place of the page it has reached.
   And whether it went past the page or went against the way the page was going. */
const follows = log => {
  let lag = 0, past = 0;
  const way = Math.sign(log.at(-1)[1] - log[0][1]) || 1;
  for (let i = 1; i < log.length; i++) {
    const [t, y, film] = log[i];
    past = Math.max(past, (film - y) * way);
    if (Math.abs(y - film) <= 2) continue;
    let j = i;
    while (j > 0 && (film - log[j][1]) * way < -2) j--;
    lag = Math.max(lag, t - log[j][0]);
  }
  let against = 0, far = log[0][1];
  for (const [, y] of log) { far = way > 0 ? Math.max(far, y) : Math.min(far, y); against = Math.max(against, (far - y) * way); }
  return { lag: Math.round(lag), past: Math.round(past), against: Math.round(against) };
};
/* a Mac swipe: fingers for 150 ms, then a tail fading over about 1.1 s, one event every 16 ms. The events are
   made up, so the page is scrolled here by each one the script does not stop. */
const swipes = (page, gap, count, peak = 40) => page.evaluate(async ([gap, count, peak]) => {
  const shape = t => t < 60 ? peak * t / 60 : t < 150 ? peak : peak * Math.exp(-(t - 150) / 260);
  let given = 0;
  for (let k = 0; k < count; k++) {
    const t0 = performance.now();
    await new Promise(done => {
      const f = () => {
        const u = performance.now() - t0, d = u > 1300 ? 0 : Math.round(shape(u));
        if (d >= 1) {
          given += d;
          const e = new WheelEvent('wheel', { deltaY: d, bubbles: true, cancelable: true });
          if ((document.elementFromPoint(720, 400) || document.body).dispatchEvent(e)) scrollBy({ top: d, behavior: 'instant' });
        }
        if (u < gap) requestAnimationFrame(f); else done();
      };
      f();
    });
  }
  await new Promise(r => setTimeout(r, 700));
  return given;
}, [gap, count, peak]);
/* the parts of the page and the paper each one's words are on */
const PARTS = { check: '#check .wrap>div:not(.check-paper)', folders: '#folders .wrap>div', search: '#search .wrap>div', calendar: '#calendar .wrap>div', offline: '.offline .wrap', stands: '.stands .wrap', support: '.support .wrap', end: '.end h2' };
const readable = page => page.evaluate(parts => {
  const seen = window.seen = {}, span = {};
  let last = performance.now();
  const whole = q => { const e = document.querySelector(q), r = e.getBoundingClientRect(); return r.height > 0 && r.top >= -1 && r.bottom <= innerHeight + 1 && +getComputedStyle(e).opacity > .9; };
  const f = () => {
    const now = performance.now();
    for (const [k, q] of Object.entries(parts)) if (whole(q)) seen[k] = (seen[k] || 0) + now - last;
    last = now;
    requestAnimationFrame(f);
  };
  f();
}, PARTS);

const checks = {
  async 'one swipe moves the page at once, by as far as the swipe'(open) {
    const page = await open();
    const first = await firstMove(page, async () => { page.given = swipes(page, 1400, 1); });
    const given = await page.given, moved = await page.evaluate(() => scrollY);
    numbers['swipe: first movement, ms'] = first;
    numbers['swipe: px asked / px moved'] = `${given} / ${Math.round(moved)}`;
    assert.ok(first <= 50, `first movement after ${first} ms`);
    assert.ok(Math.abs(moved - given) <= given * .05, `${Math.round(moved)} px of ${given}`);
    assert.deepEqual(page.errors, []);
  },
  ...Object.fromEntries([400, 700, 1000].map(gap => [`six swipes ${gap} ms apart move six swipes`, async open => {
    const page = await open();
    await record(page);
    const given = await swipes(page, gap, 6), moved = await page.evaluate(() => scrollY), m = follows(await logged(page));
    numbers[`6 swipes ${gap} ms apart: px asked / px moved`] = `${given} / ${Math.round(moved)}`;
    numbers[`6 swipes ${gap} ms apart: film behind ms / past px / against px`] = `${m.lag} / ${m.past} / ${m.against}`;
    assert.ok(Math.abs(moved - given) <= given * .05, `${Math.round(moved)} px of ${given}`);
    assert.ok(m.lag <= 120, `the film is ${m.lag} ms behind`);
    assert.ok(m.past <= 1, `the film is ${m.past} px past the page`);
    assert.ok(m.against <= 1, `the page went ${m.against} px against the hand`);
    assert.deepEqual(page.errors, []);
  }])),
  async 'the browser\'s own trackpad gesture is followed, down and back up'(open) {
    const page = await open();
    for (const [way, distance] of [['down', -2000], ['up', 1200]]) {
      const from = await page.evaluate(() => scrollY);
      await record(page);
      await page.cdp.send('Input.synthesizeScrollGesture', { x: 720, y: 400, yDistance: distance, speed: 1600, gestureSourceType: 'mouse' });
      await page.waitForTimeout(900);
      const moved = await page.evaluate(() => scrollY) - from, m = follows(await logged(page));
      numbers[`gesture ${way}: px asked / moved, film behind ms, past px, against px`] = `${-distance} / ${Math.round(moved)}, ${m.lag}, ${m.past}, ${m.against}`;
      assert.ok(Math.abs(moved + distance) <= Math.abs(distance) * .05, `${way}: ${Math.round(moved)} px of ${-distance}`);
      assert.ok(m.lag <= 120 && m.past <= 1 && m.against <= 1, `${way}: ${JSON.stringify(m)}`);
    }
  },
  async 'a finger moves the page with it'(open) {
    const page = await open({ viewport: { width: 390, height: 844 }, hasTouch: true, isMobile: true });
    await record(page);
    await page.cdp.send('Input.synthesizeScrollGesture', { x: 195, y: 700, yDistance: -500, speed: 900, gestureSourceType: 'touch', preventFling: true });
    await page.waitForTimeout(900);
    const moved = await page.evaluate(() => scrollY), m = follows(await logged(page));
    numbers['finger 500 px: moved, film behind ms'] = `${Math.round(moved)}, ${m.lag}`;
    assert.ok(Math.abs(moved - 500) <= 40, `${Math.round(moved)} px of 500`);
    assert.ok(m.lag <= 120 && m.past <= 1 && m.against <= 1, JSON.stringify(m));
    /* and by hand, one event at a time, upward again */
    const touch = (type, y) => page.cdp.send('Input.dispatchTouchEvent', { type, touchPoints: y === undefined ? [] : [{ x: 195, y }] });
    await touch('touchStart', 300);
    for (let y = 312; y <= 600; y += 12) await touch('touchMove', y);
    await page.waitForTimeout(300);
    await touch('touchEnd');
    await page.waitForTimeout(600);
    const back = moved - await page.evaluate(() => scrollY);
    assert.ok(back >= 250, `a finger drawn down 300 px moved the page back ${Math.round(back)} px`);
  },
  async 'three wheel clicks go three stops, and turning back answers at once'(open) {
    const page = await open();
    await page.waitForFunction(() => __film.pace().stations.length > 6);
    const stations = await page.evaluate(() => __film.pace().stations);
    const click = (deltaY = 120) => page.cdp.send('Input.dispatchMouseEvent', { type: 'mouseWheel', x: 720, y: 400, deltaX: 0, deltaY });
    const first = await firstMove(page, () => click());
    for (let i = 0; i < 2; i++) { await page.waitForTimeout(150); await click(); }
    await rested(page);
    const at = await page.evaluate(() => scrollY);
    numbers['wheel: first movement ms'] = first;
    numbers['wheel: three clicks end at px (third stop)'] = `${Math.round(at)} (${stations[3][1]})`;
    assert.ok(first <= 50, `first movement after ${first} ms`);
    assert.ok(Math.abs(at - stations[3][1]) <= 2, `three clicks ended at ${Math.round(at)}, the third stop is ${stations[3][1]}`);
    const one = await page.evaluate(() => performance.now());
    await record(page);
    await click();
    await rested(page);
    const took = (await logged(page)), done = took.find(l => Math.abs(l[1] - stations[4][1]) < 4);
    numbers['wheel: one click, seconds to its stop'] = done ? ((done[0] - one) / 1000).toFixed(1) : 'never';
    assert.ok(done && done[0] - one > 1200, `one click must be unhurried: ${done && Math.round(done[0] - one)} ms`);
    await click();
    await page.waitForTimeout(500);
    const turned = await firstMove(page, () => click(-120));
    numbers['wheel: turning back, ms'] = turned;
    const mid = await page.evaluate(() => scrollY);
    await page.waitForTimeout(200);
    assert.ok(turned <= 50 && await page.evaluate(() => scrollY) < mid, `turning back took ${turned} ms`);
    assert.deepEqual(page.errors, []);
  },
  async 'every press of a key counts and starts at once'(open) {
    const page = await open();
    await page.waitForFunction(() => __film.pace().stations.length > 6);
    const stations = await page.evaluate(() => __film.pace().stations);
    const first = await firstMove(page, () => page.keyboard.press('ArrowDown'));
    await page.keyboard.press('PageDown');
    await page.keyboard.press('Space');
    await rested(page);
    const at = await page.evaluate(() => scrollY);
    numbers['keys: first movement ms'] = first;
    numbers['keys: three presses end at px (third stop)'] = `${Math.round(at)} (${stations[3][1]})`;
    assert.ok(first <= 50, `first movement after ${first} ms`);
    assert.ok(Math.abs(at - stations[3][1]) <= 2, `three presses ended at ${Math.round(at)}, not ${stations[3][1]}`);
    const end = await firstMove(page, () => page.keyboard.press('End'));
    assert.ok(end <= 50, `End started after ${end} ms`);
    await rested(page);
    assert.ok(await page.evaluate(() => scrollY >= document.documentElement.scrollHeight - innerHeight - 2), 'End did not reach the end');
    /* a trackpad takes over from a key in the middle of the way */
    await page.keyboard.press('Home');
    await page.waitForTimeout(600);
    const mid = await page.evaluate(() => scrollY);
    await page.cdp.send('Input.synthesizeScrollGesture', { x: 720, y: 400, yDistance: -200, speed: 1600, gestureSourceType: 'mouse' });
    await page.waitForTimeout(700);
    const then = await page.evaluate(() => scrollY);
    await page.waitForTimeout(700);
    const later = await page.evaluate(() => scrollY);
    assert.ok(Math.abs(later - then) < 2, `the key's journey went on after the hand: ${Math.round(mid)}, ${Math.round(then)}, ${Math.round(later)}`);
  },
  async 'wherever the hand stops, the page stays'(open) {
    const page = await open();
    for (const part of [.04, .13, .31, .52, .77]) {
      const y = await page.evaluate(p => { scrollBy({ top: Math.round(p * (document.documentElement.scrollHeight - innerHeight)) - scrollY, behavior: 'instant' }); return scrollY; }, part);
      await page.waitForTimeout(1500);
      const now = await page.evaluate(() => scrollY);
      assert.ok(Math.abs(now - y) < 2, `left at ${y}, the page went on to ${now}`);
    }
  },
  async 'zoom, sideways swipes, lists, links, reload and Tab are left alone'(open) {
    const page = await open();
    const stopped = init => page.evaluate(init => !document.querySelector('#folders').dispatchEvent(new WheelEvent('wheel', { bubbles: true, cancelable: true, ...init })), init);
    assert.ok(!await stopped({ deltaY: 120, ctrlKey: true }), 'ctrl+wheel was taken from the browser');
    assert.ok(!await stopped({ deltaX: 200, deltaY: 10 }), 'a sideways swipe was taken from the browser');
    await page.evaluate(() => {
      const box = document.createElement('div');
      box.id = 'inner-list';
      box.style.cssText = 'position:fixed;left:600px;top:300px;width:200px;height:200px;overflow:auto;z-index:99';
      /* sized by script: the page's content policy allows no style written into the markup */
      box.append(Object.assign(document.createElement('p'), { textContent: 'a list' }));
      box.firstChild.style.height = '2000px';
      document.body.append(box);
    });
    await page.cdp.send('Input.dispatchMouseEvent', { type: 'mouseWheel', x: 700, y: 400, deltaX: 0, deltaY: 120 });
    await page.waitForTimeout(600);
    assert.deepEqual(await page.evaluate(() => [document.querySelector('#inner-list').scrollTop > 0, scrollY]), [true, 0], 'a click over a list must scroll the list');
    await page.evaluate(() => { document.querySelector('#inner-list').remove(); location.hash = 'search'; });
    await rested(page);
    const at = () => page.evaluate(() => [Math.round(scrollY), Math.round(__film.pace().film), Math.round(document.querySelector('#search').getBoundingClientRect().top)]);
    const [y, film, top] = await at();
    assert.ok(Math.abs(top) <= 2 && Math.abs(film - y) <= 2, `a link to a part: ${[y, film, top]}`);
    await page.evaluate(() => scrollBy({ top: 137, behavior: 'instant' }));
    await page.waitForTimeout(800);
    await page.reload();
    await page.waitForFunction(() => window.__film?.pace(), null, { timeout: 20000 });
    await page.waitForTimeout(1200);
    assert.ok(Math.abs(await page.evaluate(() => scrollY) - y - 137) <= 30, // kept by its place between two stops, which settle a little as the page loads
      `a reload came back to ${await page.evaluate(() => scrollY)}, not ${y + 137}`);
    await page.evaluate(() => scrollTo({ top: 0, behavior: 'instant' }));
    for (let i = 0; i < 24; i++) {
      await page.keyboard.press('Tab');
      await page.waitForTimeout(150);
      const off = await page.evaluate(() => { const e = document.activeElement, r = e.getBoundingClientRect(); return r.height && (r.bottom > innerHeight + 1 || r.top < -1) ? `${e.tagName} ${e.textContent.trim().slice(0, 30)} at ${Math.round(r.top)}` : ''; });
      assert.equal(off, '', 'focus is off the screen');
    }
    assert.deepEqual(page.errors, []);
  },
  /* a phone's bar sliding away resizes the window, and the stops are then measured again */
  async 'measuring the stops again never moves a page on the move'(open) {
    const page = await open({ viewport: { width: 390, height: 844 }, hasTouch: true, isMobile: true });
    for (const distance of [-1800, 700]) {
      const from = await page.evaluate(() => scrollY);
      await page.evaluate(() => { window.again = setInterval(() => { dispatchEvent(new Event('resize')); dispatchEvent(new Event('ligpit:moved')); }, 90); });
      await page.cdp.send('Input.synthesizeScrollGesture', { x: 195, y: 600, yDistance: distance, speed: 1200, gestureSourceType: 'touch', preventFling: true });
      await page.waitForTimeout(900);
      await page.evaluate(() => clearInterval(window.again));
      const moved = await page.evaluate(() => scrollY) - from;
      assert.ok(Math.abs(moved + distance) <= 45, `${Math.round(moved)} px of ${-distance}`);
    }
  },
  async 'with reduced motion the page scrolls as any page does'(open) {
    const context = await browser.newContext({ viewport: { width: 1440, height: 820 }, reducedMotion: 'reduce' });
    const page = await context.newPage();
    await page.goto(url);
    const cdp = await context.newCDPSession(page);
    await cdp.send('Input.dispatchMouseEvent', { type: 'mouseWheel', x: 700, y: 400, deltaX: 0, deltaY: 300 });
    await page.waitForTimeout(600);
    const moved = await page.evaluate(() => scrollY);
    await context.close();
    assert.ok(Math.abs(moved - 300) <= 5, `${moved} px of 300`);
  },
  async 'the first 100 px change the picture'(open) {
    const page = await open();
    const share = await page.evaluate(() => {
      const src = document.querySelector('#film-back'), g = new OffscreenCanvas(360, 205).getContext('2d', { willReadFrequently: true });
      const shot = y => { __film.at(y); g.drawImage(src, 0, 0, 360, 205); return g.getImageData(0, 0, 360, 205).data; };
      __film.manual(true);
      const a = shot(0), b = shot(100);
      let n = 0;
      for (let i = 0; i < a.length; i += 4) if (Math.abs(a[i] - b[i]) + Math.abs(a[i + 1] - b[i + 1]) + Math.abs(a[i + 2] - b[i + 2]) > 30) n++;
      return Math.round(n / (a.length / 4) * 100);
    });
    numbers['first 100 px: share of the picture that changed, %'] = share;
    assert.ok(share >= 10, `only ${share}% of the picture changed`);
  },
  async 'about eight swipes go from top to bottom, and the words of each part can be read on the way'(open) {
    const page = await open();
    await readable(page);
    const max = await page.evaluate(() => document.documentElement.scrollHeight - innerHeight);
    let n = 0, given = 0;
    while (n < 14 && await page.evaluate(() => scrollY < document.documentElement.scrollHeight - innerHeight - 2)) { given += await swipes(page, 1500, 1); n++; }
    const seen = await page.evaluate(() => window.seen);
    numbers['page height to scroll, px'] = max;
    numbers['swipes from top to bottom'] = n;
    numbers['words whole on the way, seconds'] = Object.keys(PARTS).map(k => `${k} ${((seen[k] || 0) / 1000).toFixed(1)}`).join(', ');
    assert.ok(n <= 9, `${n} swipes`);
    /* where a swipe ends is the visitor's own affair, so what is asked for is room to stop in: how many px of
       scrolling show all the words of each part (the edge of their paper aside) */
    const room = await page.evaluate(async parts => {
      const out = Object.fromEntries(Object.keys(parts).map(k => [k, 0])), max = document.documentElement.scrollHeight - innerHeight;
      for (let y = 0; y <= max; y += 20) {
        scrollTo({ top: y, behavior: 'instant' });
        await new Promise(requestAnimationFrame);
        for (const [k, q] of Object.entries(parts)) {
          const e = document.querySelector(q), r = e.getBoundingClientRect(), s = getComputedStyle(e);
          if (r.height && r.top + parseFloat(s.paddingTop) >= 0 && r.bottom - parseFloat(s.paddingBottom) <= innerHeight && +s.opacity > .9) out[k] += 20;
        }
      }
      return out;
    }, PARTS);
    numbers['words whole over, px of scrolling'] = Object.entries(room).map(([k, v]) => `${k} ${v}`).join(', ');
    const short = Object.keys(PARTS).filter(k => room[k] < 150);
    assert.deepEqual(short, [], `too little room to read: ${short.map(k => `${k} ${room[k]} px`)}`);
  }
};

/* at most three pages at a time */
const only = process.env.ONLY, queue = Object.entries(checks).filter(([name]) => !only || name.includes(only));
let failed = 0;
const started = Date.now();
await Promise.all([1, 2, 3].map(async () => {
  for (let next; (next = queue.shift());) {
    const [name, check] = next, mine = [];
    const open = async more => { const page = await opened(more); mine.push(page.context()); return page; };
    try { await check(open); console.log('ok  ', name); }
    catch (e) { failed++; console.log('FAIL', name, '-', e.message.split('\n')[0]); }
    for (const context of mine) await context.close();
  }
}));
console.log(numbers);
console.log(`${((Date.now() - started) / 1000).toFixed(0)} s`);
if (process.env.REPORT) writeFileSync(process.env.REPORT, JSON.stringify(numbers, null, 1));
await browser.close();
process.exit(failed ? 1 : 0);
