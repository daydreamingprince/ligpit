// The Ligpit icon, modeled from nothing: no files are loaded.
import * as THREE from 'three';

const V = (x, y, z) => new THREE.Vector3(x, y, z);
const sat = (t) => Math.min(1, Math.max(0, t));
const smooth = (a, b, t) => { t = sat((t - a) / (b - a)); return t * t * (3 - 2 * t); };
function rng(seed) { return () => (seed = (seed * 16807) % 2147483647) / 2147483647; }

// ---------- procedural textures ----------
function canvasTex(w, h, draw, color = true) {
  const c = document.createElement('canvas'); c.width = w; c.height = h;
  draw(c.getContext('2d'), w, h);
  const t = new THREE.CanvasTexture(c);
  if (color) t.colorSpace = THREE.SRGBColorSpace;
  t.anisotropy = 16; return t;
}
// Honey wood like the drawers in the landing page room: flat-sawn growth rings with a few arches, fibre and pores.
function wood(seed = 7) {
  return canvasTex(2048, 2048, (g, w, h) => {
    const r = rng(seed), grid = Array.from({ length: 256 * 256 }, r);
    const noise = (x, y) => {
      const xi = Math.floor(x), yi = Math.floor(y), fx = x - xi, fy = y - yi, sx = fx * fx * (3 - 2 * fx), sy = fy * fy * (3 - 2 * fy);
      const at = (i, j) => grid[((j & 255) << 8) | (i & 255)];
      return (at(xi, yi) * (1 - sx) + at(xi + 1, yi) * sx) * (1 - sy) + (at(xi, yi + 1) * (1 - sx) + at(xi + 1, yi + 1) * sx) * sy;
    };
    const img = g.createImageData(w, h);
    const early = [208, 156, 84], late = [134, 82, 36], pale = [226, 180, 110];
    for (let y = 0; y < h; y++) for (let x = 0; x < w; x++) {
      const warp = 46 * noise(x / 420, y / 260) + 14 * noise(x / 110, y / 70) + 3 * noise(x / 23, y / 17);
      const arch = 250 * Math.exp(-(((x - 1450) / 430) ** 2)) * smooth(0, 700, y) * (1 - smooth(1300, 2000, y));
      const t = (y + warp + arch) / 92 + 0.9 * noise(3.3, (y + warp + arch) / 230);
      const ring = t - Math.floor(t), dark = Math.pow(ring, 3.2) * (1 - smooth(0.93, 1, ring));
      const tone = noise(x / 900, (y + warp) / 120), fibre = noise(x / 46, (y + warp * 0.5) / 2.2) - 0.5;
      const d = (y * w + x) * 4;
      for (let c = 0; c < 3; c++) {
        const base = early[c] + (pale[c] - early[c]) * smooth(0.45, 0.8, tone);
        img.data[d + c] = (base + (late[c] - base) * dark * (0.42 + 0.4 * noise(x / 300, Math.floor(t) * 7.7))) * (1 + 0.13 * fibre);
      }
      img.data[d + 3] = 255;
    }
    g.putImageData(img, 0, 0);
    g.strokeStyle = '#6A3B16'; g.lineCap = 'round';
    for (let i = 0; i < 9000; i++) { const x = r() * w, y = r() * h; g.globalAlpha = 0.12 + r() * 0.3; g.lineWidth = 0.8 + r() * 1.4; g.beginPath(); g.moveTo(x, y); g.lineTo(x + 5 + r() * 18, y + r() - 0.5); g.stroke(); }
    g.globalAlpha = 1;
  });
}

// ---------- the receipt ----------
// The L: the printed stem comes down on the left and turns under along the diagonal; the blank
// foot comes out from beneath it and runs into the slot. The outer corner stays square.
const W = 2.6, XS = -2.95, TOP = 3.12, YB = -3.0, SX = 2.62, TEETH = 5, TOOTH = 0.3;
const XE = SX + 0.56;                       // where the foot ends, out of sight under the slot
const INK_RED = '#B24C32';

