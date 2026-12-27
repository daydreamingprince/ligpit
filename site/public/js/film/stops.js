/* The rest of the page, in the same room. Scrolling moves the camera by hand from stop to stop,
   the day going down as it goes, and a sheet of paper leads the way. Where things are depends only
   on how far the page is scrolled; the few things a visitor sets off themselves (a folder, a search,
   a calendar page) move by the clock. */
import * as THREE from '../../vendor/three/three.module.js';
import { shared, surface } from './light.js';
import { canvas, place } from './art.js';
import { box, canvasTexture, PIGMENT, SHELVES } from './room.js';
import { paperSheets } from './paper.js';

const { clamp, lerp } = THREE.MathUtils;
const ramp = (a, b, x) => clamp((x - a) / Math.max(b - a, 1e-6), 0, 1);
const smooth = (a, b, x) => { const t = ramp(a, b, x); return t * t * (3 - 2 * t); };
const V = (x = 0, y = 0, z = 0) => new THREE.Vector3(x, y, z);
const $ = s => document.querySelector(s);
const toward = (from, to, dt, rate) => from + (to - from) * (dt ? 1 - Math.exp(-dt * rate) : 1);

/* ---------- the hours of one day ----------
   sun, sky, light off the floor, how far into night, and how much the lamp gives */
const HOURS = [
  [[.98, .73, .47], [.70, .67, .68], [.52, .42, .34], 0, 0],      // afternoon
  [[1.02, .68, .38], [.60, .56, .52], [.45, .37, .28], .08, .28],  // low sun, the lamp just on
  [[.66, .42, .23], [.42, .40, .37], [.30, .24, .18], .38, .48],   // dusk
  [[.20, .16, .13], [.30, .29, .28], [.19, .155, .12], .78, .80],   // lamplight
  [[.05, .06, .09], [.19, .19, .21], [.125, .102, .082], 1, 1]     // night
];
const LAMP = [1.05, .76, .44];
/* the same hours for the paper the words are written on: its colour, and where its shadow falls (x, y, blur, strength).
   Never so dark that the ink on it drops under 4.5:1. */
const PAPER = [
  [[249, 241, 222], [-9, 13, 24, .42]],
  [[246, 233, 207], [-16, 14, 28, .46]],
  [[234, 219, 192], [-18, 17, 32, .52]],
  [[219, 203, 173], [-12, 20, 34, .62]],
  [[203, 188, 160], [-8, 22, 36, .72]]
];

/* ---------- paper, painted large enough to read ---------- */
const textsOf = svg => [...svg.querySelectorAll('text')];
function ruleOf(g, t) { // where a line of text lies: its left edge, baseline and width, in the page's own measure
  const size = parseFloat(t.getAttribute('font-size') || 12), mono = (t.getAttribute('font-family') || '').includes('Mono');
  g.font = `${t.getAttribute('font-weight') || 400} ${size}px "IBM Plex ${mono ? 'Mono' : 'Sans'}"`;
  g.letterSpacing = `${parseFloat(t.getAttribute('letter-spacing') || 0)}px`;
  const text = t.textContent.replace(/\s+/g, ' '), w = g.measureText(text).width;
  const anchor = t.getAttribute('text-anchor'), x = parseFloat(t.getAttribute('x') || 0) - (anchor === 'middle' ? w / 2 : anchor === 'end' ? w : 0);
  return { x, y: parseFloat(t.getAttribute('y') || 0), w, size, text };
}

function drawReceipt(c, g, lit) {
  const source = $('#check-paper svg'), k = c.width / 300;
  g.setTransform(1, 0, 0, 1, 0, 0);
  g.clearRect(0, 0, c.width, c.height);
  place(g, source, 0, 0, c.width, c.height);
  /* what was read is underlined on the paper itself */
  g.setTransform(k, 0, 0, k, 0, 0);
  const read = { store: /QUAY HARDWARE/i, item: /wall paint|brush set/i, date: /\d\d\/\d\d\/2026/, amount: /\$73\.03/ };
  for (const [word, re] of Object.entries(read)) {
    for (const t of textsOf(source)) {
      const r = ruleOf(g, t), m = re.exec(r.text);
      if (!m) continue;
      /* only the date or the total itself is underlined, not what stands beside it */
      const before = g.measureText(r.text.slice(0, m.index)).width;
      const part = word === 'date' || word === 'amount';
      const x = part ? r.x + before : r.x, w = part ? g.measureText(m[0]).width : r.w;
      if (lit === word) { g.globalCompositeOperation = 'multiply'; g.fillStyle = '#F6D57E'; g.fillRect(x - 3, r.y - r.size, w + 6, r.size * 1.35); g.globalCompositeOperation = 'source-over'; }
      g.strokeStyle = '#B24C32';
      g.lineWidth = lit === word ? 3.4 : 2.2;
      g.lineCap = 'round';
      g.beginPath(); g.moveTo(x, r.y + 4.5); g.quadraticCurveTo(x + w * .5, r.y + 6.5, x + w, r.y + 4); g.stroke();
    }
  }
  g.setTransform(1, 0, 0, 1, 0, 0);
}

/* the page a search turned up, with the word marked in ink on it */
function drawFound(c, g, svg, needle) {
  const page = svg.cloneNode(true);
  page.querySelectorAll('.hl, .found-mark').forEach(e => e.remove());
  const [, , vw, vh] = page.getAttribute('viewBox').split(/\s+/).map(Number);
  c.width = 1000; c.height = Math.round(1000 * vh / vw);
  g.setTransform(1, 0, 0, 1, 0, 0);
  g.clearRect(0, 0, c.width, c.height);
  place(g, page, 0, 0, c.width, c.height);
  if (needle) {
    g.setTransform(c.width / vw, 0, 0, c.width / vw, 0, 0);
    for (const t of textsOf(page)) {
      const r = ruleOf(g, t), lower = r.text.toLowerCase();
      for (let at = lower.indexOf(needle); at >= 0; at = lower.indexOf(needle, at + needle.length)) {
        const x = r.x + g.measureText(r.text.slice(0, at)).width, w = g.measureText(r.text.slice(at, at + needle.length)).width;
        const light = /^#[EF]/i.test(t.getAttribute('fill') || '');
        g.globalCompositeOperation = light ? 'source-over' : 'multiply';
        g.fillStyle = light ? '#F2C75C' : '#F6D06A';
        if (light) g.fillRect(x, r.y + 3, w, 3.5); else g.fillRect(x - 2, r.y - r.size * .92, w + 4, r.size * 1.22);
        g.globalCompositeOperation = 'source-over';
      }
    }
    g.setTransform(1, 0, 0, 1, 0, 0);
  }
  return vw / vh;
}

/* one large sheet of its own, drawn like every other */
function leadSheet(source, ink) {
  const texture = canvasTexture(source);
  const set = paperSheets(texture, ink, 1);
  set.uv.array.set([0, 0, 1, 1]);
  set.fx.array.set([0, 0, 0, 1]);
  set.ink.array.set([.5, .5, .5, .2]);
  const m = new THREE.Matrix4(), s = V();
  const pose = { pos: V(), q: new THREE.Quaternion(), w: 1, h: 1, scale: 0, curl: 0, light: .7 };
  return {
    ...set, texture, pose,
    write() {
      const on = pose.scale > .001;
      set.mesh.visible = on;
      m.compose(pose.pos, pose.q, s.set(pose.w * pose.scale || 1e-5, pose.h * pose.scale || 1e-5, 1));
      set.mesh.setMatrixAt(0, m);
      set.mesh.instanceMatrix.needsUpdate = true;
      set.bend.array.set([pose.curl, pose.curl * .6, pose.curl * .25, 1]);
      set.fx.array[3] = on ? 1 : 0;
      set.hit.array.set([0, 0, pose.light, 1]);
      set.bend.needsUpdate = set.fx.needsUpdate = set.hit.needsUpdate = true;
    }
  };
}

