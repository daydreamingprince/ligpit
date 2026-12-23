/* The opening film: a storm of paper in evening light, and you put it away.
   Every pose is a function of two things, the clock and how far the page has been scrolled,
   plus the sheets the visitor has filed. Nothing depends on the frame rate. */
import * as THREE from '../../vendor/three/three.module.js';
import { shared } from './light.js';
import { atlas, heroPage, stampInks, inkAt, canvas } from './art.js';
import { room, stampTool, canvasTexture, PIGMENT, SHELVES } from './room.js';
import { paperSheets } from './paper.js';
import { sounds } from './sound.js';
import { solids } from './solids.js';
import { makeStops } from './stops.js';
import { makePace, PACE } from './pace.js';

const root = document.documentElement;
const $ = s => document.querySelector(s);
const { clamp, lerp } = THREE.MathUtils;
const ramp = (a, b, x) => clamp((x - a) / (b - a), 0, 1);
const smooth = (a, b, x) => { const t = ramp(a, b, x); return t * t * (3 - 2 * t); };
const inOut = t => (t < .5 ? 4 * t * t * t : 1 - (-2 * t + 2) ** 3 / 2);
const V = (x = 0, y = 0, z = 0) => new THREE.Vector3(x, y, z);
const Q = () => new THREE.Quaternion();
const E = new THREE.Euler();
const quat = (q, x, y, z) => q.setFromEuler(E.set(x, y, z));

/* seeded, so the same moment always looks the same */
function random(seed) {
  return () => { seed = (seed * 16807) % 2147483647; return seed / 2147483647; };
}

const stillMode = () => {
  root.classList.remove('film');
  root.classList.add('still');
  dispatchEvent(new Event('resize')); // the desk measures itself again
};
window.ligpitFilm = true; // the script arrived, so boot.js need not fall back