function paperTextures() {
  const PX = 220;
  const grain = (g, cw, ch, seed) => { const r = rng(seed); g.globalAlpha = 0.14; for (let i = 0; i < 16000; i++) { g.fillStyle = r() < 0.5 ? '#8a7a55' : '#ffffff'; g.fillRect(r() * cw, r() * ch, 1 + r() * 7, 1.4); } g.globalAlpha = 1; };
  const front = canvasTex(Math.round(W * PX), Math.round((TOP - YB) * PX), (g, cw, ch) => {
    g.fillStyle = '#FFFCF5'; g.fillRect(0, 0, cw, ch); grain(g, cw, ch, 3);
    const px = (v) => v * PX, cy = (y) => (TOP - y) * PX;
    const bar = (x, y, bw, bh, c) => { g.fillStyle = c; g.beginPath(); g.roundRect(px(x), cy(y), px(bw), px(bh), px(bh) / 2); g.fill(); };
    const ink = '#6E665B', dark = '#1F1C18';
    bar(0.6, 2.6, W - 1.2, 0.3, dark);
    [[0.98, 0.48], [0.72, 0.36], [1.14, 0.48], [0.64, 0.48]].forEach(([a, b], i) => { bar(0.32, 1.9 - i * 0.46, a, 0.17, ink); bar(W - 0.32 - b, 1.9 - i * 0.46, b, 0.17, ink); });
    g.fillStyle = ink; for (let x = 0.32; x < W - 0.35; x += 0.2) g.fillRect(px(x), cy(0.07), px(0.11), px(0.045));
    bar(0.32, -0.2, 0.62, 0.26, dark); bar(W - 1.1, -0.2, 0.78, 0.26, INK_RED);
  });
  const len = XE - XS;
  const back = canvasTex(Math.round(len * PX), Math.round(W * PX), (g, cw, ch) => {
    g.fillStyle = '#F8EFDA'; g.fillRect(0, 0, cw, ch); grain(g, cw, ch, 9);
    // the printing on the other side, showing through thin paper
    g.filter = 'blur(2.5px)'; g.globalAlpha = 0.14; g.fillStyle = '#4a4034';
    [[1.55, 1.5], [2.05, 0.95], [2.55, 1.7], [3.05, 1.2], [3.55, 1.6], [4.05, 0.9]].forEach(([x, l]) => { g.beginPath(); g.roundRect(x * PX, 0.32 * PX, 0.17 * PX, l * PX * 0.8, 0.08 * PX); g.roundRect(x * PX, ch - 0.78 * PX, 0.17 * PX, 0.48 * PX, 0.08 * PX); g.fill(); });
    g.globalAlpha = 1; g.filter = 'none';
    const from = cw - 1.2 * PX, ramp = g.createLinearGradient(from, 0, cw - 0.2 * PX, 0);
    [[0, 'rgba(70,40,12,0)'], [0.55, 'rgba(70,40,12,0.34)'], [1, 'rgba(25,12,2,0.93)']].forEach(([o, c]) => ramp.addColorStop(o, c));
    g.fillStyle = ramp; g.fillRect(from, 0, cw - from, ch);
  });
  return [front, back];
}