function drawLast() {
  const [c, g] = canvas(1200, 440);
  g.fillStyle = '#FBF6E9'; g.fillRect(0, 0, 1200, 440);
  g.strokeStyle = 'rgba(120,96,60,.28)'; g.lineWidth = 2;
  g.strokeRect(34, 34, 1132, 372);
  g.translate(1052, 338); g.rotate(-.12);
  g.strokeStyle = g.fillStyle = 'rgba(164,71,47,.82)';
  g.lineWidth = 6; g.beginPath(); g.arc(0, 0, 56, 0, Math.PI * 2); g.stroke();
  g.lineWidth = 2.5; g.beginPath(); g.arc(0, 0, 45, 0, Math.PI * 2); g.stroke();
  g.font = '600 24px "IBM Plex Mono"'; g.textAlign = 'center'; g.textBaseline = 'middle'; g.fillText('FILED', 0, 2);
  g.setTransform(1, 0, 0, 1, 0, 0);
  return c;
}
/* the transform that lays a w by h box of the page onto four points of the screen (from its top left, clockwise) */
function onto(w, h, [p0, p1, p2, p3]) {
  const dx1 = p1.x - p2.x, dx2 = p3.x - p2.x, sx = p0.x - p1.x + p2.x - p3.x;
  const dy1 = p1.y - p2.y, dy2 = p3.y - p2.y, sy = p0.y - p1.y + p2.y - p3.y;
  const den = dx1 * dy2 - dx2 * dy1;
  const g = (sx * dy2 - dx2 * sy) / den, k = (dx1 * sy - sx * dy1) / den;
  const n = v => +v.toFixed(7);
  return `matrix3d(${n((p1.x - p0.x + g * p1.x) / w)},${n((p1.y - p0.y + g * p1.y) / w)},0,${n(g / w)},${n((p3.x - p0.x + k * p3.x) / h)},${n((p3.y - p0.y + k * p3.y) / h)},0,${n(k / h)},0,0,1,0,${n(p0.x)},${n(p0.y)},0,1)`;
}

/* ---------- the year folders in the receipts drawer ---------- */
function folders(drawer, dark, shelf = 0) {
  const group = new THREE.Group();
  drawer.group.add(group);
  const kraft = surface({ color: dark ? '#A88E5E' : '#D9BF8C', kind: 2 }), back = surface({ color: dark ? '#93794E' : '#C4A570', kind: 2 });
  const printed = (w, h, draw) => { const [c, g] = canvas(w, h); draw(g); return surface({ map: canvasTexture(c), kind: 3 }); };
  const tab = year => printed(256, 96, g => {
    g.fillStyle = dark ? '#E9E2D2' : '#FDFBF7'; g.fillRect(0, 0, 256, 96);
    g.fillStyle = PIGMENT[shelf]; g.fillRect(0, 0, 14, 96);
    g.fillStyle = '#1F1C18'; g.font = '600 60px "IBM Plex Mono"'; g.textAlign = 'center'; g.textBaseline = 'middle';
    g.fillText(year, 135, 52);
  });
  const slip = seed => printed(320, 420, g => {
    g.fillStyle = dark ? '#E4DCCB' : '#FBF8F0'; g.fillRect(0, 0, 320, 420);
    g.fillStyle = '#3A342B'; g.fillRect(28, 34, 150 + (seed % 3) * 30, 18);
    g.fillStyle = '#B5AC9A';
    for (let i = 0; i < 11; i++) g.fillRect(28, 84 + i * 27, 170 + ((i * 37 + seed * 53) % 90), 8);
    g.fillStyle = PIGMENT[shelf]; g.fillRect(200, 372, 92, 22);
  });
  const years = ['2026', '2025', '2024', '2023'];
  return years.map((year, i) => {
    const f = new THREE.Group();
    group.add(f);
    f.position.set(0, -.262, .19 - i * .135);
    const add = (geo, mat, x, y, z) => { const mesh = new THREE.Mesh(geo, mat); mesh.position.set(x, y, z); f.add(mesh); return mesh; };
    add(box(.68, .44, .008, .003), back, 0, .22, -.022);
    add(box(.68, .37, .008, .003), kraft, 0, .185, .022);
    const at = -.22 + (i % 3) * .21;
    add(box(.19, .07, .008, .003), back, at, .47, -.022);
    add(new THREE.PlaneGeometry(.17, .06), tab(year), at, .47, -.016);
    const papers = new THREE.Group();
    f.add(papers);
    for (let j = 0; j < (i ? 2 : 1); j++) {
      const p = new THREE.Mesh(new THREE.PlaneGeometry(.3, .4), slip(i * 3 + j));
      p.position.set(-.13 + j * .2 + (i % 2) * .05, .215 + j * .01, -.006 + j * .01);
      p.rotation.z = (j - .5) * .07;
      papers.add(p);
    }
    return { year, group: f, papers, pull: 0, home: f.position.clone() };
  });
}

/* ---------- the amount lifted off the receipt ---------- */
function drawAmount(c, g, said) {
  g.fillStyle = '#FBF3DC'; g.fillRect(0, 0, 600, 250);
  g.strokeStyle = '#B24C32'; g.lineWidth = 8; g.strokeRect(14, 14, 572, 222);
  g.textAlign = 'center'; g.fillStyle = '#1F1C18';
  g.font = '500 112px "IBM Plex Mono"'; g.fillText(said ? said.shown : '73.03', 300, 140);
  g.fillStyle = '#8A321E'; g.font = '600 44px "IBM Plex Sans"';
  g.fillText(said ? said.code : 'which currency?', 300, 208);
}