async function start() {
  const screen = $('.screen'), view = $('.view');
  const backCanvas = $('#film-back');
  const dark = matchMedia('(prefers-color-scheme: dark)');
  const night = dark.matches;
  dark.addEventListener('change', () => location.reload()); // the room is lit and painted for one theme

  await Promise.all(['400 20px "IBM Plex Sans"', '600 20px "IBM Plex Sans"', '400 20px "IBM Plex Mono"', '500 20px "IBM Plex Mono"'].map(f => document.fonts.load(f)));

  let renderer;
  try {
    renderer = new THREE.WebGLRenderer({ canvas: backCanvas, antialias: false, powerPreference: 'high-performance' });
  } catch { stillMode(); return; }
  renderer.outputColorSpace = THREE.LinearSRGBColorSpace;

  /* ---------- light ---------- */
  shared.uNight.value = night ? 1 : 0;
  shared.uSun.value.setRGB(...(night ? [.045, .065, .12] : [.98, .73, .47]));
  shared.uSky.value.setRGB(...(night ? [.175, .19, .26] : [.70, .67, .68]));
  shared.uBounce.value.setRGB(...(night ? [.13, .1, .085] : [.52, .42, .34]));
  shared.uLamp.value.setRGB(1.05, .76, .44);

  /* ---------- the room ---------- */
  const scene = new THREE.Scene();
  const camera = new THREE.PerspectiveCamera(34, 1.6, .1, 80);
  const set = room(scene, night);
  const stamp = stampTool();
  scene.add(stamp);
  const air_ = solids(set, stamp); // the open air of the room

  const sheetAtlas = atlas();
  const atlasTex = canvasTexture(sheetAtlas.canvas);
  const inkTex = canvasTexture(stampInks(SHELVES, PIGMENT));

  const phone = () => view.clientWidth / view.clientHeight < .95; // an upright screen
  const N = phone() ? 36 : 54; // fewer, with air between them
  const rnd = random(20261222);

  const flock = paperSheets(atlasTex, inkTex, N);
  const hero = paperSheets(canvasTexture(heroPage()), inkTex, 1);
  scene.add(flock.mesh, hero.mesh);

  const HERO_W = .54, HERO_H = .54 * 1500 / 1100;

  function sheet(i, set, k) {
    const cell = sheetAtlas.cells[i % sheetAtlas.cells.length];
    set.uv.array.set(cell.uv, k * 4);
    const big = .82 + rnd() * .36;
    const p = {
      w: cell.w * big, h: cell.h * big, drawer: cell.drawer, big, ink: cell.ink,
      r: Array.from({ length: 12 }, rnd),
      curlX: (rnd() - .5) * .55, curlY: (rnd() - .5) * .45,
      off: V(), vel: V(), spin: 0, spinV: 0, filed: null, inked: false,
      pos: V(), q: Q(), home: V(), size: 1, k: 0, free: 1
    };
    set.bend.array.set([p.curlX, p.curlY, .4 + rnd() * .5, rnd() * 6.3], k * 4);
    set.fx.array.set([cell.drawer, 0, 0, 1], k * 4);
    set.ink.array.set(cell.ink, k * 4);
    return p;
  }
  const papers = Array.from({ length: N }, (_, i) => sheet(i, flock, i));
  const star = sheet(0, hero, 0);
  Object.assign(star, { w: HERO_W, h: HERO_H, drawer: 1, big: 1, curlX: .06, curlY: .04 });
  hero.uv.array.set([0, 0, 1, 1]);
  hero.fx.array.set([1, 0, 0, 1]);
  star.ink = inkAt([.5, .845, .62], HERO_W / HERO_H);
  hero.ink.array.set(star.ink);

  const WAVE = [1, 0, 2, 3, 4, 5]; // the order the drawers take their sheets: the warranty's first

  /* Where each sheet drifts during the storm. The places are chosen on screen, as the first view shows it,
     so the air over the words stays empty: a jittered grid, without the cells the text is in. */
  function scatter() {
    const tall = phone(), cols = tall ? 7 : 13, lines = tall ? 14 : 9;
    frameCamera(0, 0, 0);
    const r = random(7151), cells = [];
    for (let y = 0; y < lines; y++) for (let x = 0; x < cols; x++) {
      const sx = (x + .15 + r() * .7) / cols * W, sy = (.04 + .86 * (y + .15 + r() * .7) / lines) * H;
      if (sx < words.right + 20 && sy < words.bottom + 20) continue;
      cells.push([sx, sy, r()]);
    }
    cells.sort((a, b) => a[2] - b[2]);
    if (!cells.length) cells.push([W * .8, H * .8, 0]); // the words fill the view: keep to the far corner
    papers.forEach((p, i) => {
      const [sx, sy] = cells[i % cells.length];
      fromScreen(sx, sy, 5.0 + p.r[2] * p.r[2] * 1.9 + (i >= cells.length ? .5 : 0), p.home);
      air_.keep(p.home, .55, false);
    });
    /* the cascade leaves one colour at a time, so each drawer gets its own wave */
    const seen = [0, 0, 0, 0, 0, 0];
    papers.forEach(p => { p.rank = seen[p.drawer]++; });
    papers.forEach(p => { p.leave = .648 + WAVE[p.drawer] * .022 + .03 * p.rank / Math.max(1, seen[p.drawer] - 1); });
  }

  /* ---------- drawers ---------- */
  let rows = 1;
  const drawerAt = (d, open, out) => out.set(d.home.x, d.home.y, d.home.z + open * .64);

  /* ---------- layout ---------- */
  let W = 1, H = 1, ratio = 1, quality = 1;
  /* what must stay clear of paper, in pixels within the view */
  let words = { right: 0, bottom: 0 }, corner = null, bar = null, texts = [];
  const block = { right: 0, bottom: 0 }; // the words as the sheets see them: it eases, so none of them jumps
  const rt = new THREE.WebGLRenderTarget(4, 4, { type: THREE.HalfFloatType, samples: 4, depthTexture: new THREE.DepthTexture(4, 4) });
  const shadowDesk = new THREE.WebGLRenderTarget(512, 256, { depthBuffer: false });
  const shadowWall = new THREE.WebGLRenderTarget(384, 196, { depthBuffer: false });
  shared.uShadowDesk.value = shadowDesk.texture;
  shared.uShadowWall.value = shadowWall.texture;

  function sizeTargets() {
    ratio = Math.min(devicePixelRatio || 1, 1.5);
    renderer.setPixelRatio(ratio);
    renderer.setSize(W, H, false);
    rt.setSize(Math.round(W * ratio), Math.round(H * ratio));
    useQuality();
  }
  /* drawing fewer pixels uses a corner of the same picture, so nothing is allocated mid-film */
  function useQuality() {
    rt.viewport.set(0, 0, Math.round(rt.width * quality), Math.round(rt.height * quality));
  }
  function resize() {
    /* let the cards back into the page before anything is measured, having noted where the reader is */
    const journey = pace?.journey;
    pace?.release();
    W = view.clientWidth; H = view.clientHeight;
    const tall = phone();
    const want = tall ? 3 : 6;
    if (rows !== 6 / want || !set.drawers[0].placed) {
      rows = 6 / want;
      set.arrange(rows);
      set.drawers[0].placed = true;
    }
    set.lamp.scale.x = -1;
    set.lamp.position.x = tall ? -1.2 : 0;
    air_.rows = rows; air_.lamp = set.lamp.position.x;
    set.mug.position.set(tall ? 1.36 : 2.9, 0, tall ? .2 : .12);
    set.pencil.position.set(tall ? -1.0 : -2.3, .022, tall ? .75 : .7);
    set.pad.position.set(tall ? .85 : 2.3, .025, tall ? .85 : .7);
    shared.uLampPos.value.set(tall ? 1.15 : 2.3, 2.05, -.55);
    camera.aspect = W / H;
    /* keep the cabinet in frame whatever the shape of the window */
    const halfWidth = tall ? 1.48 : 3.05;
    camera.fov = clamp(2 * Math.atan(halfWidth / 6.5 / camera.aspect) * 180 / Math.PI, 31, 58);
    camera.updateProjectionMatrix();
    measure();
    fitCabinet();
    scatter();
    sizeTargets();
    stops?.layout(W, H);
    if (pace) { pace.layout(stops.marks); pace.restore(journey); }
    redraw = true;
  }

  /* a short window has little room between the words and the buttons: stand further back until the
     cabinet fits there at every point of the scroll */
  function fitCabinet() {
    const widest = camera.fov * 1.4;
    const fits = () => [0, .11, .22, .35, .48, .62, .76, .88, 1].every(p => {
      frameCamera(p, 0, 0);
      return set.drawers.every(d => [0, .64].every(open => [-1, 1].every(side_ => {
        tmp.set(d.home.x + side_ * d.W / 2, d.home.y - d.H / 2, d.home.z + open + d.D / 2 + .03).project(camera);
        return (1 - tmp.y) / 2 * H <= H - 74;
      })));
    });
    while (camera.fov < widest && !fits()) { camera.fov += 1; camera.updateProjectionMatrix(); }
  }

  function measure() {
    const v = view.getBoundingClientRect();
    const range = document.createRange();
    range.selectNodeContents($('.intro h1'));
    const parts = [range.getBoundingClientRect(), ...(/quiet/.test(ui.state) ? [] : ['.lede', '.actions', '.status']).map(q => $(q).getBoundingClientRect())].filter(r => r.height);
    words = { right: Math.max(...parts.map(r => r.right)) - v.left, bottom: Math.max(...parts.map(r => r.bottom)) - v.top };
    texts = [range.getBoundingClientRect(), ...['.lede', '.actions', '.status'].map(q => $(q).getBoundingClientRect())]
      .filter(r => r.height).map(r => ({ left: r.left - v.left, right: r.right - v.left, bottom: r.bottom - v.top }));
    const sound = $('#sound').getBoundingClientRect();
    view.style.setProperty('--words-bottom', `${Math.round(words.bottom)}px`);
    view.style.setProperty('--words-right', `${Math.round(words.right)}px`);
    corner = { left: sound.left - v.left, bottom: sound.bottom - v.top };
    const tools = [...document.querySelectorAll('.film-bar > *')].map(e => e.getBoundingClientRect()).filter(r => r.height);
    bar = tools.length ? { left: Math.min(...tools.map(r => r.left)) - v.left, right: Math.max(...tools.map(r => r.right)) - v.left, top: Math.min(...tools.map(r => r.top)) - v.top } : null;
  }

  /* ---------- camera ----------
     p is the scroll: 0 at the top, 1 two screens down. No stretch of it holds still. */
  const KEYS = [
    /* p, position, target */
    [0, [-.75, 2.25, 6.3], [.12, 1.22, -.4]],
    [.22, [-.15, 2.45, 5.9], [.1, 1.12, -.3]],
    [.48, [.3, 3.75, 5.35], [0, .55, -.5]],
    [.76, [-.2, 4.0, 5.2], [0, .45, -.55]],
    [1, [-.55, 2.3, 5.5], [.05, 1.0, -.6]]
  ];
  const TALL = [
    [0, [-.2, 3.0, 6.7], [0, 2.12, -.4]],
    [.22, [0, 3.2, 6.5], [0, 1.95, -.3]],
    [.48, [.2, 4.7, 5.8], [0, 1.4, -.5]],
    [.76, [-.1, 5.0, 5.7], [0, 1.25, -.5]],
    [1, [-.15, 3.1, 6.1], [0, 1.9, -.55]]
  ];
  const camPos = V(), camAt = V(), tmp = V(), tmp2 = V();
  /* how far the visitor has scrolled into the film, in pixels */
  const scrolled = () => Math.max(0, -screen.getBoundingClientRect().top);
  function frameCamera(p, t, shake) {
    camera.clearViewOffset();
    const keys = phone() ? TALL : KEYS;
    let i = 0;
    while (i < keys.length - 2 && p > keys[i + 1][0]) i++;
    const a = keys[i], b = keys[i + 1];
    /* mostly even, eased a little, so every turn of the wheel moves the view */
    const x = ramp(a[0], b[0], p), k = lerp(x, x * x * (3 - 2 * x), .5);
    camPos.fromArray(a[1]).lerp(tmp.fromArray(b[1]), k);
    camAt.fromArray(a[2]).lerp(tmp.fromArray(b[2]), k);
    /* a hand-held breath, and a lean toward the pointer */
    camPos.x += Math.sin(t * .23) * .025 + look.x * .1;
    camPos.y += Math.sin(t * .31) * .015 - look.y * .05 + shake;
    camAt.y += shake * .6;
    camera.position.copy(camPos);
    camera.lookAt(camAt);
    camera.updateMatrixWorld();
    underWords();
  }

  /* if a drawer would sit under the words, tip the camera up until it is below them */
  function underWords() {
    const focal = H / (2 * Math.tan(camera.fov * Math.PI / 360));
    for (let pass = 0; pass < 2; pass++) {
      let need = 0;
      for (const d of set.drawers) {
        let left = Infinity, right_ = -Infinity, top = Infinity;
        for (const side_ of [-1, 1]) {
          tmp.set(d.home.x + side_ * (d.W / 2 + .02), d.home.y + d.H / 2, d.home.z + d.D / 2 + .03).project(camera);
          const x = (tmp.x + 1) / 2 * W;
          left = Math.min(left, x); right_ = Math.max(right_, x); top = Math.min(top, (1 - tmp.y) / 2 * H);
        }
        for (const r of texts) {
          const across = Math.min(right_, r.right + 16) - Math.max(left, r.left - 16);
          need = Math.max(need, (r.bottom + 18 - top) * clamp((across + 60) / 60, 0, 1));
        }
      }
      if (need <= .5) return;
      camera.rotateX(Math.atan(need / focal));
      camera.updateMatrixWorld();
    }
  }

  /* a point on screen (pixels) at a given distance from the camera */
  function fromScreen(x, y, dist, out) {
    const h = Math.tan(camera.fov * Math.PI / 360) * dist;
    return out.set((x / W * 2 - 1) * h * camera.aspect, (1 - y / H * 2) * h, -dist).applyMatrix4(camera.matrixWorld);
  }

  /* ---------- poses ---------- */
  const qa = Q(), qb = Q(), qFlat = Q(), pa = V(), pb = V(), pc = V(), pd = V();

  function storm(p, i, t, out, q) {
    const r = p.r, w1 = .13 + r[3] * .2, w2 = .17 + r[4] * .22;
    out.copy(p.home);
    out.x += Math.sin(t * w1 + r[5] * 6.3) * .42 + Math.sin(t * w2 * 2.3 + r[6] * 6.3) * .09;
    out.y += Math.sin(t * w2 + r[6] * 6.3) * .26 + Math.cos(t * w1 * 3.1 + r[7] * 6.3) * .06;
    out.z += Math.cos(t * w1 * 1.3 + r[7] * 6.3) * .3;
    quat(q,
      Math.sin(t * (.4 + r[8] * .5) + r[3] * 6.3) * (.65 + r[4] * .5),
      Math.sin(t * (.3 + r[9] * .6) + r[5] * 6.3) * .9,
      (r[9] - .5) * 2.1 + Math.sin(t * .27 + r[8] * 6.3) * .5);
  }

  /* one sweeping spiral: a whirl of paper seen at a slant, wide at the rim and tight at the heart.
     Returns how large the sheet is drawn: the ones near the middle are smaller. */
  const mid = V(), ahead = V();
  function along(p, u, turn, tall, out) {
    const rad = .2 + Math.pow(u, .82) * (tall ? 1.25 : 1.75) + (p.r[0] - .5) * .12;
    return out.set(
      Math.cos(turn) * rad * (tall ? .92 : 1.12),
      Math.sin(turn) * rad * (tall ? 1.05 : .66) + (p.r[1] - .5) * .1,
      -Math.sin(turn) * rad * .5 + (p.r[2] - .5) * .2);
  }
  function spiral(p, i, t, prog, out, q) {
    const tall = phone(), u = (i + .5) / N;
    const turn = u * Math.PI * 6.2 - t * .42 - prog * 8;
    mid.set(tall ? 0 : 1.05, tall ? 1.44 : 1.45, .15);
    along(p, u, turn, tall, out);
    along(p, u, turn + .06, tall, ahead);
    const heading = Math.atan2(ahead.y - out.y, ahead.x - out.x);
    out.add(mid);
    /* long side along the stream, turned a little toward the eye */
    quat(q, -.25 + (p.r[3] - .5) * .9, (p.r[4] - .5) * 1.1, heading + (p.h > p.w ? Math.PI / 2 : 0) + (p.r[5] - .5) * .5);
    return .44 + u * .5;
  }

  /* how far a sheet reaches from its middle, curl and flutter included */
  const reachOf = (p, scale) => .5 * Math.hypot(p.w, p.h) * scale + .06 * scale;
  const reachNow = p => reachOf(p, p.size);

  /* Into a drawer: round the room to the air above it, then straight down through the open top, flat.
     Returns how large the sheet is drawn by now. */
  const TOP = .7; // the share of the flight spent getting above the drawer
  const gate = V(), over = V(), safe = V();
  function intoDrawer(p, k, open, slot, fromQ, out, q, scale, prompt_) {
    const d = set.drawers[p.drawer];
    drawerAt(d, Math.max(open, stops?.open[p.drawer] || 0), pd);
    const lower = rows > 1 && p.drawer >= 3; // the drawer above overhangs a lower one a little
    const wide = d.W - .16, deep = d.D - (lower ? .3 : .22);
    const fit = Math.min(1, wide / Math.min(p.w, p.h), deep / Math.max(p.w, p.h));
    const fitAcross = Math.min(1, wide / Math.max(p.w, p.h), deep / Math.min(p.w, p.h));
    const across = fitAcross > fit; // long side side-to-side, if it sits better that way
    const size = lerp(scale, Math.max(fit, fitAcross), smooth(.12, .52, k));
    const z = pd.z + (lower ? .07 : .02);
    pc.set(pd.x + (p.r[7] - .5) * .03, pd.y + .035 + slot * .008, z + (p.r[8] - .5) * .02);
    gate.set(pd.x, pd.y + d.H / 2 + .14, z);
    /* from the stamp a sheet gets going at once; otherwise it gathers itself first */
    const e = prompt_ ? (1 - (1 - k) ** 2.2) * smooth(-.1, .14, k) : inOut(k);
    if (e < TOP) {
      const s = e / TOP, u = 1 - s;
      pa.copy(out);
      over.set(gate.x, gate.y + .28, gate.z + .1);
      pb.copy(pa).lerp(over, .35); pb.y += .08; pb.z += .3;
      out.set(0, 0, 0).addScaledVector(pa, u * u * u).addScaledVector(pb, 3 * u * u * s).addScaledVector(over, 3 * u * s * s).addScaledVector(gate, s * s * s);
      const loose = 1 - smooth(.72, .98, s);
      if (loose > 0) {
        keepClear(out, reachOf(p, size), 1 - smooth(.85, 1, s)); // letters stay clean on the way too
        safe.copy(out);
        air_.keep(safe, reachOf(p, size));
        out.lerp(safe, loose);
      }
      /* over the lip: never lower than the open drawer's front as it comes in */
      const lip = gate.y - .04 + reachOf(p, size) * .3;
      if (s > .3) out.y = lerp(out.y, Math.max(out.y, lip), smooth(.3, .7, s) * (1 - smooth(.9, 1, s)));
    } else {
      const s = (e - TOP) / (1 - TOP);
      out.copy(gate).lerp(pc, 1 - (1 - s) * (1 - s));
    }
    quat(qFlat, -Math.PI / 2, 0, ((p.h >= p.w) === across ? Math.PI / 2 : 0) + (p.r[6] - .5) * .12);
    q.copy(fromQ).slerp(qFlat, smooth(.04, .5, k));
    return size;
  }

  /* ---------- state ----------
     One truth. Every sheet is in exactly one of these, and clicks and scrolling both move it along:
       air    drifting; it can be picked
       hold   held up to be stamped
       go     on its way to its drawer (it may still be waiting its turn to leave)
       filed  in its drawer
       out    on its way out again
     Nothing goes back from a later state except by "Take them out again". */
  let time = 0, P = 0, target = 0, manual = false, playing = false, visible = true;
  let impactAt = -10, airTime = 0, stir = 0, hush = 0, calm = 0;
  const look = new THREE.Vector2(), pointer = { x: -1e4, y: -1e4, vx: 0, vy: 0, at: -10 };
  const audio = sounds($('#sound'));
  addEventListener('ligpit:thump', () => audio.thump());

  const sheets = [...papers, star];
  sheets.forEach(s => Object.assign(s, {
    state: 'air', t0: 0, at: 0, leave: 0, back: 0, quick: false, spot: null, slot: 0,
    from: { pos: V(), q: Q(), scale: 1 }, seat: [0, 0, 0, 0], press: 0, near: 0, light: 0, still: 0, lit: 0, started: false, scale: 1, inked: false
  }));

  /* the opening takes the stretch during which its words hold still; the stops take over from there */
  const openRange = () => Math.max(1, screen.offsetHeight - view.offsetHeight);
  const scrollTarget = () => clamp(scrolled() / openRange(), 0, 1);
  let stops = null, pace = null, eased_y = 0, redraw = true;
  const count = state => sheets.reduce((n, s) => n + (s.state === state ? 1 : 0), 0);

  const FLIGHT = 1.15, APPROACH = .28, BETWEEN = .25, HELD_AT_ONCE = 2, AWAY = .2, READ = .5; // after the blow: how soon a sheet leaves with another waiting, and alone
  const strikes = []; // the stamp's blows by hand, in order: { at, spot, h }

  /* how far from the eye a sheet is held, and how large it is drawn there */
  const perPixel = dist => H / (2 * Math.tan(camera.fov * Math.PI / 360) * dist);
  const reading = () => (phone() ? 4.3 : 3.7);
  function holdSize(s, dist, tallAs) {
    const k = perPixel(dist);
    return clamp(Math.min(tallAs * H / (s.h * k), (phone() ? .42 : .17) * W / (s.w * k)), .4, 2.4);
  }
  /* where a sheet is held up: as near to where it was as the words and buttons allow, and clear of the others */
  function spotFor(s, x, y, small) {
    const tall = phone(), dist = reading(), size = holdSize(s, dist, tall ? .19 : .28) * (small ? .66 : 1);
    const half = s.w * size * perPixel(dist) / 2, up = s.h * size * perPixel(dist) / 2;
    const left = tall ? half + 12 : Math.max(words.right + half + 28, W * .4);
    const right = Math.max(left, W - half - (tall ? 12 : W * .1));
    const top = tall ? Math.min(words.bottom + up + 16, H * .68) : up + 80;
    const bottom = Math.max(top, (bar ? bar.top : H - 80) - up - 20);
    const cx = clamp(x, left, right), cy = clamp(y, top, bottom);
    /* side by side, then a row higher or lower: the first place no other held sheet covers */
    const others = sheets.filter(o => o !== s && (o.state === 'hold' || o.state === 'go' && o.t0 > 0 && time - o.leave < .35)).map(o => o.seat);
    const room_ = o => Math.min(9, ...others.map(([ox, oy, ow, oh]) => Math.max(Math.abs(o[0] - ox) / (half + ow), Math.abs(o[1] - oy) / (up + oh))));
    let best = [cx, cy], most = room_([cx, cy]);
    for (const [i, j] of [[1, 0], [-1, 0], [0, -1], [0, 1], [2, 0], [-2, 0], [1, -1], [-1, -1], [1, 1], [-1, 1], [3, 0], [-3, 0], [0, -2], [0, 2], [2, -1], [-2, -1], [2, 1], [-2, 1], [4, 0], [-4, 0]]) {
      if (most >= .95) break;
      const at = [clamp(cx + i * half * 2.06, left, right), clamp(cy + j * up * 2.04, top, bottom)], m = room_(at);
      if (m > most) { best = at; most = m; }
    }
    s.seat = [...best, half, up];
    return { fx: best[0] / W, fy: best[1] / H, dist, size };
  }
  function spotPose(spot, out, q) {
    fromScreen(spot.fx * W, spot.fy * H, spot.dist, out);
    q.copy(camera.quaternion).multiply(quat(qb, -.12, -.08, .035));
  }

  /* take a sheet out of the air and hold it up for the stamp */
  function hold(s, spot, wait, linger) {
    s.from.pos.copy(s.pos); s.from.q.copy(s.q); s.from.scale = s.scale;
    s.state = 'hold'; s.t0 = time; s.spot = spot;
    const waiting = strikes.filter(k => k.at > time).length;
    s.quick = waiting >= HELD_AT_ONCE;
    if (s.quick) { // the stamp is busy: this one takes its mark off to the side, and goes
      s.at = time + .08; s.leave = time + .42;
      return;
    }
    const last = strikes.length ? strikes[strikes.length - 1].at : -10;
    s.at = Math.max(time + wait, last + BETWEEN);
    s.leave = s.at + (waiting ? AWAY : linger);
    /* one already stamped, or about to be, stops lingering as soon as there is a next */
    for (const o of sheets) if (o !== s && o.state === 'hold' && !o.quick) o.leave = Math.min(o.leave, Math.max(time, o.at + AWAY));
    strikes.push({ at: s.at, spot, x: (s.ink[0] - .5) * s.w, y: (s.ink[1] - .5) * s.h, width: s.ink[2] * s.w });
  }
  /* send a sheet to its drawer without a stamp; it may wait its turn first */
  function send(s, leave) {
    s.state = 'go'; s.leave = leave; s.started = false;
  }

  /* which sheet is under a point: the nearest to the eye of those the point is on */
  const quadOf = s => [[-.5, -.5], [.5, -.5], [.5, .5], [-.5, .5]].map(([a, b]) => {
    tmp2.set(a * s.w * s.scale, b * s.h * s.scale, 0).applyQuaternion(s.q).add(s.pos).project(camera);
    return [(tmp2.x + 1) / 2 * W, (1 - tmp2.y) / 2 * H];
  });
  function distanceTo(quad, x, y) {
    let inside = false, near = Infinity;
    for (let i = 0, j = 3; i < 4; j = i++) {
      const [ax, ay] = quad[i], [bx, by] = quad[j];
      if ((ay > y) !== (by > y) && x < (bx - ax) * (y - ay) / (by - ay) + ax) inside = !inside;
      const dx = bx - ax, dy = by - ay, t = clamp(((x - ax) * dx + (y - ay) * dy) / (dx * dx + dy * dy || 1), 0, 1);
      near = Math.min(near, Math.hypot(x - ax - dx * t, y - ay - dy * t));
    }
    return inside ? 0 : near;
  }
  function pick(x, y, reach) {
    let best = null, score = Infinity;
    for (const s of sheets) {
      if (s.state !== 'air') continue;
      const d = distanceTo(quadOf(s), x, y);
      if (d > reach) continue;
      const value = d === 0 ? camera.position.distanceTo(s.pos) - 1000 : d;
      if (value < score) { score = value; best = s; }
    }
    return best;
  }
  /* for the button and the keyboard: the sheet that is easiest to see */
  function foremost() {
    let best = null, score = -Infinity;
    for (const s of sheets) {
      if (s.state !== 'air') continue;
      tmp.copy(s.pos).project(camera);
      const off = Math.hypot(tmp.x - (phone() ? 0 : .3), tmp.y + .05);
      const value = Math.max(s.w, s.h) * s.scale / camera.position.distanceTo(s.pos) - off * .09;
      if (value > score) { score = value; best = s; }
    }
    return best;
  }

  /* one sheet, by hand: a click or tap on it, the button, or Enter */
  function file(x, y, reach = 28) {
    const s = x === undefined ? foremost() : pick(x, y, reach);
    if (!s) return false;
    if (x === undefined) {
      tmp.copy(s.pos).project(camera);
      x = (tmp.x + 1) / 2 * W; y = (1 - tmp.y) / 2 * H;
    }
    hold(s, spotFor(s, x, y, strikes.filter(k => k.at > time).length >= HELD_AT_ONCE), APPROACH, READ);
    audio.rustle(.8);
    interface_();
    return true;
  }
  /* everything still in the air, one colour after another */
  function fileRest() {
    const seen = [0, 0, 0, 0, 0, 0];
    sheets.filter(s => s.state === 'air').forEach(s => send(s, time + .05 + WAVE[s.drawer] * .2 + seen[s.drawer]++ * .04));
    audio.rustle(1.4);
    interface_();
  }
  /* out again, a drawer at a time */
  function flyAgain() {
    if (count('filed') !== sheets.length) return;
    const seen = [0, 0, 0, 0, 0, 0];
    sheets.forEach(s => { s.state = 'out'; s.back = time + .45 + s.drawer * .22 + seen[s.drawer]++ * .055; });
    strikes.length = 0;
    fullTrack();
    scrollTo({ top: 0, behavior: 'instant' });
    remember();
    audio.rustle(1.4);
    interface_();
  }

  /* what scrolling asks for: the warranty stamped up close, then the drawers filled, drawer by drawer */
  let owed = 0;
  function byScroll(dt) {
    if (target > .14 && star.state === 'air') {
      const tall = phone(), dist = 2.5;
      const size = holdSize(star, dist, tall ? .34 : .52);
      const spot = { fx: tall ? .5 : clamp(words.right / W + .24, .62, .74), fy: tall ? clamp(words.bottom / H + .27, .55, .66) : .47, dist, size };
      hold(star, spot, .75, .55);
      audio.rustle(1);
    }
    const want = Math.round(ramp(.2, .66, target) * N);
    let gone = 0;
    for (const s of papers) if (s.state !== 'air') gone++;
    if (gone >= want) { owed = 0; return; }
    owed = Math.min(owed + dt * 34, 3);
    while (owed >= 1 && gone < want) {
      let next = null;
      for (const s of papers) if (s.state === 'air' && (!next || s.order < next.order)) next = s;
      if (!next) break;
      send(next, time);
      owed--; gone++;
    }
  }

  /* ---------- the track ----------
     The finished room never holds the page. While it is in view the track is first cut below it, which
     moves nothing; once scrolling stops the rest goes too, and the scroll position moves by the same
     amount, so what is on screen stays put. The camera no longer follows the scroll. */
  let restP = null; // where the camera stays once everything is filed
  let lastScroll = -1e4, touching = false, barHeld = false, settling = 0;
  function cutBelow() {
    const end = Math.ceil(scrolled() + view.offsetHeight * 2);
    if (end < screen.offsetHeight) screen.style.height = `${end}px`;
  }
  function fullTrack() {
    restP = null;
    root.classList.remove('film-over');
    screen.style.height = '';
  }
  function settle() {
    if (!root.classList.contains('film')) return;
    if (restP === null) { remember(); return; }
    if (performance.now() - lastScroll < 200 || touching || barHeld) { settleSoon(); return; }
    if (restP !== null && (!root.classList.contains('film-over') || screen.style.height)) {
      const y = scrollY, before = screen.offsetHeight;
      root.classList.add('film-over');
      screen.style.height = '';
      const by = Math.min(y, before - screen.offsetHeight);
      if (by > 0) {
        scrollTo({ top: y - by, behavior: 'instant' });
        /* the header comes back into view with the top of the page: let it arrive gently */
        if (y - by < 40 && visible) $('.bar').animate([{ opacity: 0 }, { opacity: 1 }], 400);
      }
      seen();
    }
    remember();
  }
  function settleSoon() { clearTimeout(settling); settling = setTimeout(settle, 220); }
  /* kept with this entry in the history, so a reload comes back to the same place in the same state */
  function remember() {
    history.replaceState({ ...history.state, ligpit: { y: scrollY, done: restP !== null } }, '');
  }
  /* for someone already past the opening: everything is filed, without a show */
  function finishAll() {
    putAway();
    P = 1;
    frame(0, 1);
    settleSoon();
  }
  /* every paper in its drawer at once, without drawing */
  function putAway() {
    for (const s of sheets) {
      if (s.state === 'filed') continue;
      if (!(s.state === 'go' && s.started || s.state === 'out')) s.slot = slots[s.drawer]++;
      s.state = 'filed'; s.inked = true; s.t0 = 0; s.near = s.press = s.light = s.still = 0;
    }
    strikes.length = 0;
    lid.fill(0); opens.fill(0); wanted.fill(false);
  }

  /* ---------- pointer ---------- */
  function moveTo(x, y) {
    const r = view.getBoundingClientRect();
    const nx = x - r.left, ny = y - r.top;
    const dt = Math.max(time - pointer.at, 1 / 120);
    if (pointer.at > time - .2) {
      pointer.vx = clamp((nx - pointer.x) / dt, -2200, 2200);
      pointer.vy = clamp((ny - pointer.y) / dt, -2200, 2200);
    }
    pointer.x = nx; pointer.y = ny; pointer.at = time;
  }
  view.addEventListener('pointermove', e => { if (e.pointerType !== 'touch') moveTo(e.clientX, e.clientY); });
  view.addEventListener('touchstart', e => { pointer.at = -10; moveTo(e.touches[0].clientX, e.touches[0].clientY); }, { passive: true });
  view.addEventListener('touchmove', e => moveTo(e.touches[0].clientX, e.touches[0].clientY), { passive: true });
  view.addEventListener('pointerleave', () => { pointer.x = pointer.y = -1e4; });

  const right = V(), up = V(), fwd = V();
  function air(dt) {
    const moving = Math.max(0, 1 - (time - pointer.at) / .5);
    const speed = Math.hypot(pointer.vx, pointer.vy) * moving;
    right.setFromMatrixColumn(camera.matrixWorld, 0);
    up.setFromMatrixColumn(camera.matrixWorld, 1);
    camera.getWorldDirection(fwd);
    const reach = Math.min(W, H) * .26;
    let stirred = 0;
    const push = p => {
      if (speed > 30) {
        tmp.copy(p.pos).project(camera);
        const dx = (tmp.x + 1) / 2 * W - pointer.x, dy = (1 - tmp.y) / 2 * H - pointer.y;
        const d = Math.hypot(dx, dy);
        if (d < reach && d > 1) {
          const f = (1 - d / reach) ** 2 * Math.min(speed, 1600) * .0085;
          /* away from the pointer, and round it */
          const ox = dx / d + (-dy / d) * .8 + pointer.vx / 2000, oy = dy / d + (dx / d) * .8 + pointer.vy / 2000;
          p.vel.addScaledVector(right, ox * f * dt * 6).addScaledVector(up, -oy * f * dt * 6).addScaledVector(fwd, f * dt * (p.r[2] - .5) * 3);
          p.spinV += (p.r[7] - .5) * f * dt * 40;
          stirred = Math.max(stirred, f);
        }
      }
      /* paper has weight and the air is thick: a slow return, barely any overshoot */
      p.vel.addScaledVector(p.off, -3.2 * dt).multiplyScalar(Math.exp(-2.2 * dt));
      p.off.addScaledVector(p.vel, dt);
      p.spinV += -p.spin * 4 * dt;
      p.spinV *= Math.exp(-2.4 * dt);
      p.spin += p.spinV * dt;
    };
    papers.forEach(push);
    if (stirred > 1.2) audio.rustle(Math.min(1.6, stirred / 4));
  }

  /* ---------- write one sheet into its mesh ---------- */
  const M = new THREE.Matrix4(), S = V();
  function put(mesh, k, p, scale) {
    M.compose(p.pos, p.q, S.set(p.w * scale, p.h * scale, 1));
    mesh.mesh.setMatrixAt(k, M);
  }

  /* ---------- drawers ----------
     A drawer is open only for a sheet: one on its way in or out. It stays while more are due, and shuts
     after the last has landed. */
  const lid = [0, 0, 0, 0, 0, 0]; // 0 shut to 1 open, moving at a steady rate
  const opens = [0, 0, 0, 0, 0, 0], wanted = [false, false, false, false, false, false];
  const lastUse = [-10, -10, -10, -10, -10, -10];
  function drawerWork(dt) {
    for (let d = 0; d < 6; d++) {
      let now = false, soon = false;
      for (const s of sheets) {
        if (s.drawer !== d) continue;
        if (s.state === 'go') { if (time >= s.leave - .05) now = true; else if (time >= s.leave - .7) soon = true; }
        else if (s.state === 'hold') { if (time >= s.at) soon = true; }
        else if (s.state === 'out') {
          if (time >= s.back - .4 && time < s.back + FLIGHT * .6) now = true;
          else if (time < s.back && s.back - time < .9) soon = true;
        }
      }
      if (now) lastUse[d] = time;
      const want = now || (lid[d] > 0 && (soon || time - lastUse[d] < .12));
      if (want !== wanted[d]) { wanted[d] = want; if (visible) audio.drawer(); }
      lid[d] = clamp(lid[d] + (want ? dt / .3 : -dt / .34), 0, 1);
      opens[d] = lid[d] * lid[d] * (3 - 2 * lid[d]);
    }
  }

  const slots = [0, 0, 0, 0, 0, 0], flatQ = Q();
  const openOf = i => Math.max(opens[i], stops?.open[i] || 0);

  /* keep a point on screen out from under the words and the controls; returns the move in pixels */
  const moved = [0, 0];
  function clearOf(x, y, r) {
    let nx = x, ny = y;
    /* the text block is the top left corner of the view: push away from that corner, smoothly */
    const u = x / (block.right + r * 1.22 + 18), v = y / (block.bottom + r * 1.22 + 18);
    const f = Math.pow(Math.pow(Math.max(u, 0), 8) + Math.pow(Math.max(v, 0), 8), 1 / 8);
    if (f < 1.14) {
      const to = 1.02 + .12 * (f / 1.14) ** 2;
      const k = Math.max(to, f) / Math.max(f, .05);
      nx = x * k; ny = y * k;
    }
    /* the sound button, top right */
    const wide = r * 1.3 + 10; // the near edge of a tilted sheet reaches further than its middle says
    const near = smooth(corner.left - wide - 90, corner.left - wide, nx);
    ny += near * Math.max(0, corner.bottom + wide - ny);
    /* the buttons along the bottom */
    if (bar) {
      const along = smooth(bar.left - r - 90, bar.left - r, nx) * (1 - smooth(bar.right + r, bar.right + r + 90, nx));
      ny -= along * Math.max(0, ny - (bar.top - wide));
    }
    moved[0] = nx - x; moved[1] = ny - y;
    return moved;
  }
  function keepClear(pos, radius, weight) {
    if (weight <= 0) return;
    tmp.copy(pos).applyMatrix4(camera.matrixWorldInverse);
    const depth = -tmp.z;
    if (depth < .5) return;
    const perUnit = H / (2 * Math.tan(camera.fov * Math.PI / 360)) / depth;
    tmp.copy(pos).project(camera);
    const [dx, dy] = clearOf((tmp.x + 1) / 2 * W, (1 - tmp.y) / 2 * H, radius * perUnit);
    if (!dx && !dy) return;
    right.setFromMatrixColumn(camera.matrixWorld, 0);
    up.setFromMatrixColumn(camera.matrixWorld, 1);
    pos.addScaledVector(right, dx * weight / perUnit).addScaledVector(up, -dy * weight / perUnit);
  }

  /* sheets give each other room, so fewer of them pass through one another */
  function spread() {
    for (let pass = 0; pass < 2; pass++) for (let i = 0; i < N; i++) {
      const a = papers[i];
      if (!a.free) continue;
      for (let j = i + 1; j < N; j++) {
        const b = papers[j];
        if (!b.free) continue;
        const min = (Math.max(a.w, a.h) * a.size + Math.max(b.w, b.h) * b.size) * .46;
        const dx = b.pos.x - a.pos.x, dy = b.pos.y - a.pos.y, dz = b.pos.z - a.pos.z;
        const d2 = dx * dx + dy * dy + dz * dz;
        if (d2 >= min * min || d2 < 1e-6) continue;
        const d = Math.sqrt(d2), k = (min - d) / d * .3 * a.free * b.free;
        a.pos.x -= dx * k; a.pos.y -= dy * k; a.pos.z -= dz * k;
        b.pos.x += dx * k; b.pos.y += dy * k; b.pos.z += dz * k;
      }
    }
  }

  const spotAt = V(), spotQ = Q(), starHome = V(), easeOut = t => 1 - (1 - t) ** 3;

  /* where a sheet would be if it were still drifting */
  function drift(s, i, t) {
    if (s === star) {
      const tall = phone();
      starHome.set(tall ? .55 : 1.5, tall ? 1.9 : 1.75, .5);
      s.pos.copy(starHome).add(tmp.set(Math.sin(t * .29) * .25, Math.sin(t * .41) * .16, Math.cos(t * .23) * .2));
      quat(s.q, Math.sin(t * .5) * .35 - .1, Math.sin(t * .37) * .55, Math.sin(t * .31) * .25 + .12);
      s.size = 1; s.g = 0;
    } else {
      storm(s, i, t, s.pos, s.q);
      const g = inOut(clamp(ramp(.03, .3, P) * 1.35 - s.r[10] * .35, 0, 1));
      s.size = 1;
      if (g > 0) {
        s.size = lerp(1, spiral(s, i, t, ramp(.1, .9, P), pa, qFlat), g);
        s.pos.lerp(pa, g);
        s.q.slerp(qFlat, g);
      }
      s.g = g;
      s.pos.add(s.off);
      quat(qb, s.spin * .7, s.spin, s.spin * .4);
      s.q.multiply(qb);
    }
  }

  function pose(t) {
    poseStamp(); // first, so the sheets give way to where it is now

    for (let i = 0; i < 6; i++) drawerAt(set.drawers[i], openOf(i), set.drawers[i].group.position);

    for (let i = 0; i < sheets.length; i++) {
      const s = sheets[i];
      drift(s, i, t);
      s.free = s.state === 'air' || s.state === 'go' && time < s.leave ? 1 : 0;
      if (s === star) s.free = 0;
    }
    spread();

    for (let i = 0; i < sheets.length; i++) {
      const s = sheets[i];
      let scale = s.size, k = 0, held = 0;
      const drifting = s.state === 'air' || s.state === 'out' || s.state === 'go' && time < s.leave;
      if (drifting) {
        const reach = Math.max(s.w, s.h) * s.size * .52, r = reachNow(s);
        air_.keep(s.pos, r);
        keepClear(s.pos, reach, 1);
        air_.keep(s.pos, r); // making room for the words must not put it through the wood
      }
      if ((s.state === 'hold' || s.state === 'go') && !s.inked && s.at > 0 && time >= s.at && s.t0 > 0) {
        s.inked = true; impactAt = time; audio.thump();
      }
      if (s.state === 'hold') {
        /* off at once, but not in one leap; the light comes up with it, a little at a time */
        const h = smooth(s.t0 - .012, s.t0 + .34, time);
        held = h;
        s.still = smooth(s.t0, s.t0 + .28, time);
        s.light = s.lit = lerp(ramp(s.t0, s.t0 + .48, time), smooth(s.t0, s.t0 + .48, time), .2); // full before the soonest it can leave
        spotPose(s.spot, spotAt, spotQ);
        s.pos.copy(s.from.pos).lerp(spotAt, h);
        s.q.copy(s.from.q).slerp(spotQ, h);
        scale = lerp(s.from.scale, s.spot.size, h) * (1 + .05 * Math.sin(Math.PI * ramp(s.t0, s.t0 + .28, time)));
        /* the stamp's shadow closes in as it falls; the blow gives the page a few millimetres */
        const hit = time - s.at;
        if (!s.quick) {
          s.near = hit < 0 ? ramp(-.17, 0, hit) ** 2 : 1 - ramp(.02, .15, hit);
          s.press = hit < 0 ? 0 : hit < .045 ? hit / .045 : Math.exp(-(hit - .045) * 16);
          camera.getWorldDirection(fwd);
          s.pos.addScaledVector(fwd, s.press * .012);
        }
        if (time >= s.leave) { // away from exactly where it was held
          s.from.pos.copy(s.pos); s.from.q.copy(s.q); s.from.scale = scale;
          s.state = 'go'; s.leave = time; s.started = true;
          s.slot = slots[s.drawer]++;
        }
      }
      if (s.state === 'go' && time >= s.leave) {
        if (!s.started) {
          s.started = true; s.slot = slots[s.drawer]++;
          s.from.pos.copy(s.pos); s.from.q.copy(s.q); s.from.scale = scale;
          s.inked = true;
        }
        k = Math.max(ramp(s.leave, s.leave + FLIGHT, time), .0001);
        s.pos.copy(s.from.pos);
        held = s.t0 > 0 ? 1 - ramp(0, .3, k) : 0;
        s.near = s.press = 0;
        s.light = s.t0 > 0 ? s.lit * (1 - smooth(0, .5, k)) : 0; // out from wherever it had got to
        s.still = s.light;
        scale = intoDrawer(s, k, opens[s.drawer], s.slot, s.from.q, s.pos, s.q, s.from.scale, s.t0 > 0);
        if (k >= 1) s.state = 'filed';
      } else if (s.state === 'filed') {
        k = 1; s.near = s.press = s.light = s.still = 0;
        scale = intoDrawer(s, 1, opens[s.drawer], s.slot, s.q, s.pos, s.q, 1);
      } else if (s.state === 'out') {
        k = 1 - ramp(s.back, s.back + FLIGHT, time);
        if (k <= 0) { s.state = 'air'; s.t0 = 0; s.at = 0; slots[s.drawer] = 0; }
        else {
          if (time >= s.back - .1) s.inked = false;
          scale = intoDrawer(s, k, opens[s.drawer], s.slot, flatQ.copy(s.q), s.pos, s.q, scale);
        }
      }
      s.k = k; s.held = held; s.scale = scale;

      const hero_ = s === star, mesh = hero_ ? hero : flock, at = hero_ ? 0 : i, a = at * 4;
      put(mesh, at, s, scale);
      const settle = (1 - smooth(.25, .55, k)) * (1 - .93 * held);
      const speed = s.vel.length();
      mesh.bend.array[a] = (s.curlX + clamp(speed * .25, 0, .5) * (s.r[3] - .5) * 2 + Math.sin(k * Math.PI) * .45) * settle;
      mesh.bend.array[a + 1] = (s.curlY + Math.sin(k * Math.PI) * -.3) * settle;
      mesh.bend.array[a + 2] = (.4 + s.r[8] * .4 + clamp(speed * .5, 0, .9) + (s.g || 0) * .25 + stir * .2) * settle;
      mesh.fx.array[a] = s.drawer;
      mesh.hit.array[a] = s.press; mesh.hit.array[a + 1] = s.near; mesh.hit.array[a + 2] = s.light;
      mesh.hit.array[a + 3] = s.still;
      mesh.fx.array[a + 2] = s.inked ? 1 : 0;
    }

    for (const m of [flock, hero]) {
      m.mesh.instanceMatrix.needsUpdate = m.bend.needsUpdate = m.fx.needsUpdate = m.hit.needsUpdate = true;
    }
    calm = Math.max(smooth(.72, .96, P), .8 * count('filed') / sheets.length);
  }

  /* ---------- the stamp ----------
     It leaves its pad for a sheet held up, strikes, and goes home; if the next sheet is already waiting
     it goes straight on. Its size suits the page it marks. */
  const rest = V(), lifted = V(), restQ = Q();
  const handPos = V(), handQ = Q(), aPos = V(), aQ = Q(), nPos = V(), nQ = Q(), upQ = Q(), side = V();
  const sizeOf = strike => clamp(strike.width * strike.spot.size / .52, .2, .8); // the rubber is as wide as its mark
  function target_(strike, pos, q) {
    spotPose(strike.spot, pos, q);
    pos.add(tmp.set(strike.x, strike.y, .02 / strike.spot.size).multiplyScalar(strike.spot.size).applyQuaternion(q));
    q.multiply(quat(upQ, Math.PI / 2, 0, 0)).multiply(quat(upQ, 0, .12, 0));
  }
  /* the way up from a page: right and toward the eye, so the ink is uncovered */
  const away = (strike, out) => out.set(.42, .12, .08).multiplyScalar(.5 + strike.spot.size * .5).applyQuaternion(camera.quaternion);
  const tipped = (q, by) => q.premultiply(upQ.setFromAxisAngle(tmp.set(1, 0, -.3).applyQuaternion(camera.quaternion).normalize(), -.6 * by));
  /* x seconds after striking */
  function after(strike, x, pos, q) {
    target_(strike, pos, q);
    const lift = smooth(.05, .19, x), home = inOut(ramp(.22, .66, x));
    pos.addScaledVector(away(strike, side), lift);
    tipped(q, lift);
    pos.lerp(rest, home);
    pos.y += Math.sin(home * Math.PI) * .2;
    q.slerp(restQ, home);
    return 1 - home;
  }
  let stampScale = .82;
  function poseStamp() {
    rest.copy(set.pad.position); rest.y = .055;
    quat(restQ, 0, -.3, 0);
    handPos.copy(rest); handQ.copy(restQ);
    let prev = null, next = null;
    for (const s of strikes) { if (s.at <= time) prev = s; else { next = s; break; } }
    while (strikes.length > 1 && time - strikes[0].at > 1) strikes.shift();
    let out = 0, size = .82;
    if (next && next.at - time < APPROACH) {
      const from = next.at - APPROACH;
      let was = 0;
      if (prev && from - prev.at < .66) was = after(prev, Math.max(0, from - prev.at), aPos, aQ);
      else { aPos.copy(rest); aQ.copy(restQ); }
      const u = 1 - (next.at - time) / APPROACH;
      target_(next, nPos, nQ);
      lifted.copy(nPos).add(away(next, side));
      const come = inOut(ramp(0, .7, u)), fall = ramp(.66, 1, u) ** 2.2;
      handPos.copy(aPos).lerp(lifted, come).lerp(nPos, fall);
      handQ.copy(aQ).slerp(tipped(qa.copy(nQ), 1 - fall), come);
      out = lerp(was, 1, come);
      size = lerp(prev && was > 0 ? sizeOf(prev) : .82, sizeOf(next), come);
    } else if (prev && time - prev.at < .66) {
      out = after(prev, time - prev.at, handPos, handQ);
      size = lerp(.82, sizeOf(prev), out);
    }
    stamp.position.copy(handPos);
    stamp.quaternion.copy(handQ);
    stampScale = size;
    stamp.scale.setScalar(size);
  }

  /* ---------- contact shade ---------- */
  /* soft dark where things meet the desk */
  const contactTex = (() => {
    const [c, g] = canvas(64, 64);
    const grad = g.createRadialGradient(32, 32, 4, 32, 32, 31);
    grad.addColorStop(0, 'rgba(0,0,0,.62)');
    grad.addColorStop(.55, 'rgba(0,0,0,.3)');
    grad.addColorStop(1, 'rgba(0,0,0,0)');
    g.fillStyle = grad; g.fillRect(0, 0, 64, 64);
    return new THREE.CanvasTexture(c);
  })();
  const contacts = [[set.mug, .6, .6], [set.pad, .95, .7], [stamp, .75, .42], [set.lamp, .9, .8]].map(([of, w, d]) => {
    const m = new THREE.Mesh(new THREE.PlaneGeometry(w, d), new THREE.MeshBasicMaterial({ map: contactTex, transparent: true, depthWrite: false }));
    m.rotation.x = -Math.PI / 2;
    scene.add(m);
    return { m, of };
  });
  function seat() {
    contacts.forEach(({ m, of }, i) => {
      if (of === set.lamp) m.position.set(2.98 + set.lamp.position.x, .004 + i * .001, -.82);
      else m.position.set(of.position.x, .004 + i * .001 + (of === stamp ? .05 : 0), of.position.z);
      m.material.opacity = of === stamp ? clamp(1 - (stamp.position.y - .055) * 1.6, 0, 1) : 1;
    });
  }

  /* ---------- the lens ---------- */
  const lens = new THREE.ShaderMaterial({
    uniforms: {
      uColor: { value: rt.texture }, uDepth: { value: rt.depthTexture }, uTexel: { value: new THREE.Vector2() },
      uScale: { value: new THREE.Vector2(1, 1) }, uFocus: { value: 6 }, uAperture: { value: 1 }, uMax: { value: 14 }, uCalm: { value: 0 }, uNight: shared.uNight,
      uNear: { value: camera.near }, uFar: { value: camera.far }, uTime: shared.uTime, uTaps: { value: 32 }
    },
    depthTest: false, depthWrite: false,
    vertexShader: 'varying vec2 vUv; void main(){ vUv = uv; gl_Position = vec4(position.xy, 0., 1.); }',
    fragmentShader: /* glsl */`
      uniform sampler2D uColor, uDepth; uniform vec2 uTexel, uScale; uniform float uFocus, uAperture, uMax, uCalm, uNight, uNear, uFar, uTime, uTaps;
      varying vec2 vUv;
      float dist(vec2 uv){ float z = texture2D(uDepth, uv).x * 2. - 1.; return 2. * uNear * uFar / (uFar + uNear - z * (uFar - uNear)); }
      /* blur radius in pixels: nothing near the focus, more in front of it than behind */
      float coc(float d){
        float x = (d - uFocus) / d;
        float r = x < 0. ? max(-x - .12, 0.) * 1.3 : max(x - .07, 0.) * 1.25;
        return min(r * uAperture * uMax, uMax);
      }
      void main(){
        vec2 at0 = vUv * uScale;
        /* the nearest of this pixel and its corners, so a smoothed edge stays with the page it belongs to */
        float d0 = dist(at0);
        for (int i = 0; i < 4; i++) d0 = min(d0, dist(at0 + uTexel * (vec2(mod(float(i), 2.), floor(float(i) / 2.)) * 2. - 1.)));
        float r0 = coc(d0);
        vec3 sum = texture2D(uColor, at0).rgb; float total = 1.;
        for (int i = 1; i < 32; i++){
          if (float(i) >= uTaps) break;
          float a = float(i) * 2.39996, r = sqrt(float(i) / uTaps) * uMax;
          vec2 uv = min(at0 + vec2(cos(a), sin(a)) * r * uTexel, uScale - uTexel);
          float d = dist(uv), c = coc(d);
          /* something blurred in front may spill over; something behind only as far as we are soft ourselves */
          if (d > d0) c = min(c, r0 * 1.6);
          float w = smoothstep(r - 1.5, r + .5, c);
          sum += mix(sum / total, texture2D(uColor, uv).rgb, w); total += 1.;
        }
        vec3 c = sum / total;
        /* restless amber settles to a calm, clear evening */
        float luma = dot(c, vec3(.299, .587, .114));
        vec3 restless = mix(vec3(luma), c, 1.0) * vec3(1.035, .995, .945);
        vec3 k = clamp(restless, 0., 1.);
        restless += (k * k * (3. - 2. * k) - k) * .14;
        vec3 still = mix(vec3(luma), c, .97) * vec3(1.006, 1., .982) + .008;
        c = mix(mix(restless, still, uCalm), c, uNight * .7);
        c = mix(c, .8 + .2 * (1. - exp(-(c - .8) / .2)), step(.8, c));
        vec2 q = vUv - .5;
        c *= 1. - dot(q, q) * mix(.34, .2, uCalm) * (1. + uNight * .9);
        float n = fract(sin(dot(vUv * vec2(1931., 1217.) + fract(uTime), vec2(12.9898, 78.233))) * 43758.5453);
        gl_FragColor = vec4(c + (n - .5) * .018, 1.);
      }`
  });
  const lensScene = new THREE.Scene(), flatCam = new THREE.OrthographicCamera();
  const quad = new THREE.Mesh(new THREE.PlaneGeometry(2, 2), lens);
  quad.frustumCulled = false;
  lensScene.add(quad);

  const shadowCam = new THREE.OrthographicCamera();
  const shadowScene = new THREE.Scene();
  function shadows() {
    renderer.setClearColor(0x000000, 0);
    for (const [target_, key] of [[shadowDesk, 'desk'], [shadowWall, 'wall']]) {
      renderer.setRenderTarget(target_);
      renderer.clear();
      for (const m of [flock, hero, ...(stops?.meshes || [])]) {
        if (!m.mesh.visible) continue;
        const was = m.mesh.material;
        m.mesh.material = m[key];
        shadowScene.add(m.mesh);
        renderer.render(shadowScene, shadowCam);
        m.mesh.material = was;
        scene.add(m.mesh);
      }
    }
  }

  /* ---------- one frame ---------- */
  const ui = { state: null };
  let keys = false; // the keyboard was on one of the film's buttons
  function interface_() {
    let air = 0, going = 0, filed = 0, out = 0;
    for (const s of sheets) { if (s.state === 'air') air++; else if (s.state === 'filed') filed++; else if (s.state === 'out') out++; else going++; }
    const done = filed === sheets.length;
    const state = [air > 0 && !out ? 'can' : '', air > 1 && !out ? 'more' : '', air === 1 && !out ? 'last' : '', done ? 'done' : '',
      !done && P > .16 ? 'quiet' : '', done ? 'end' : P > .16 && filed + going > 0 ? 'mid' : ''].filter(Boolean).join(' ');
    if (state === ui.state) return;
    const wasDone = /\bdone\b/.test(ui.state || '');
    ui.state = state;
    const held = document.activeElement;
    if (held?.classList.contains('film-button')) keys = true;
    else if (held && held !== document.body) keys = false;
    view.dataset.state = state;
    $('#film-file').textContent = air === 1 && !out ? 'File the last one' : 'File a paper';
    /* a button that goes away hands the keyboard to one that is there */
    if (keys && !document.activeElement?.offsetParent || keys && document.activeElement === document.body) [...document.querySelectorAll('.film-button')].find(b => b.offsetParent)?.focus({ preventScroll: true });
    if (done && !wasDone) settleSoon();
    measure();
  }

  let acc = 0, odd = false;
  const eased = (from, to, dt) => (dt ? from + (to - from) * (1 - Math.exp(-dt * (to > from ? 9 : 2.5))) : to);
  function frame(real, to, atY) {
    /* the film's own clock runs slower than the wall's, so papers, drawers and stamp are not hurried */
    const dt = real * PACE.tempo;
    time += dt;
    /* one film time, paced (see pace.js); everything below is placed from it */
    const was_y = eased_y;
    eased_y = atY ?? (to !== undefined ? to * openRange() : pace ? pace.step(real) : scrollY);
    pace?.place();
    target = to ?? (pace ? clamp(eased_y / openRange(), 0, 1) : scrollTarget());
    const past = eased_y > openRange() + H * .9; // the opening has left the window
    const moved_ = Math.abs(eased_y - was_y) > .01;
    /* once the opening has left the window its papers are put away: after a jump or a fling none is left flying over a later stop */
    if (past && sheets.some(s => s.state !== 'filed')) { putAway(); P = 1; redraw = true; }
    stops?.light(eased_y);
    /* the opening's buttons leave as the page moves on */
    const gone = smooth(openRange() + H * .02, openRange() + H * .22, eased_y), buttons = $('.film-bar');
    buttons.style.opacity = gone ? 1 - gone : '';
    buttons.style.visibility = gone === 1 ? 'hidden' : '';
    const acting = stops?.update(dt, eased_y);
    const flying = sheets.some(s => s.state === 'go' || s.state === 'hold' || s.state === 'out');
    /* nothing is drawn again when nothing moves */
    if (dt && past && !moved_ && !acting && !flying && !redraw && Math.abs(P - target) < .001) return;
    redraw = false;
    shared.uTime.value = time;
    const prevP = P;
    P += (target - P) * (dt ? 1 - Math.exp(-dt * 8) : 1);
    if (Math.abs(target - P) < .0004 || pace && to === undefined) P = target; // the pace has smoothed it already
    byScroll(dt);
    drawerWork(dt);
    /* scrolling stirs the air, stopping lets it settle */
    const speed = dt ? Math.abs(P - prevP) / dt : 0;
    stir += (Math.min(speed * 8, 2.2) - stir) * (1 - Math.exp(-dt * (speed * 8 > stir ? 6 : 1.6)));
    airTime += dt * (1 + stir) * (1 - .6 * hush);

    const near_ = pointer.at > time - 1.5 && pointer.x > -1000;
    look.x += ((near_ ? pointer.x / W - .5 : 0) - look.x) * (1 - Math.exp(-dt * 2));
    look.y += ((near_ ? pointer.y / H - .5 : 0) - look.y) * (1 - Math.exp(-dt * 2));

    const hit = time - impactAt;
    const shake = hit >= 0 && hit < .5 ? Math.exp(-hit * 12) * Math.sin(hit * 60) * .014 : 0;
    block.right = eased(block.right, words.right, dt);
    block.bottom = eased(block.bottom, words.bottom, dt);
    frameCamera(P, past ? 0 : time, shake);
    const subject = stops?.aimCamera(eased_y) || 0;
    stops?.place(eased_y);
    acc = Math.min(acc + dt, .25);
    while (acc >= 1 / 120) { air(1 / 120); acc -= 1 / 120; }

    pose(airTime);
    seat();

    /* focus follows the story: the storm, then the cabinet; a sheet held up is what the eye is on */
    const toCab = camera.position.distanceTo(tmp.set(0, .5, -.95));
    const toStorm = camera.position.distanceTo(tmp.set(0, 1.2, -.2));
    let held = 0, at = reading();
    for (const s of sheets) if (s.held > held && !s.quick) { held = s.held; at = s.spot.dist; }
    hush += (star.held - hush) * (1 - Math.exp(-dt * 6));
    lens.uniforms.uFocus.value = lerp(lerp(toStorm, toCab, smooth(.3, .55, P)), at, held);
    lens.uniforms.uAperture.value = 1 - .5 * smooth(.8, 1, P) * (1 - held);
    if (subject) { // at the stops the eye is on what the words are about, and the rest is only a little soft
      const k = smooth(openRange(), openRange() + H * .6, eased_y);
      lens.uniforms.uFocus.value = lerp(lens.uniforms.uFocus.value, subject, k);
      lens.uniforms.uAperture.value = lerp(lens.uniforms.uAperture.value, .34, k);
    }
    lens.uniforms.uMax.value = 13 * ratio * quality * Math.min(1, H / 900);
    /* at the stops only a little is soft, and far fewer samples do for it */
    lens.uniforms.uTaps.value = subject && eased_y > openRange() + H * .5 ? 10 : 32;
    if (quality < .75) lens.uniforms.uTaps.value = Math.min(lens.uniforms.uTaps.value, 16); // a slow machine blurs with fewer samples
    if (lens.uniforms.uTaps.value < 32) lens.uniforms.uMax.value *= .6;
    lens.uniforms.uTexel.value.set(1 / rt.width, 1 / rt.height);
    lens.uniforms.uScale.value.set(rt.viewport.z / rt.width, rt.viewport.w / rt.height);
    lens.uniforms.uCalm.value = subject ? 1 : calm;

    /* and casts its shadows every other frame */
    if (quality >= .75 || !dt || (odd = !odd)) shadows();
    renderer.setRenderTarget(rt);
    renderer.setClearColor(0x000000, 1);
    renderer.clear();
    renderer.render(scene, camera);
    renderer.setRenderTarget(null);
    renderer.render(lensScene, flatCam);
    interface_();
    return true;
  }

  /* ---------- the loop ---------- */
  let last = 0, raf = 0, spent = 0, counted = 0, roomy = 0;
  function tick(now) {
    raf = 0;
    if (!playing) return;
    const gap = last ? (now - last) / 1000 : 0;
    last = now;
    const drew = frame(Math.min(gap, .05));
    /* if frames keep running long, draw fewer pixels; if there is room again for a good while, take them back.
       Frames with nothing to draw say nothing about how fast this machine is. */
    if (drew && gap && gap < .25) { spent += gap; counted++; }
    if (counted >= 45) {
      const mean = spent / counted;
      roomy = mean < .0172 ? roomy + 1 : 0;
      const want = mean > .0195 ? Math.max(.62, quality - .13) : roomy >= 3 && quality < 1 ? Math.min(1, quality + .07) : quality;
      if (want !== quality) { quality = want; useQuality(); }
      spent = counted = 0;
    }
    raf = requestAnimationFrame(tick);
  }
  function wake() {
    const should = visible && !document.hidden && !manual;
    if (should && !playing) { playing = true; last = 0; raf = requestAnimationFrame(tick); }
    if (!should && playing) { playing = false; cancelAnimationFrame(raf); }
  }
  /* the next page slides over the room: once it covers the view there is nothing to draw */
  function seen() {
    wake();
  }
  addEventListener('scroll', () => { lastScroll = performance.now(); seen(); settleSoon(); }, { passive: true });
  addEventListener('touchstart', () => { touching = true; }, { passive: true });
  for (const type of ['touchend', 'touchcancel']) addEventListener(type, e => { touching = e.touches.length > 0; settleSoon(); }, { passive: true });
  /* a press on the scroll bar: the page must not move under a drag */
  addEventListener('mousedown', e => { if (e.clientX >= root.clientWidth) barHeld = true; });
  addEventListener('mouseup', () => { barHeld = false; });
  addEventListener('mousemove', e => { if (barHeld && !e.buttons) barHeld = false; }, { passive: true });
  addEventListener('pagehide', remember);
  document.addEventListener('visibilitychange', wake);
  let sizing = 0;
  addEventListener('resize', () => {
    cancelAnimationFrame(sizing);
    sizing = requestAnimationFrame(() => {
      if (!root.classList.contains('film')) return;
      /* a phone's bars sliding away change the window but not the view: then only the stops move, and nothing is laid out again */
      if (view.clientWidth === W && view.clientHeight === H && Math.min(devicePixelRatio || 1, 1.5) === ratio) {
        if (stops) pace.layout(stops.marks);
        redraw = true; wake();
        return;
      }
      resize(); frame(0); seen();
    });
  });
  backCanvas.addEventListener('webglcontextlost', e => {
    e.preventDefault();
    playing = false; manual = true;
    const past = screen.getBoundingClientRect().bottom < 0;
    fullTrack();
    stillMode();
    if (!past) scrollTo(0, 0);
  });

  /* ---------- the visitor ---------- */
  let touched = false;
  view.addEventListener('pointerdown', e => { touched = e.pointerType === 'touch'; });
  view.addEventListener('click', e => {
    if (e.target.closest('a, button')) return;
    pointer.at = -10; // a click picks; it does not stir
    const r = view.getBoundingClientRect();
    file(e.clientX - r.left, e.clientY - r.top, touched ? 36 : 24);
  });
  addEventListener('keydown', e => {
    if (e.key !== 'Enter' || e.repeat || e.defaultPrevented || e.metaKey || e.ctrlKey || e.altKey) return;
    if (e.target.closest?.('a, button, input, textarea, select, summary')) return;
    if (!visible || !root.classList.contains('film')) return;
    file();
  });
  $('#film-file').addEventListener('click', () => file());
  addEventListener('load', () => { stops?.layout(W, H); pace?.layout(stops.marks); redraw = true; });
  addEventListener('ligpit:moved', () => { pace?.layout(stops.marks); redraw = true; wake(); });
  $('#film-rest').addEventListener('click', fileRest);
  $('#film-again').addEventListener('click', flyAgain);
  view.addEventListener('pointermove', e => {
    if (e.pointerType === 'touch') return;
    const r = view.getBoundingClientRect();
    view.classList.toggle('pickable', !!pick(e.clientX - r.left, e.clientY - r.top, 24));
  });

  /* a reload: back to the same place, if the page has not been put there already */
  if (history.state?.ligpit?.y) scrollTo({ top: history.state.ligpit.y, behavior: 'instant' });
  window.ligpitPlaced = true;
  resize();
  /* each drawer's sheets leave together, the warranty's drawer first */
  { const seen_ = [0, 0, 0, 0, 0, 0]; papers.forEach(p => { p.order = WAVE[p.drawer] * 3.2 + seen_[p.drawer]++; }); }
  P = target = scrollTarget();
  eased_y = scrollY;
  frame(0, P, scrollY);
  view.classList.add('ready');
  backCanvas.classList.add('ready');
  /* what the stops need is made after the first picture, while the visitor is still looking at it */
  const openingPose = () => {
    frameCamera(1, 0, 0);
    const pos = camera.position.clone(), at = V(0, 0, -5).applyQuaternion(camera.quaternion).add(pos);
    return { pos: pos.toArray(), at: at.toArray(), aim: shared.uLampPos.value.clone().add(V(-.62, -.74, .22)) };
  };
  const build = () => {
    if (stops) return;
    stops = makeStops({ scene, set, camera, ink: inkTex, dark: night, openRange, openingPose });
    stops.layout(W, H);
    pace = makePace({ view, openRange, moved: () => { redraw = true; }, arrived: () => remember() });
    pace.layout(stops.marks);
    pace.cut();
    renderer.compile(scene, camera);
    redraw = true;
    frame(0, undefined, scrollY);
  };
  if (scrollY > view.offsetHeight * .3) build(); else (window.requestIdleCallback || (f => setTimeout(f, 200)))(build, { timeout: 1200 });
  if (history.state?.ligpit?.done && scrolled() > openRange() * .5 || scrolled() > openRange() * .9) finishAll();
  seen();

  let gpu = '';
  /* for testing: step the film by hand, so any moment can be looked at again */
  window.__film = {
    /* for testing the path position by position: the film follows the scroll exactly, with the page laid out plainly */
    plain: on => pace?.plain(on),
    pace: () => pace && { film: pace.film, moving: pace.moving, stations: pace.stations },
    manual(on) { manual = on; wake(); },
    step(dt, p, snap) { if (snap) P = p; frame(dt, p); },
    /* for checks: draw the page as scrolled to y */
    at(y, dt = 0) { redraw = true; frame(dt, clamp(y / openRange(), 0, 1), y); },
    world: () => ({ scene, camera }),
    /* for checks: how many of a grid of points over the window have nothing of the room behind them */
    bare(n = 24) {
      const ray = new THREE.Raycaster(), at = new THREE.Vector2();
      let none = 0;
      for (let i = 0; i <= n; i++) for (let j = 0; j <= n; j++) {
        ray.setFromCamera(at.set(i / n * 2 - 1, j / n * 2 - 1), camera);
        const hit = ray.intersectObjects(set.ground, false)[0];
        if (!hit || -hit.point.clone().applyMatrix4(camera.matrixWorldInverse).z > camera.far) none++;
      }
      return none;
    },
    stops() { return { marks: stops?.marks, camera: camera.position.toArray(), y: eased_y }; },
    click(x, y) { return x === undefined ? file() : file(x, y); },
    rest: fileRest,
    move(x, y) { moveTo(x, y); },
    again: flyAgain,
    /* where everything is, for the test of the film's rules */
    /* for checks: points of a sheet (u, v from its lower left) on screen, and whether nothing is in front of them */
    patch(index, uvs) {
      const all = [...papers, star], s = all[index], eye = camera.position, ray = V(), n = V(), at = V(), inv = Q();
      return uvs.map(([u, v]) => {
        const p = V((u - .5) * s.w * s.scale, (v - .5) * s.h * s.scale, 0).applyQuaternion(s.q).add(s.pos);
        ray.copy(p).sub(eye);
        const clear = !all.some(o => {
          if (o === s || o.state === 'filed' || o.state === 'out') return false;
          n.set(0, 0, 1).applyQuaternion(o.q);
          const t = at.copy(o.pos).sub(eye).dot(n) / ray.dot(n);
          if (!(t > 0 && t < .999)) return false;
          at.copy(ray).multiplyScalar(t).add(eye).sub(o.pos).applyQuaternion(inv.copy(o.q).invert());
          return Math.abs(at.x) < o.w * o.scale * .54 && Math.abs(at.y) < o.h * o.scale * .54;
        });
        p.project(camera);
        return [(p.x + 1) / 2 * W, (1 - p.y) / 2 * H, clear];
      });
    },
    probe() {
      const perUnit = H / (2 * Math.tan(camera.fov * Math.PI / 360));
      const see = (p, mesh, index) => {
        const depth = -tmp.copy(p.pos).applyMatrix4(camera.matrixWorldInverse).z;
        tmp.copy(p.pos).project(camera);
        const scale = p.scale, corners = quadOf(p);
        /* the curled surface as the shader draws it, in the room */
        const at = mesh.bend.array, o = index * 4, clock = shared.uTime.value, pw = p.w * scale, ph = p.h * scale, points = [];
        for (let a = 0; a <= 6; a++) for (let b = 0; b <= 8; b++) {
          const x = (a / 6 - .5) * pw, y = (b / 8 - .5) * ph;
          const z = at[o] * (x * x - pw * pw * .083) / Math.max(pw, .01) * 1.6 + at[o + 1] * (y * y - ph * ph * .083) / Math.max(ph, .01) * 1.6
            + at[o + 2] * Math.sin(x * 6 + y * 4.5 + clock * 6.5 + at[o + 3]) * (.35 + Math.abs(x) / Math.max(pw, .01)) * .075
            + at[o + 2] * Math.sin(y * 9 - clock * 4.2 + at[o + 3] * 2) * .022;
          points.push(tmp2.set(x, y, z).applyQuaternion(p.q).add(p.pos).toArray());
        }
        return { points, pos: p.pos.toArray(), x: (tmp.x + 1) / 2 * W, y: (1 - tmp.y) / 2 * H, depth, corners, r: .5 * Math.max(p.w, p.h) * scale * perUnit / depth, k: p.k, held: p.held || 0, state: p.state, drawer: p.drawer, filed: p.state === 'filed', inked: p.inked };
      };
      return {
        sheets: papers.map((p, i) => see(p, flock, i)), star: see(star, hero, 0),
        stamp: stamp.position.toArray(), pad: set.pad.position.toArray(),
        drawers: set.drawers.map((d, i) => ({ home: d.home.toArray(), at: d.group.position.toArray(), W: d.W, H: d.H, D: d.D, open: opens[i] })),
        words, P, time, state: view.dataset.state, rows, lamp: set.lamp.position.x, mug: set.mug.position.toArray(), padAt: set.pad.position.toArray(),
        stampQ: stamp.quaternion.toArray(), stampS: stampScale,
        stampBox: (() => { // on screen, for checks
          const box = new THREE.Box3().setFromObject(stamp), xs = [], ys = [];
          for (let i = 0; i < 8; i++) { tmp.set(i & 1 ? box.max.x : box.min.x, i & 2 ? box.max.y : box.min.y, i & 4 ? box.max.z : box.min.z).project(camera); xs.push((tmp.x + 1) / 2 * W); ys.push((1 - tmp.y) / 2 * H); }
          return stamp.visible ? [Math.min(...xs), Math.min(...ys), Math.max(...xs), Math.max(...ys)] : null;
        })()
      };
    },
    info() {
      /* asked once: the question waits for the graphics card, which would spoil a timing */
      if (!gpu) { const gl = renderer.getContext(), ext = gl.getExtension('WEBGL_debug_renderer_info'); gpu = ext ? gl.getParameter(ext.UNMASKED_RENDERER_WEBGL) : gl.getParameter(gl.RENDERER); }
      return { renderer: gpu, P, time, quality, ratio, filed: count('filed'), air: count('air'), papers: sheets.length, programs: renderer.info.programs.length, calls: renderer.info.render.calls, textures: renderer.info.memory.textures, geometries: renderer.info.memory.geometries };
    },
    lose() { renderer.forceContextLoss(); },
    /* each drawer's front as it is on screen, in pixels within the view */
    fronts() {
      return set.drawers.map(d => [[-1, -1], [1, -1], [1, 1], [-1, 1]].map(([a, b]) => {
        const at = d.group.position;
        tmp2.set(at.x + a * (d.W / 2 + .01), at.y + b * d.H / 2, at.z + d.D / 2 + .03).project(camera);
        return [(tmp2.x + 1) / 2 * W, (1 - tmp2.y) / 2 * H];
      }));
    },
    /* cheap enough to ask every frame */
    peek() { return { time, P, open: opens.slice(), sheets: sheets.map(s => [s.state, s.drawer]) }; }
  };
}

if (root.classList.contains('film')) start().catch(err => { console.warn('The film could not start:', err); stillMode(); });