// A sheet with thickness from its middle surface at(u, v): printed face, other face, cut edges.
function sheet(nu, nv, at, uv, mats, thick = 0.06) {
  const mid = [], tex = [];
  for (let j = 0; j <= nv; j++) for (let i = 0; i <= nu; i++) { mid.push(at(i / nu, j / nv)); tex.push(uv(i / nu, j / nv)); }
  const id = (i, j) => j * (nu + 1) + i;
  const nrm = mid.map((_, k) => {
    const i = k % (nu + 1), j = (k - i) / (nu + 1);
    const a = mid[id(Math.min(i + 1, nu), j)].clone().sub(mid[id(Math.max(i - 1, 0), j)]);
    const b = mid[id(i, Math.min(j + 1, nv))].clone().sub(mid[id(i, Math.max(j - 1, 0))]);
    return b.cross(a).normalize();
  });
  const pos = [], uvs = [], normals = [], idx = [], g = new THREE.BufferGeometry();
  const push = (k, side, n) => { const p = mid[k].clone().addScaledVector(nrm[k], side * thick / 2); pos.push(p.x, p.y, p.z); uvs.push(...tex[k]); normals.push(n.x, n.y, n.z); return pos.length / 3 - 1; };
  [1, -1].forEach((side, group) => {
    const at0 = pos.length / 3, start = idx.length;
    mid.forEach((_, k) => push(k, side, nrm[k].clone().multiplyScalar(side)));
    for (let j = 0; j < nv; j++) for (let i = 0; i < nu; i++) {
      const a = at0 + id(i, j), b = at0 + id(i + 1, j), c = at0 + id(i + 1, j + 1), d = at0 + id(i, j + 1);
      side > 0 ? idx.push(a, c, b, a, d, c) : idx.push(a, b, c, a, c, d);
    }
    g.addGroup(start, idx.length - start, group);
  });
  const rim = [], start = idx.length;
  for (let i = 0; i < nu; i++) rim.push(id(i, 0));
  for (let j = 0; j < nv; j++) rim.push(id(nu, j));
  for (let i = nu; i > 0; i--) rim.push(id(i, nv));
  for (let j = nv; j > 0; j--) rim.push(id(0, j));
  rim.forEach((k, n) => {
    const l = rim[(n + 1) % rim.length];
    const out = mid[l].clone().sub(mid[k]).normalize().cross(nrm[k]).normalize();
    const q = [[k, 1], [l, 1], [l, -1], [k, -1]].map(([m, s]) => push(m, s, out));
    idx.push(q[0], q[1], q[2], q[0], q[2], q[3]);
  });
  g.addGroup(start, idx.length - start, 2);
  g.setAttribute('position', new THREE.Float32BufferAttribute(pos, 3));
  g.setAttribute('uv', new THREE.Float32BufferAttribute(uvs, 2));
  g.setAttribute('normal', new THREE.Float32BufferAttribute(normals, 3));
  g.setIndex(idx);
  const mesh = new THREE.Mesh(g, mats); mesh.castShadow = mesh.receiveShadow = true; return mesh;
}

function receipt({ lift }) {
  const [frontMap, backMap] = paperTextures();
  const paper = (map, glow) => new THREE.MeshPhysicalMaterial({ map, roughness: 0.74, sheen: 0.3, sheenRoughness: 0.6, sheenColor: 0xfff0d0, emissive: 0xfff2dc, emissiveMap: map, emissiveIntensity: glow, side: THREE.DoubleSide });
  const edge = new THREE.MeshStandardMaterial({ color: 0xf6ead0, roughness: 0.8, emissive: 0xf6ead0, emissiveIntensity: 0.08, side: THREE.DoubleSide });
  const front = paper(frontMap, 0.27), back = paper(backMap, 0.2);
  const g = new THREE.Group(), base = 0.12, R = 0.11, roll = Math.SQRT2 * R;
  const zig = (u) => { const t = (u * TEETH) % 1; return u >= 1 ? -TOOTH : -TOOTH + TOOTH * (t < 0.5 ? t * 2 : 2 - t * 2); };
  const lo = (u) => YB + u * W;                 // the diagonal
  const FLAT = 150, BEND = 30;
  g.add(sheet(TEETH * 16, FLAT + BEND, (u, v) => {
    const k = v * (FLAT + BEND), x = XS + u * W;
    if (k > FLAT) {                             // the turn under, along the diagonal
      const a = ((k - FLAT) / BEND) * Math.PI;
      return V(x, lo(u) + roll * (1 - Math.sin(a)), base + R + R * Math.cos(a));
    }
    const top = TOP + zig(u), y = top + (lo(u) + roll - top) * (k / FLAT);
    const lip = 0.07 * Math.exp(-(((y - lo(u) - 0.2) / 0.13) ** 2)) * smooth(0, 0.1, u) * smooth(0, 0.1, 1 - u);   // the rounded thickness of the fold catches the light
    const up = smooth(0, 0.9, y - lo(u) - roll) * smooth(0, 0.18, u + (y - YB) / 6);
    const bow = 0.5 * smooth(-1.6, 1.0, y) - 0.2 * smooth(1.1, 2.3, y) + 0.34 * smooth(1.9, TOP, y) ** 2 * (0.35 + 0.65 * u * u);
    return V(x, y, base + 2 * R + lip + lift * bow * up + 0.05 * (2 * u - 1) ** 2 * up);
  }, (u, v) => {
    const k = v * (FLAT + BEND), top = TOP + zig(u), y = top + (lo(u) + roll - top) * Math.min(1, k / FLAT);
    return [u, (y - YB) / (TOP - YB)];
  }, [front, back, edge]));
  g.add(sheet(40, 160, (u, v) => {
    const x0 = Math.max(XS + 0.012, XS + u * W - 0.32 * sat(u * 6)), x = x0 + (XE - x0) * v;
    const arch = lift * 0.2 * Math.sin(Math.PI * sat((x + 0.2) / (SX - 0.2)));
    const z = base - 0.015 + arch + 0.46 * smooth(SX - 1.7, SX - 0.65, x) - 0.78 * smooth(SX - 0.42, SX + 0.4, x);
    return V(x, YB + u * W, z);
  }, (u, v) => { const x0 = Math.max(XS + 0.012, XS + u * W - 0.32 * sat(u * 6)); return [(x0 + (XE - x0) * v - XS) / (XE - XS), u]; }, [back, front, edge]));
  return g;
}