/* ---------- pictures of QR codes, and the tray that sorts them ---------- */
/* squares that look like a code and say nothing: no reader can read them */
function noiseCode(g, x, y, side, seed) {
  const n = 21, k = side / n;
  let s = seed * 2654435761 % 4294967296;
  const next = () => (s = (s * 1664525 + 1013904223) % 4294967296) / 4294967296;
  g.fillStyle = '#1F1C18';
  for (let j = 0; j < n; j++) for (let i = 0; i < n; i++) {
    const corner = (i < 8 && j < 8) || (i > 12 && j < 8) || (i < 8 && j > 12);
    if (!corner && next() < .47) g.fillRect(x + i * k, y + j * k, k + .5, k + .5);
  }
  for (const [i, j] of [[0, 0], [14, 0], [0, 14]]) {
    g.fillRect(x + i * k, y + j * k, 7 * k, 7 * k);
    g.fillStyle = '#FDFBF7'; g.fillRect(x + (i + 1) * k, y + (j + 1) * k, 5 * k, 5 * k);
    g.fillStyle = '#1F1C18'; g.fillRect(x + (i + 2) * k, y + (j + 2) * k, 3 * k, 3 * k);
  }
}
function codePicture(band, title, line, seed) {
  const [c, g] = canvas(360, 470);
  g.fillStyle = '#FDFBF7'; g.fillRect(0, 0, 360, 470);
  g.fillStyle = band; g.fillRect(0, 0, 360, 74);
  g.textAlign = 'center'; g.fillStyle = '#FDFBF7'; g.font = '600 32px "IBM Plex Sans"'; g.fillText(title, 180, 48);
  noiseCode(g, 40, 102, 280, seed);
  g.fillStyle = '#1F1C18'; g.font = '600 30px "IBM Plex Sans"'; g.fillText(line, 180, 436);
  return c;
}
const KINDS = [['Wi-Fi', '#2F5D73'], ['Link', '#3B6B54'], ['Ticket or pass', '#6B4A6E']];
const SLOT = .34, CARD_W = .25, CARD_H = .25 * 470 / 360;
function codeTray(scene, ink, dark) {
  const group = new THREE.Group();
  scene.add(group);
  const wood = surface({ color: dark ? '#5C3D22' : '#7A4C2A', kind: 2, gloss: .5, wear: .7 });
  const floor = surface({ color: dark ? '#8E7752' : '#C9AD7A', kind: 2 });
  const add = (geo, mat, x, y, z) => { const m = new THREE.Mesh(geo, mat); m.position.set(x, y, z); group.add(m); return m; };
  const shade = cast(SLOT * 3 + .03, .47, .07, .45);
  shade.rotation.x = -Math.PI / 2; // flat on the desk
  shade.position.set(-.02, .002, .02);
  group.add(shade);
  add(box(SLOT * 3 + .03, .012, .42, .004), floor, 0, .008, 0);
  add(box(SLOT * 3 + .05, .07, .022, .006), wood, 0, .035, -.215);
  for (let i = 0; i <= 3; i++) add(box(.022, .07, .45, .006), wood, (i - 1.5) * SLOT, .035, 0);
  add(box(SLOT * 3 + .05, .05, .09, .008), wood, 0, .025, .255);
  KINDS.forEach(([name], i) => {
    const [c, g] = canvas(512, 120);
    g.fillStyle = dark ? '#E9E2D2' : '#FDFBF7'; g.fillRect(0, 0, 512, 120);
    g.fillStyle = '#1F1C18'; g.font = '600 62px "IBM Plex Sans"'; g.textAlign = 'center'; g.textBaseline = 'middle';
    g.fillText(name, 256, 64);
    add(new THREE.PlaneGeometry(.29, .068), surface({ map: canvasTexture(c), kind: 3 }), (i - 1) * SLOT, .0512, .255).rotation.x = -Math.PI / 2;
  });
  const sheet = (source) => { const s = leadSheet(source, ink); s.pose.w = CARD_W; s.pose.h = CARD_H; scene.add(s.mesh); return s; };
  /* what is already sorted, then the one that comes */
  const kept = [
    [0, codePicture('#2F5D73', 'Ferry lounge', 'Guest Wi-Fi', 11), .019],
    [1, codePicture('#3B6B54', 'Juniper Street', 'Opening hours', 23), .019],
    [2, codePicture('#6B4A6E', 'Harbour ferry', 'Sample ticket', 37), .019]
  ].map(([slot, source, y]) => ({ ...sheet(source), slot, y }));
  const coming = sheet(codePicture('#A4472F', 'Fennel & Rye', 'Guest Wi-Fi', 5));
  const under = cast(CARD_W, CARD_H, .045, .4);
  under.rotation.x = -Math.PI / 2;
  scene.add(under);
  const flat = new THREE.Quaternion(), E = new THREE.Euler();
  const lie = (q, spin) => q.setFromEuler(E.set(-Math.PI / 2, spin, 0, 'YXZ'));
  const from = V(), to = V(), a = V(), b = V();
  return {
    sheets: [...kept, coming],
    /* at: where the tray stands; go: how far the new picture is on its way; k: how much of it all is there */
    place(at, go, k) {
      group.position.copy(at);
      group.scale.setScalar(k || 1e-5);
      group.visible = k > .001;
      const put = (v, x, y, z) => v.set(x, y, z).multiplyScalar(k).add(at);
      kept.forEach((s, i) => {
        put(s.pose.pos, (s.slot - 1) * SLOT, s.y, -.01);
        lie(s.pose.q, [.05, -.04, .03][i]);
        s.pose.scale = k; s.pose.curl = .015; s.pose.light = .5;
        s.write();
      });
      const e = go * go * (3 - 2 * go), p = coming.pose;
      put(from, .12, .016, .5);
      put(to, -SLOT, .034, 0);
      a.copy(from).y += .42 * k; b.copy(to).y += .42 * k;
      const u = 1 - e;
      p.pos.set(0, 0, 0).addScaledVector(from, u * u * u).addScaledVector(a, 3 * u * u * e).addScaledVector(b, 3 * u * e * e).addScaledVector(to, e * e * e);
      lie(p.q, -.16 * (1 - e) - .06 * e);
      p.scale = k * lerp(1.1, 1, e); p.curl = .015 + .12 * Math.sin(e * Math.PI); p.light = .55;
      coming.write();
      under.visible = k > .001;
      under.position.set(p.pos.x - .02, at.y + (Math.abs(e - .5) > .3 && e > .5 ? .0225 : .003), p.pos.z + .02);
      under.scale.setScalar(k * (1 + .25 * Math.sin(e * Math.PI)) || 1e-5);
      under.material.uniforms.uStrength.value = .4 * (1 - .6 * Math.sin(e * Math.PI));
    }
  };
}

/* ---------- the calendar on the wall ---------- */
const DUE = [['DEC', '29', 'Water bill', 'Meridian Water'], ['JAN', '17', 'Resident pass', 'runs out'], ['', '', 'Nothing', 'else due']];
/* a soft shadow lying flat on whatever is behind: a rounded rectangle, fading out from its edge */
function cast(w, h, soft, strength) {
  const m = new THREE.Mesh(new THREE.PlaneGeometry(w + soft * 2, h + soft * 2), new THREE.ShaderMaterial({
    transparent: true, depthWrite: false,
    uniforms: { uHalf: { value: new THREE.Vector2(w / 2, h / 2) }, uFull: { value: new THREE.Vector2(w / 2 + soft, h / 2 + soft) }, uSoft: { value: soft }, uStrength: { value: strength } },
    vertexShader: 'varying vec2 vUv; void main(){ vUv = uv; gl_Position = projectionMatrix * modelViewMatrix * vec4(position, 1.); }',
    fragmentShader: `uniform vec2 uHalf, uFull; uniform float uSoft, uStrength; varying vec2 vUv;
      void main(){
        vec2 p = abs((vUv - .5) * 2. * uFull) - uHalf;
        float d = length(max(p, 0.)) + min(max(p.x, p.y), 0.);
        gl_FragColor = vec4(.05, .025, .0, uStrength * (1. - smoothstep(-uSoft, uSoft, d)));
      }`
  }));
  return m;
}
/* a brass drawing pin */
function drawingPin() {
  const g = new THREE.Group(), brass = surface({ color: '#B58E48', gloss: 1.8, wear: .35 });
  const head = new THREE.Mesh(new THREE.SphereGeometry(.024, 20, 10, 0, Math.PI * 2, 0, Math.PI / 2), brass);
  head.rotation.x = Math.PI / 2;
  head.position.z = .008;
  const rim = new THREE.Mesh(new THREE.CylinderGeometry(.03, .03, .008, 24), brass);
  rim.rotation.x = Math.PI / 2;
  const shade = cast(.03, .03, .02, .5);
  shade.position.set(-.014, -.016, -.006);
  g.add(shade, rim, head);
  return g;
}
const CAL_AT = V(-1.35, 3.05, -1.72);
function calendarOnWall(scene, dark) {
  const group = new THREE.Group();
  group.position.copy(CAL_AT);
  scene.add(group);
  const add = (geo, mat, x, y, z, to = group) => { const m = new THREE.Mesh(geo, mat); m.position.set(x, y, z); to.add(m); return m; };
  const brass = surface({ color: '#A5824A', gloss: 1.6, wear: .4 });
  const shade = cast(.82, 1.08, .09, .5);
  shade.position.set(-.07, -.08, -.022);
  group.add(shade);
  /* a walnut board hung by its cord from a nail */
  add(box(.82, 1.08, .045, .012), surface({ color: dark ? '#4E3320' : '#6E4426', kind: 2, gloss: .5, wear: .7 }), 0, 0, -.003);
  for (const side of [-1, 1]) {
    const cord = add(new THREE.CylinderGeometry(.006, .006, .37, 6), surface({ color: '#3A2A1C' }), side * .14, .605, 0);
    cord.rotation.z = side * 1.04;
  }
  add(new THREE.SphereGeometry(.028, 16, 10), brass, 0, .7, .005);
  /* the pages not yet torn off give the block its thickness */
  const stock = surface({ color: dark ? '#CFC6B2' : '#E8DFCB' });
  for (let i = 0; i < 4; i++) add(box(.665, .86, .007, .002), stock, (i % 2) * .006 - .003, -.036 - i * .004, .045 - i * .0075);
  add(box(.71, .085, .04, .012), brass, 0, .41, .055);
  for (const x of [-.19, .19]) add(new THREE.TorusGeometry(.034, .007, 8, 24), brass, x, .425, .083).rotation.y = Math.PI / 2;
  const face = ([month, day, title, who]) => {
    const [c, g] = canvas(560, 720);
    g.fillStyle = dark ? '#E9E2D2' : '#FDFBF7'; g.fillRect(0, 0, 560, 720);
    g.fillStyle = '#96601B'; g.fillRect(0, 0, 560, 150);
    g.textAlign = 'center'; g.fillStyle = '#FDFBF7'; g.font = '600 76px "IBM Plex Sans"'; g.letterSpacing = '8px';
    g.fillText(month || 'CLEAR', 284, 108);
    g.letterSpacing = '0px'; g.fillStyle = '#1F1C18';
    if (day) { g.font = '500 290px "IBM Plex Mono"'; g.fillText(day, 280, 440); }
    g.font = '600 58px "IBM Plex Sans"'; g.fillText(title, 280, day ? 560 : 390);
    g.fillStyle = '#6E665B'; g.font = '400 42px "IBM Plex Sans"'; g.fillText(who, 280, day ? 625 : 460);
    return canvasTexture(c);
  };
  const faces = DUE.map(face);
  const geo = new THREE.PlaneGeometry(.66, .85, 6, 10);
  const pages = DUE.map((_, i) => {
    const m = add(geo, surface({ map: faces[i], kind: 3, side: THREE.DoubleSide }), 0, -.03, .058 - i * .002);
    return { m, torn: 0 };
  });
  return {
    group,
    /* the pages torn off so far hang for a moment in the air, then are gone */
    update(dt, done) {
      let busy = false;
      pages.forEach((p, i) => {
        const want = i < done ? 1 : 0;
        const was = p.torn;
        p.torn = dt ? clamp(p.torn + (want ? dt : -dt) / .7, 0, 1) : want;
        if (p.torn !== was) busy = true;
        const t = p.torn, e = t * t;
        p.m.position.set(-.55 * e, -.03 - .5 * e, .058 - i * .002 + .3 * Math.sin(t * Math.PI * .5));
        p.m.rotation.set(-.5 * t, .35 * t, .7 * e);
        p.m.scale.setScalar(1 - smooth(.6, 1, t));
        p.m.visible = t < 1;
      });
      return busy;
    }
  };
}