// ---------- shapes ----------
function rounded(w, h, r) {            // a continuous-corner rectangle
  const x = w / 2, y = h / 2, a = r * 1.28, e = r * 0.28, p = new THREE.Shape();
  p.moveTo(-x + a, y); p.lineTo(x - a, y);
  p.bezierCurveTo(x - e, y, x, y - e, x, y - a); p.lineTo(x, -y + a);
  p.bezierCurveTo(x, -y + e, x - e, -y, x - a, -y); p.lineTo(-x + a, -y);
  p.bezierCurveTo(-x + e, -y, -x, -y + e, -x, -y + a); p.lineTo(-x, y - a);
  p.bezierCurveTo(-x, y - e, -x + e, y, -x + a, y);
  return p;
}
function stadium(w, h, P = THREE.Shape) {
  const r = w / 2, points = [];                 // no repeated points: they break the bevel
  for (const [cy, from] of [[h / 2 - r, 0], [r - h / 2, Math.PI]])
    for (let i = 0; i <= 64; i++) { const a = from + (i / 64) * Math.PI; points.push(new THREE.Vector2(r * Math.cos(a), cy + r * Math.sin(a))); }
  return new P(points);
}
// Extrusion whose outline stays the size asked for and whose front face sits at z = front.
function slab(shape, depth, bevel, front, mat) {
  const g = new THREE.ExtrudeGeometry(shape, { depth: Math.max(0.001, depth - 2 * bevel), bevelThickness: bevel, bevelSize: bevel, bevelOffset: -bevel, bevelSegments: 10, curveSegments: 64 });
  g.translate(0, 0, front - depth + bevel);
  const m = new THREE.Mesh(g, mat); m.castShadow = m.receiveShadow = true; return m;
}

// One sheet of paper: flat strip, rolled over a 45 degree crease, then lifted into its pose.
export function slot() {
  const g = new THREE.Group(), cy = YB + W / 2, OW = 1.8, OH = W + 1.08, IW = 0.78, IH = W + 0.42;
  const brushed = canvasTex(256, 768, (c, bw, bh) => {
    const ramp = c.createLinearGradient(0, 0, bw * 1.4, bh);
    [[0, '#fff6d6'], [0.2, '#ffdc8e'], [0.42, '#cf9c48'], [0.6, '#ffeab0'], [0.8, '#d9a655'], [1, '#a87c34']].forEach(([o, k]) => ramp.addColorStop(o, k));
    c.fillStyle = ramp; c.fillRect(0, 0, bw, bh);
    const r = rng(5); c.globalAlpha = 0.07;
    for (let i = 0; i < 700; i++) { c.fillStyle = r() < 0.5 ? '#000' : '#fff'; c.fillRect(0, r() * bh, bw, 1); }
  });
  brushed.repeat.set(1 / OW, 1 / OH); brushed.offset.set(0.5, 0.5);
  const brass = (extra = {}) => new THREE.MeshPhysicalMaterial({ color: 0xffffff, metalness: 1, roughness: 0.25, envMapIntensity: 2.3, ...extra });
  const shape = stadium(OW, OH); shape.holes.push(stadium(IW, IH, THREE.Path));
  g.add(slab(shape, 0.5, 0.15, 0.48, brass({ map: brushed })));
  // the inside of the drawer, seen through the opening
  g.add(slab(stadium(IW + 0.1, IH + 0.1), 0.06, 0.01, 0.05, new THREE.MeshBasicMaterial({ color: 0x0c0503 })));
  for (const dy of [-1, 1]) {
    const s = new THREE.Mesh(new THREE.SphereGeometry(0.135, 40, 20, 0, Math.PI * 2, 0, Math.PI / 2), brass({ color: 0xf3cc7e }));
    s.rotation.x = Math.PI / 2; s.scale.y = 0.6; s.position.set(0, dy * (OH + IH) / 4, 0.47); s.castShadow = true; g.add(s);
    const cut = new THREE.Mesh(new THREE.BoxGeometry(0.2, 0.038, 0.03), new THREE.MeshStandardMaterial({ color: 0x4a3414, roughness: 0.6 }));
    cut.position.set(0, s.position.y, 0.553); cut.rotation.z = dy > 0 ? 0.6 : -0.35; g.add(cut);
  }
  g.position.set(SX, cy, 0); return g;
}

// The drawer's label: an ink-red card in a thin brass holder.
function label() {
  const g = new THREE.Group(), w = 2.45, h = 1.5;
  const card = canvasTex(512, Math.round((512 * h) / w), (c, cw, ch) => {
    c.fillStyle = INK_RED; c.fillRect(0, 0, cw, ch);
    const r = rng(21); c.globalAlpha = 0.08; for (let i = 0; i < 5000; i++) { c.fillStyle = r() < 0.5 ? '#000' : '#fff'; c.fillRect(r() * cw, r() * ch, 1 + r() * 6, 1.2); }
    c.globalAlpha = 1; c.fillStyle = '#FFF6E4';
    for (const [y, bw, bh] of [[0.3, 0.62, 0.17], [0.59, 0.4, 0.11]]) { c.beginPath(); c.roundRect(cw * (1 - bw) / 2, ch * y, cw * bw, ch * bh, ch * bh / 2); c.fill(); }
  });
  const face = new THREE.Mesh(new THREE.PlaneGeometry(w, h), new THREE.MeshPhysicalMaterial({ map: card, roughness: 0.7, emissive: 0xffffff, emissiveMap: card, emissiveIntensity: 0.08 }));
  face.position.z = 0.07; face.receiveShadow = true; g.add(face);
  const frame = rounded(w + 0.34, h + 0.34, 0.2), hole = rounded(w - 0.12, h - 0.12, 0.09);
  frame.holes.push(new THREE.Path(hole.getPoints(32).reverse()));
  g.add(slab(frame, 0.2, 0.07, 0.2, new THREE.MeshPhysicalMaterial({ color: 0xe9bd6c, metalness: 1, roughness: 0.27, envMapIntensity: 2.3 })));
  return g;
}