export function makeStops({ scene, set, camera, ink, dark, openRange, openingPose }) {
  const root = document.documentElement;
  const drawer0 = set.drawers[0];

  const [rc, rg] = canvas(900, 1542);
  drawReceipt(rc, rg, '');
  const receipt = leadSheet(rc, ink);
  const [fc, fg] = canvas(1000, 1364);
  const found = leadSheet(fc, ink);
  const pinHead = drawingPin(), billShade = cast(.27, .37, .035, .4);
  scene.add(receipt.mesh, found.mesh, pinHead, billShade);
  const last = leadSheet(drawLast(), ink);
  scene.add(last.mesh);
  const words = $('#end-h');
  let chosen = 0, chosenDrawer = drawer0;
  const made = [folders(drawer0, dark)];
  let years = made[0];
  const calendar = calendarOnWall(scene, dark);
  const tray = codeTray(scene, ink, dark);
  const [ac, ag] = canvas(600, 250);
  drawAmount(ac, ag, null);
  const amount = leadSheet(ac, ink);
  amount.pose.w = .34; amount.pose.h = .34 * 250 / 600;
  scene.add(amount.mesh);
  /* how far the two new things are on their way; like a folder, they move by the clock once the eye is there */
  let lifted = 0, sorted = 0;
  const trayAt = V(.3, 0, .72), tagFrom = V(), tagTo = V();

  /* ---------- what the page's own controls say ---------- */
  let dirty = true, year = '2026', done = 0, lit = '';
  let wanted = null, shown = null, rise = 0; // the search: the page asked for, the page in the air, how far up
  const hear = (type, fn) => {
    addEventListener(type, e => { fn(e.detail); dirty = true; });
    if (window.ligpitSaid && type in window.ligpitSaid) fn(window.ligpitSaid[type]);
  };
  hear('ligpit:year', d => { year = d.year; });
  hear('ligpit:shelf', d => {
    const i = Math.max(0, SHELVES.indexOf(d.shelf));
    if (i === chosen) return;
    years.forEach(f => { f.group.visible = false; });
    chosen = i;
    chosenDrawer = set.drawers[i];
    years = made[i] ||= folders(chosenDrawer, dark, i);
    if (knots.length) { layout(W, H); dispatchEvent(new Event('ligpit:moved')); }
  });
  /* one pinned sheet for each dated page, drawn from the paper it is about */
  let pinnedPapers = null, due = null;
  hear('ligpit:calendar', d => {
    done = d.done;
    due = d.paper;
    pinnedPapers ||= d.papers.map(svg => {
      const [c, g] = canvas(600, 800);
      const aspect = drawFound(c, g, svg, '');
      const sheet = leadSheet(c, ink);
      sheet.from = svg;
      sheet.aspect = aspect;
      scene.add(sheet.mesh);
      return sheet;
    });
  });
  hear('ligpit:found', d => {
    wanted = d && { svg: d.svg, needle: d.needle, drawer: Math.max(0, SHELVES.indexOf(d.where.split('/')[0].trim())), key: `${d.where}|${d.needle}|${d.svg.textContent}` };
  });
  hear('ligpit:amount', d => {
    drawAmount(ac, ag, d);
    amount.texture.needsUpdate = true;
  });
  const check = $('#check');
  const relight = () => {
    const now = ['item', 'store', 'date', 'amount'].find(w => check.classList.contains(`on-${w}`)) || '';
    if (now === lit) return;
    lit = now;
    drawReceipt(rc, rg, lit);
    receipt.texture.needsUpdate = true;
    dirty = true;
  };
  new MutationObserver(relight).observe(check, { attributes: true, attributeFilter: ['class'] });

  /* ---------- where the camera goes ---------- */
  let W = 1, H = 1, knots = [], marks = {}, tall = false, calendarLeaves = false;
  const sections = () => ['#check', '#folders', '#search', '#calendar', '#codes', '#night'].map(q => $(q));

  /* how much of the desk's front edge is in view at the last stop: all of it where it is small beside
     the window; where it is not, the last stop comes before it and it rises over the picture after */
  const footShown = () => { const f = $('.foot')?.offsetHeight || 0; return f > H * .42 ? 0 : f; };

  /* ---------- the cabinet above the desk's front edge ----------
     Where the edge is too tall to share the window with the last stop, it would rise through the drawer
     labels. One more stop, at the very bottom, takes the eye to where the cabinet stands whole above it. */
  function aboveFoot(subject, still, edge) {
    const span = (list, lo, hi) => [Math.min(...list) - lo, Math.max(...list) + hi];
    const corners = (xs, ys, zs) => xs.flatMap(x => ys.flatMap(y => zs.map(z => V(x, y, z))));
    const home = axis => set.drawers.map(d => d.home[axis]);
    /* the case stands a little past its drawers */
    const xs = span(home('x'), .48, .48), ys = span(home('y'), .345, .35), zs = span(home('z'), .39, .35);
    const cabinet = corners(xs, ys, zs);
    /* each drawer's front, with its label and handle */
    const front = d => corners([-1, 1].map(a => d.home.x + a * (d.W - .05) / 2), [-1, 1].map(b => d.home.y + b * (d.H - .03) / 2), [d.home.z + d.D / 2 + .03]);
    const eye = camera.clone();
    /* where points of the room lie on screen for one knot's camera */
    const seen = (v, points) => {
      eye.position.set(v[0], v[1], v[2]);
      eye.lookAt(v[3], v[4], v[5]);
      eye.setViewOffset(W, H, v[6], v[7], W, H);
      eye.updateMatrixWorld();
      const at = points.map(p => { tmp.copy(p).project(eye); return [(tmp.x + 1) / 2 * W, (1 - tmp.y) / 2 * H]; });
      const [left, right] = span(at.map(p => p[0]), 0, 0), [top, bottom] = span(at.map(p => p[1]), 0, 0);
      return { left, right, top, bottom };
    };
    const at = V((xs[0] + xs[1]) / 2, (ys[0] + ys[1]) / 2, (zs[0] + zs[1]) / 2), from = subject.from.clone().normalize();
    const knot = (dist, ox, oy) => [...from.clone().multiplyScalar(dist).add(at).toArray(), ...at.toArray(), ox, oy, subject.hour, subject.aim.x, subject.aim.y, subject.aim.z];
    const top = 20, air = 16, wide = W * .9, high = edge - air - top;
    if (high > 0) {
      let dist = 8;
      for (let i = 0; i < 8; i++) {
        const b = seen(knot(dist, 0, 0), cabinet);
        dist *= Math.max((b.right - b.left) / wide, (b.bottom - b.top) / high);
      }
      const b = seen(knot(dist, 0, 0), cabinet);
      const face = seen(knot(dist, 0, 0), front(set.drawers[0]));
      /* a drawer narrower than this cannot be read */
      if (face.right - face.left >= 96) return knot(dist, (b.left + b.right) / 2 - W / 2, (b.top + b.bottom) / 2 - (top + edge - air) / 2);
    }
    /* no room to show it: the eye stays, and where the edge would cut the labels it covers the cabinet or
       clears the labels, whichever is the smaller move */
    const whole = seen(still, cabinet), labels = seen(still, set.drawers.flatMap(front));
    if (edge <= labels.top || edge >= labels.bottom) return null;
    const down = edge + 8 - whole.top, up = labels.bottom - (edge - 8), v = still.slice();
    v[7] += down < up ? -down : up;
    return v;
  }

  /* the part of the window the words of a stop leave free, and the camera that fits a box into it */
  function frameBox(section, subject) {
    const slip = section.id === 'night' ? section.querySelector('.offline .wrap') : section.querySelector('.wrap > div:not(.check-paper)');
    let x0 = 0, x1 = W, y0 = 56, y1 = H - 12;
    if (section.classList.contains('end')) {
      y1 = H - footShown() - 12;
    } else if (slip) {
      const r = slip.getBoundingClientRect();
      if (tall) y1 = H - r.height - 24; else x0 = r.right + 24;
    }
    const t = Math.tan(camera.fov * Math.PI / 360);
    const fw = Math.max(x1 - x0, 80) / H, fh = Math.max(y1 - y0, 80) / H;
    const dist = Math.max(subject.h / (fh * 2 * t), subject.w / (fw * 2 * t)) * 1.06;
    return { dist, ox: W / 2 - (x0 + x1) / 2, oy: H / 2 - (y0 + y1) / 2 };
  }

  const SUBJECTS = () => ({
    lamp: { at: V(lampPlace.x, .02, lampPlace.z), from: V(0, .92, .4), w: .68, h: 1.12, hour: 1, aim: V(lampPlace.x, 0, lampPlace.z) },
    drawer: { at: V(chosenDrawer.home.x, chosenDrawer.home.y + .17, chosenDrawer.home.z + .62), from: V(.16, .72, .72), w: 1.15, h: 1.12, hour: 1.6, aim: V(.3, 0, .4) },
    search: { at: V(tall ? 0 : .36, 1.16, -.7), from: V(.04, .17, 1), w: tall ? 1.3 : 1.5, h: 1.72, hour: 2, aim: V(-.2, .5, -.6) },
    calendar: { at: V(CAL_AT.x + .09, CAL_AT.y + .02, -1.72), from: V(.09, .06, 1), w: 1.38, h: 1.42, hour: 2.6, aim: V(CAL_AT.x + (tall ? .8 : .45), CAL_AT.y - (tall ? .7 : .4), -1.72) },
    codes: { at: V(trayAt.x, .02, trayAt.z + (tall ? .08 : .2)), from: V(0, .86, .52), w: 1.12, h: 1.0, hour: 3, aim: V(trayAt.x, 0, trayAt.z) },
    night: { at: V(0, tall ? .9 : 1, -.8), from: V(-.06, .24, 1), w: tall ? 2.75 : 5.5, h: tall ? 1.7 : 2.6, hour: 4, aim: V(.5, 0, 0) },
    end: { at: V(0, tall ? .5 : .42, tall ? .35 : 0), from: V(-.03, .6, 1), w: tall ? 2.75 : 5.6, h: tall ? 2.5 : 2.2, hour: 4, aim: V(0, 0, tall ? 1.3 : lastZ) }
  });

  function layout(width, height) {
    W = width; H = height; tall = W / H < .95;
    lampPlace.x = tall ? -.2 : .5; // clear of the stamp on its pad
    trayAt.x = tall ? -.05 : .3;
    const top = e => e.getBoundingClientRect().top + scrollY;
    const [lampS, drawerS, searchS, calS, codesS, nightS] = sections();
    const subjects = SUBJECTS();
    const range = openRange();
    marks = { open: range };
    const o = openingPose();
    knots = [{ y: range, v: [...o.pos, ...o.at, 0, 0, 0, o.aim.x, o.aim.y, o.aim.z] }];
    const endS = $('.end'), bottom = document.documentElement.scrollHeight - H;
    for (const [name, section] of [['lamp', lampS], ['drawer', drawerS], ['search', searchS], ['calendar', calS], ['codes', codesS], ['night', nightS], ['end', endS]]) {
      const s = subjects[name];
      const last = bottom - ($('.foot')?.offsetHeight || 0) + footShown();
      const a = name === 'end' ? last - H * .06 : top(section);
      const b = Math.max(a + 1, name === 'night' ? top(endS) - H * .55 : name === 'end' ? last : a + section.offsetHeight - H);
      marks[name] = [a, b];
      const f = frameBox(section, s), from = s.from.clone().normalize();
      /* while the camera holds at a stop it still comes a little nearer with every notch */
      for (const [y, near, turn] of [[a, 1.035, -.02], [b, .965, .02]]) {
        const pos = from.clone().applyAxisAngle(V(0, 1, 0), name === 'night' ? turn * 3 : name === 'end' ? 0 : turn).multiplyScalar(f.dist * near).add(s.at);
        knots.push({ y, v: [...pos.toArray(), ...s.at.toArray(), f.ox, f.oy, s.hour, s.aim.x, s.aim.y, s.aim.z] });
      }
    }
    /* (only where there is scrolling left after the last stop: slopes() needs y to rise) */
    if (!footShown() && bottom - marks.end[1] > 1) {
      const v = aboveFoot(subjects.end, knots[knots.length - 1].v, H - $('.foot').offsetHeight);
      if (v) knots.push({ y: bottom, v });
    }
    slopes();
    /* would the night's view cut the calendar? On an upright screen it always does, at the corner; on some wide ones, at the top */
    calendarLeaves = tall || knots.slice(11, 13) /* the night's two */.some(({ v }) => {
      const eye = camera.clone();
      eye.position.set(v[0], v[1], v[2]);
      eye.lookAt(v[3], v[4], v[5]);
      eye.setViewOffset(W, H, v[6], v[7], W, H);
      eye.updateMatrixWorld();
      const top = tmp.set(CAL_AT.x, CAL_AT.y + .72, CAL_AT.z).project(eye).y, foot = tmp.set(CAL_AT.x, CAL_AT.y - .54, CAL_AT.z).project(eye).y;
      return top > .99 && foot < 1;
    });
    dirty = true;
  }

  let relay = 0;
  const watch = new ResizeObserver(() => { cancelAnimationFrame(relay); relay = requestAnimationFrame(() => { if (knots.length) { layout(W, H); dispatchEvent(new Event('ligpit:moved')); } }); });
  document.querySelectorAll('.stop .wrap > div:not(.check-paper), .night .wrap, .foot').forEach(e => watch.observe(e));

  /* a smooth path through the knots that never overshoots one (Fritsch and Carlson) */
  function slopes() {
    const n = knots[0].v.length;
    knots.forEach(k => { k.m = new Array(n).fill(0); });
    for (let c = 0; c < n; c++) {
      const d = knots.slice(1).map((k, i) => (k.v[c] - knots[i].v[c]) / (k.y - knots[i].y));
      for (let i = 1; i < knots.length - 1; i++) {
        if (d[i - 1] * d[i] <= 0) continue;
        const h0 = knots[i].y - knots[i - 1].y, h1 = knots[i + 1].y - knots[i].y, w0 = 2 * h1 + h0, w1 = h1 + 2 * h0;
        knots[i].m[c] = (w0 + w1) / (w0 / d[i - 1] + w1 / d[i]);
      }
    }
  }
  const out = [];
  function sample(y) {
    let i = 0;
    while (i < knots.length - 2 && y > knots[i + 1].y) i++;
    const a = knots[i], b = knots[i + 1], h = b.y - a.y, t = clamp((y - a.y) / h, 0, 1), t2 = t * t, t3 = t2 * t;
    for (let c = 0; c < a.v.length; c++)
      out[c] = (2 * t3 - 3 * t2 + 1) * a.v[c] + (t3 - 2 * t2 + t) * h * a.m[c] + (-2 * t3 + 3 * t2) * b.v[c] + (t3 - t2) * h * b.m[c];
    return out;
  }

  /* how far along a passage between two stops */
  const passage = (y, from, to) => ramp(marks[from]?.[1] ?? marks.open, marks[to][0], y);
  const bez = (p0, p1, p2, p3, t, to) => {
    const u = 1 - t;
    return to.set(0, 0, 0).addScaledVector(p0, u * u * u).addScaledVector(p1, 3 * u * u * t).addScaledVector(p2, 3 * u * t * t).addScaledVector(p3, t * t * t);
  };
  const open = [0, 0, 0, 0, 0, 0];
  const E = new THREE.Euler(), qa = new THREE.Quaternion(), qb = new THREE.Quaternion();
  const turn = (q, x, y, z) => q.setFromEuler(E.set(x, y, z, 'YXZ'));
  const lastZ = .72, lampPlace = V(.5, .014, .86), tmp = V(), mouth = V(), inFolder = V(), camAt = V(), camPos = V(), follow = V();

  function moveReceipt(y) {
    const p = receipt.pose;
    p.w = .62; p.h = .62 * 514 / 300;
    const f = years[0], lift = f.group.position;
    inFolder.set(.05, lift.y + lerp(.236, .42, smooth(.7, 1, open[chosen])), lift.z + .004).add(chosenDrawer.group.position);
    mouth.set(drawer0.home.x, drawer0.home.y + .72, drawer0.home.z + .5);
    const o = marks.open;
    const come = ramp(o * .86, marks.lamp[0], y), go = passage(y, 'lamp', 'drawer');
    if (go <= 0) {
      /* up out of the receipts drawer and down under the lamp */
      bez(mouth, tmp.set(mouth.x + .2, mouth.y + .5, mouth.z + .6), V(lampPlace.x - .3, .9, lampPlace.z), lampPlace, smooth(0, 1, come), p.pos);
      turn(qa, -.25, .4, .5); turn(qb, -Math.PI / 2, -.07, 0);
      p.q.copy(qa).slerp(qb, smooth(.15, .95, come));
      p.scale = smooth(0, .22, come) * lerp(.5, 1, smooth(0, .7, come));
      p.curl = .02 + .25 * Math.sin(come * Math.PI);
      p.light = lerp(.55, .42, come);
    } else {
      /* and from there into the newest year's folder */
      const e = smooth(0, 1, go);
      bez(lampPlace, V(lampPlace.x - .5, .8, lampPlace.z - .2), V(inFolder.x, inFolder.y + (tall ? 1.28 : 1.08), inFolder.z), inFolder, e, p.pos);
      turn(qa, -Math.PI / 2, -.07, 0); turn(qb, 0, 0, .03);
      p.q.copy(qa).slerp(qb, smooth(.1, .9, go));
      p.scale = lerp(1, .44, smooth(.2, .8, go));
      p.curl = .02 + .2 * Math.sin(go * Math.PI);
      p.light = lerp(.42, .25, go);
      if (y > lerp(marks.drawer[1], marks.search[0], .7)) p.scale = 0;
    }
  }

  function moveFound(y) {
    const p = found.pose;
    if (!shown) { p.scale = 0; return; }
    const up = smooth(.28, .96, passage(y, 'drawer', 'search'));
    const on = passage(y, 'search', 'calendar');
    const d = set.drawers[shown.drawer];
    const aspect = shown.aspect;
    p.h = Math.min(1.08, .94 / aspect); p.w = p.h * aspect;
    mouth.set(d.group.position.x, d.group.position.y + .05, d.group.position.z + .1);
    const high = tmp.set(tall ? 0 : .62, 1.36, -.55); // beside the calendar, not across it
    const a = up * smooth(.25, 1, rise);
    bez(mouth, V(mouth.x, mouth.y + 1.15, mouth.z - .02), V(high.x, high.y + .1, high.z - .05), high, a, p.pos);
    turn(qa, -Math.PI / 2, 0, 0); turn(qb, -.06, 0, -.012);
    p.q.copy(qa).slerp(qb, smooth(.15, .85, a));
    p.scale = smooth(0, .18, a) * lerp(.4, 1, smooth(.62, 1, a));
    p.light = .75;
    p.curl = .02 + .16 * Math.sin(a * Math.PI);
    if (on > 0) {
      if (due && shown.svg === due) { // it is the paper the calendar page is about: it goes there and is pinned up
        const e = smooth(0, 1, on);
        pinAt(p, pinPose);
        bez(high.clone(), V(-.2, 1.95, -.2), V(pinPose.x, pinPose.y + .4, -1.0), pinPose, e, p.pos);
        p.q.copy(qb).slerp(turn(qa, 0, 0, .06), e);
        p.scale = lerp(1, pinPose.z2, e);
        p.curl = .02 + .2 * Math.sin(on * Math.PI);
        p.light = lerp(.75, .35, e);
      } else { // anything else goes back into its drawer
        const back = a * (1 - smooth(0, .65, on));
        bez(mouth, V(mouth.x, mouth.y + 1.15, mouth.z - .02), V(high.x, high.y + .1, high.z - .05), high, back, p.pos);
        turn(qa, -Math.PI / 2, 0, 0);
        p.q.copy(qa).slerp(qb, smooth(.15, .85, back));
        p.scale = smooth(0, .18, back) * lerp(.4, 1, smooth(.62, 1, back));
      }
    }
  }
  /* where a pinned sheet of a given shape hangs: its top stays at the pin whatever its height */
  const pinPose = V(), pinTop = () => V(CAL_AT.x + (tall ? .34 : .45), calendar.group.position.y - (tall ? .14 : .1), CAL_AT.z + .11);
  function pinAt(sheet, to) {
    const scale = Math.min((tall ? .26 : .31) / sheet.w, (tall ? .34 : .4) / sheet.h);
    to.copy(pinTop());
    to.y -= sheet.h * scale / 2 - .02;
    to.z2 = scale;
    return to;
  }
  /* the pinned paper for the page shown, standing in until (or unless) the searched sheet is that paper */
  function movePinned(y) {
    const on = passage(y, 'search', 'calendar'), carried = shown && due && shown.svg === due;
    let pinned = null;
    pinnedPapers?.forEach(sheet => {
      const p = sheet.pose, mine = sheet.from === due;
      p.h = Math.min(1.08, .94 / sheet.aspect); p.w = p.h * sheet.aspect;
      pinAt(p, pinPose);
      p.pos.copy(pinPose);
      turn(p.q, 0, 0, .06);
      p.light = .35; p.curl = .02;
      p.scale = mine && calendar.group.visible && !(carried && on < 1) ? pinPose.z2 : 0;
      sheet.write();
      if (p.scale) pinned = p;
    });
    if (carried && on > .93) pinned = found.pose;
    if (carried && on >= 1) { found.pose.scale = 0; pinned = pinnedPapers?.find(s => s.from === due)?.pose; }
    pinHead.visible = billShade.visible = !!pinned;
    if (!pinned) return;
    const top = pinTop();
    pinHead.position.set(top.x, top.y - .012, top.z + .012);
    billShade.position.set(top.x - .03, top.y - pinned.h * pinned.scale / 2 - .02, top.z - .03);
    billShade.scale.set(pinned.w * pinned.scale / .27, pinned.h * pinned.scale / .37, 1);
  }

  /* how far each drawer is drawn out for the sake of the stops */
  function drawers(y) {
    open.fill(0);
    const o = marks.open;
    const leave = smooth(o * .66, o * .9, y) * (1 - smooth(.35, .8, ramp(o, marks.lamp[0], y)));
    const file = smooth(0, .45, passage(y, 'lamp', 'drawer')) * (1 - smooth(.3, .75, passage(y, 'drawer', 'search')));
    open[0] = leave;
    open[chosen] = Math.max(open[chosen], file * 1.12);
    if (shown) {
      const up = passage(y, 'drawer', 'search'), on = passage(y, 'search', 'calendar'), away = passage(y, 'codes', 'night');
      open[shown.drawer] = Math.max(open[shown.drawer], smooth(0, .25, up) * smooth(0, .25, rise) * (1 - smooth(.15, .5, on)), smooth(.15, .45, away) * (1 - smooth(.85, 1, away)));
    }
  }

  function moveFolders(dt, y) {
    const here = y > lerp(marks.lamp[1], marks.drawer[0], .8) && y < lerp(marks.drawer[1], marks.search[0], .25);
    let busy = false;
    for (const f of years) {
      const want = here && f.year === year ? 1 : 0;
      const was = f.pull;
      f.pull = toward(f.pull, want, dt, 9);
      if (Math.abs(f.pull - want) < .002) f.pull = want;
      if (f.pull !== was) busy = true;
      const up = f.pull * smooth(.7, 1, open[chosen]); // a pulled folder goes down again before the drawer can shut
      f.group.position.set(f.home.x, f.home.y + up * .23, f.home.z + up * .02);
      f.group.rotation.x = up * .07;
      f.papers.position.y = up * .07;
      f.group.visible = chosenDrawer.group.position.z > chosenDrawer.home.z + .05;
    }
    return busy;
  }

  /* the total, lifted off the receipt to where only the bars were */
  function moveAmount(dt, y) {
    const here = y > lerp(marks.open, marks.lamp[0], .9) && y < lerp(marks.lamp[1], marks.drawer[0], .15);
    const was = lifted;
    lifted = dt ? clamp(lifted + (here ? dt / .9 : -dt / .3), 0, 1) : +here;
    const e = lifted * lifted * (3 - 2 * lifted), p = amount.pose, page = receipt.pose;
    const long = page.h * page.scale;
    tagFrom.set(page.pos.x + .17 * page.scale, page.pos.y + .006, page.pos.z + long * .09);
    tagTo.set(page.pos.x + .15, page.pos.y + .1, page.pos.z + long * .3);
    p.pos.lerpVectors(tagFrom, tagTo, e);
    turn(p.q, -Math.PI / 2, -.07 + .12 * e, 0);
    /* it goes before the receipt leaves */
    p.scale = smooth(0, .25, e) * lerp(.45, 1, e) * page.scale * (1 - smooth(0, .08, passage(y, 'lamp', 'drawer')));
    p.curl = .02; p.light = .42;
    amount.write();
    return lifted !== was;
  }
  /* the tray of codes is on the desk from when the eye is up on the wall until night clears it */
  function moveCodes(dt, y) {
    const here = y > lerp(marks.calendar[1], marks.codes[0], .8); // sorted stays sorted; scrolling back up undoes it
    const was = sorted;
    sorted = dt ? clamp(sorted + (here ? dt / 1.5 : -dt / .5), 0, 1) : +here;
    const there = y > lerp(marks.search[1], marks.calendar[0], .9);
    tray.place(trayAt, sorted, there ? 1 - smooth(.02, .3, passage(y, 'codes', 'night')) : 0);
    return sorted !== was;
  }

  /* ---------- one frame ----------
     y is the scroll as the camera sees it, eased. Returns whether anything is still moving. */
  function update(dt, y) {
    if (!knots.length) return false;
    let busy = dirty;
    dirty = false;
    /* a new search: the old page goes down before the new one comes up */
    const change = (wanted?.key || '') !== (shown?.key || '');
    if (change && (rise <= .001 || !shown || !dt || y < marks.drawer[1] || y > marks.search[1] + H * .5)) {
      shown = wanted && { ...wanted };
      if (shown) {
        const before = fc.height;
        shown.aspect = drawFound(fc, fg, shown.svg, shown.needle);
        if (fc.height !== before) found.texture.dispose();
        found.texture.needsUpdate = true;
      }
      busy = true;
    }
    const goal = shown && (wanted?.key === shown.key) ? 1 : 0;
    const was = rise;
    rise = dt ? clamp(rise + (goal ? dt / .45 : -dt / .22), 0, 1) : goal;
    if (rise !== was || change) busy = true;
    if (calendar.update(dt, done)) busy = true;
    /* where the night's view would cut the calendar, it leaves whole, upward, as the eye moves on */
    calendar.group.position.y = CAL_AT.y + (calendarLeaves ? 1.5 * smooth(0, .6, passage(y, 'calendar', 'codes')) : 0);
    calendar.group.visible = y > marks.lamp[0] - H * .2; // hung while the eye is on the desk, so it never shows behind the headline
    drawers(y);
    if (moveFolders(dt, y)) busy = true;
    moveReceipt(y);
    moveFound(y);
    receipt.write();
    if (moveAmount(dt, y)) busy = true;
    if (moveCodes(dt, y)) busy = true;
    movePinned(y);
    found.write();
    return busy;
  }

  /* put the camera where the path says, once the opening is behind */
  function aimCamera(y) {
    const o = marks.open;
    if (!knots.length || y <= o) { camera.clearViewOffset(); return 0; }
    const v = sample(y);
    const k = smooth(o, o + H * .25, y);
    camPos.set(v[0], v[1], v[2]);
    camAt.set(v[3], v[4], v[5]);
    /* on the way, the eye follows the sheet that leads */
    for (const [from, to, sheet, much] of [['open', 'lamp', receipt, .5], ['lamp', 'drawer', receipt, .3], ['drawer', 'search', found, .25], ['search', 'calendar', found, .35]]) {
      const u = from === 'open' ? ramp(o, marks.lamp[0], y) : passage(y, from, to);
      if (u <= 0 || u >= 1 || sheet.pose.scale < .05) continue;
      camAt.lerp(follow.copy(sheet.pose.pos), Math.sin(u * Math.PI) ** 2 * much);
    }
    const carry = passage(y, 'lamp', 'drawer'); // the sheet comes up toward the eye here, so the eye gives ground
    if (carry > 0 && carry < 1) camPos.sub(camAt).multiplyScalar(1 + .75 * Math.sin(carry * Math.PI) ** 2).add(camAt);
    if (k < 1) {
      tmp.set(0, 0, -camPos.distanceTo(camAt)).applyQuaternion(camera.quaternion).add(camera.position);
      camPos.lerpVectors(camera.position, camPos, k);
      camAt.lerpVectors(tmp, camAt, k);
    }
    camera.position.copy(camPos);
    camera.lookAt(camAt);
    camera.setViewOffset(W, H, v[6] * k, v[7] * k, W, H);
    camera.updateMatrixWorld();
    return camPos.distanceTo(camAt);
  }

  const corners = [V(), V(), V(), V()];
  let laid = '';
  function place(y) {
    const p = last.pose;
    p.w = tall ? 2 : 2.05; p.h = p.w * 440 / 1200;
    /* the last sheet is laid down as the reader arrives, not left lying there behind the words before.
       A reader may stop anywhere, so it drops a short way, over a short stretch, with its words soon whole */
    const laying = knots.length ? smooth(marks.end[1] - H * .5, marks.end[1] - H * .3, y) : 0, on = laying > 0;
    p.pos.set(0, .016 + (1 - laying) * .12, (tall ? 1.5 : lastZ) + (1 - laying) * .1);
    turn(p.q, -Math.PI / 2, 0, 0);
    p.scale = on ? 1 : 0;
    p.light = .5;
    p.curl = .012;
    last.write();
    let next = 'off';
    if (on) {
      const ew = words.offsetWidth, eh = words.offsetHeight;
      [[-1, -1], [1, -1], [1, 1], [-1, 1]].forEach(([sx, sz], i) => {
        const v = corners[i].set(sx * p.w / 2, p.pos.y + .004, p.pos.z + sz * p.h / 2).project(camera);
        v.set((v.x + 1) / 2 * W, (1 - v.y) / 2 * H, 0);
      });
      next = onto(ew, eh, corners);
    }
    if (next === laid && laying === 1) return;
    laid = next;
    words.style.transform = next === 'off' ? '' : next;
    words.style.opacity = next === 'off' ? '0' : String(Math.min(1, laying * 8));
  }

  /* the day goes down as the page goes down */
  const aim = V();
  function light(y) {
    let hour = 0;
    aim.copy(shared.uLampPos.value).add(tmp.set(-.62, -.74, .22));
    if (knots.length && y > marks.open) { const v = sample(y); hour = v[8]; aim.set(v[9], v[10], v[11]); }
    if (dark) hour = 3.3 + hour * .175;
    const i = Math.min(HOURS.length - 2, Math.floor(hour)), t = hour - i, a = HOURS[i], b = HOURS[i + 1];
    const mix3 = (c, n) => c.setRGB(lerp(a[n][0], b[n][0], t), lerp(a[n][1], b[n][1], t), lerp(a[n][2], b[n][2], t));
    mix3(shared.uSun.value, 0); mix3(shared.uSky.value, 1); mix3(shared.uBounce.value, 2);
    const night = lerp(a[3], b[3], t), lamp = lerp(a[4], b[4], t);
    shared.uNight.value = night;
    const gain = lamp / Math.max(night, .02);
    shared.uLamp.value.setRGB(LAMP[0] * gain, LAMP[1] * gain, LAMP[2] * gain);
    shared.uLampDir.value.copy(aim).sub(shared.uLampPos.value).normalize();
    paper(hour);
  }
  let stock = -1;
  function paper(hour) {
    const h = Math.round(clamp(hour, 0, 4) * 25) / 25;
    if (h === stock) return;
    stock = h;
    const i = Math.min(3, Math.floor(h)), t = h - i, mix = (n, j) => lerp(PAPER[i][n][j], PAPER[i + 1][n][j], t);
    const set = (k, v) => root.style.setProperty(k, v);
    set('--slip', `rgb(${[0, 1, 2].map(j => Math.round(mix(0, j))).join(' ')})`);
    set('--slip-x', `${mix(1, 0).toFixed(1)}px`);
    set('--slip-y', `${mix(1, 1).toFixed(1)}px`);
    set('--slip-blur', `${mix(1, 2).toFixed(1)}px`);
    set('--slip-shade', mix(1, 3).toFixed(3));
  }

  return { layout, update, aimCamera, place, light, open, meshes: [receipt, found, last, amount], get marks() { return marks; }, poke() { dirty = true; } };
}