// ---------- the icon ----------
// shape: 'mac' (the drawer front fills Apple's 824 px rounded square), 'win' (squarer, fuller),
// 'bleed' (the board runs off the canvas, for a system that cuts its own mask).
export function fold({ shape = 'mac', lift = 1, open = [-3.28, -1.3, 0.26, 3.14], tag = [1.9, 1.72] } = {}) {
  const root = new THREE.Group();
  const map = wood(); map.wrapS = map.wrapT = THREE.RepeatWrapping; map.repeat.set(1 / 11.5, 1 / 11.5); map.offset.set(0.5, 0.5);
  const face = new THREE.MeshPhysicalMaterial({ map, bumpMap: map, bumpScale: 0.2, roughness: 0.48, clearcoat: 0.38, clearcoatRoughness: 0.26 });
  const deep = face.clone(); deep.color.set(0xb08a6a);    // the board behind, in the shade of the drawer front
  // the opening in the drawer front, with the dark inside of the drawer behind it
  const [x0, y0, x1, y1] = open, cx = (x0 + x1) / 2, cy = (y0 + y1) / 2;
  const hole = new THREE.Path(rounded(x1 - x0, y1 - y0, 0.7).getPoints(48).map((p) => p.add(new THREE.Vector2(cx, cy))).reverse());
  const board = (w, h, r, y, front, depth, bevel, mat, holed) => {
    const shape = rounded(w, h, r);
    if (holed) shape.holes.push(new THREE.Path(hole.getPoints().map((p) => new THREE.Vector2(p.x, p.y - y))));
    const m = slab(shape, depth, bevel, front, mat); m.position.y = y; root.add(m);
    const at = m.geometry.attributes.position, uv = m.geometry.attributes.uv;    // grain runs straight over the bevels too
    for (let i = 0; i < at.count; i++) uv.setXY(i, at.getX(i) + 0.3 * at.getZ(i), at.getY(i) + y + 0.6 * at.getZ(i));
  };
  // the mac board runs a little past Apple's rounded square: build.mjs cuts it to that exact outline
  if (shape === 'mac') { board(9.1, 8.6, 1.42, 0.3, -0.85, 0.9, 0.2, deep); board(7.72, 7.3, 1.6, 0.05, 0, 0.9, 0.2, face, true); }
  else if (shape === 'win') { board(9.5, 9.1, 0.62, 0.2, -0.85, 0.9, 0.2, deep); board(8.9, 8.5, 0.46, 0.21, 0, 0.9, 0.22, face, true); }
  else { board(14, 14, 0.5, 0, -0.85, 1, 0.2, deep); board(9.2, 9.2, 1.9, 0, 0, 0.9, 0.22, face, true); }
  const inside = canvasTex(64, 256, (g, w, h) => { const ramp = g.createLinearGradient(0, 0, 0, h); [[0, '#120905'], [0.6, '#24140a'], [1, '#3d2412']].forEach(([o, c]) => ramp.addColorStop(o, c)); g.fillStyle = ramp; g.fillRect(0, 0, w, h); });
  const floor = new THREE.Mesh(new THREE.PlaneGeometry(x1 - x0 + 0.1, y1 - y0 + 0.1), new THREE.MeshStandardMaterial({ map: inside, roughness: 0.9, envMapIntensity: 0.3 }));
  floor.position.set(cx, cy, -0.82); floor.receiveShadow = true; root.add(floor);
  const art = new THREE.Group(); art.add(receipt({ lift }), slot()); root.add(art);
  const card = label(); card.position.set(tag[0], tag[1], 0); root.add(card);
  if (shape !== 'mac') { const s = shape === 'win' ? 1.1 : 1.02; const all = new THREE.Group(); all.add(art, card, floor); root.add(all); }
  return root;
}

// ---------- light and camera ----------
function roomLight(renderer) {
  const s = new THREE.Scene();
  // the room: dim warm floor, brighter ceiling
  const sphere = new THREE.SphereGeometry(50, 48, 32), col = [], p = sphere.attributes.position;
  const low = new THREE.Color('#2a1b12'), mid = new THREE.Color('#7a5c40'), high = new THREE.Color('#d8c3a2');
  for (let i = 0; i < p.count; i++) { const t = (p.getY(i) / 50 + 1) / 2; const c = t < 0.5 ? low.clone().lerp(mid, t * 2) : mid.clone().lerp(high, (t - 0.5) * 2); col.push(c.r, c.g, c.b); }
  sphere.setAttribute('color', new THREE.Float32BufferAttribute(col, 3));
  s.add(new THREE.Mesh(sphere, new THREE.MeshBasicMaterial({ vertexColors: true, side: THREE.BackSide })));
  const panel = (w, h, c, k, at) => { const m = new THREE.Mesh(new THREE.PlaneGeometry(w, h), new THREE.MeshBasicMaterial({ color: new THREE.Color(c).multiplyScalar(k), side: THREE.DoubleSide })); m.position.set(...at); m.lookAt(0, 0, 0); s.add(m); };
  panel(26, 16, '#ffdcae', 4.0, [-18, 24, 20]);   // the window
  panel(3, 36, '#ffe6c2', 2.6, [-17, 4, 28]);
  panel(3, 36, '#fff4e0', 1.6, [9, 8, 30]);
  panel(7, 30, '#ffcf96', 2.2, [30, 2, 8]);
  return new THREE.PMREMGenerator(renderer).fromScene(s, 0.01).texture;
}

export const LOOK = { cam: [-4.5, -14], sun: [-0.66, 0.62, 0.47] };

// Renders by adding up many frames: each moves the sun a little (soft shadows that tighten
// at contact), picks a new sky direction (shading in the creases) and shifts the pixel grid.
export function makeRenderer() {
  const renderer = new THREE.WebGLRenderer({ antialias: false, alpha: true, preserveDrawingBuffer: true });
  renderer.shadowMap.enabled = true; renderer.shadowMap.type = THREE.PCFShadowMap;
  renderer.toneMapping = THREE.NeutralToneMapping; renderer.toneMappingExposure = 1.13;
  const env = roomLight(renderer);
  return (object, size, { samples = 128, spin = 0, tilt = 0, span = 10.24, cam: eye = LOOK.cam, sun: from = LOOK.sun } = {}) => {
    renderer.setSize(size, size, false);
    const scene = new THREE.Scene(); scene.environment = env; scene.environmentIntensity = 0.55;
    const turn = new THREE.Group(); turn.rotation.set(tilt, spin, 0, 'XYZ'); turn.add(object); scene.add(turn);
    // a long lens held low and to the left, shifted so the face of the drawer stays square to us
    const fov = 14, dist = span / 2 / Math.tan(THREE.MathUtils.degToRad(fov / 2));
    const cam = new THREE.PerspectiveCamera(fov, 1, dist - 20, dist + 20); cam.position.set(eye[0], eye[1], dist);
    const sun = new THREE.DirectionalLight(0xffe4c2, 2.4), sky = new THREE.DirectionalLight(0xe8e6e6, 0.75);
    for (const l of [sun, sky]) {
      l.castShadow = true; l.shadow.mapSize.set(2048, 2048); l.shadow.radius = 1.5;
      Object.assign(l.shadow.camera, { left: -8, right: 8, top: 8, bottom: -8, near: 1, far: 60 });
      l.shadow.bias = -0.0003; l.shadow.normalBias = 0.01; scene.add(l);
    }
    // the thin light from behind that keeps the edge visible on a dark Dock
    const rim = new THREE.DirectionalLight(0xffdfb8, 3.2); rim.position.set(0.55, 0.8, -0.22); scene.add(rim);
    const rim2 = new THREE.DirectionalLight(0xffd2a0, 1.4); rim2.position.set(-0.9, 0.1, -0.25); scene.add(rim2);
    const gl = renderer.getContext(), buf = new Uint8Array(size * size * 4), sum = new Float32Array(size * size * 4);
    const r = rng(12345), halton = (i, b) => { let f = 1, v = 0; while (i > 0) { f /= b; v += f * (i % b); i = Math.floor(i / b); } return v; };
    const ppu = size / span;
    for (let i = 1; i <= samples; i++) {
      const a = r() * Math.PI * 2, q = Math.sqrt(r()) * 0.17;
      sun.position.set(from[0] + q * Math.cos(a), from[1] + q * Math.sin(a), from[2]).normalize().multiplyScalar(30);
      const z = Math.sqrt(halton(i, 5) * 0.92 + 0.08), h = Math.sqrt(1 - z * z), p = halton(i, 7) * Math.PI * 2;
      sky.position.set(h * Math.cos(p), h * Math.sin(p), z).multiplyScalar(30);
      cam.setViewOffset(size, size, -eye[0] * ppu + halton(i, 2) - 0.5, eye[1] * ppu + halton(i, 3) - 0.5, size, size);
      renderer.render(scene, cam);
      gl.readPixels(0, 0, size, size, gl.RGBA, gl.UNSIGNED_BYTE, buf);
      for (let k = 0; k < buf.length; k++) sum[k] += buf[k];
    }
    const out = document.createElement('canvas'); out.width = out.height = size;
    const img = out.getContext('2d').createImageData(size, size);
    for (let y = 0; y < size; y++) for (let x = 0; x < size; x++) {
      const s = ((size - 1 - y) * size + x) * 4, d = (y * size + x) * 4, al = sum[s + 3] / samples;
      for (let c = 0; c < 3; c++) img.data[d + c] = al ? Math.min(255, (sum[s + c] / samples) * 255 / al + (r() - 0.5)) : 0;
      img.data[d + 3] = al;
    }
    out.getContext('2d').putImageData(img, 0, 0);
    turn.remove(object);
    return out.toDataURL('image/png');
  };
}
