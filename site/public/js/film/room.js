/* The corner of the room: wall, window and blind, desk, six-drawer cabinet, lamp, mug, stamp. */
import * as THREE from '../../vendor/three/three.module.js';
import { shared, surface, NOISE } from './light.js';
import { drawerFace } from './art.js';

export const SHELVES = ['Receipts', 'Warranties', 'Bills', 'IDs', 'Medical', 'Important'];
export const PIGMENT = ['#855814', '#A4472F', '#2F5D73', '#6B4A6E', '#3B6B54', '#8A3A45'];

/* a box with softened edges, so light catches on them */
export function box(w, h, d, r = 0.02) {
  const g = new THREE.BoxGeometry(w, h, d, 4, 4, 4);
  const p = g.attributes.position, n = g.attributes.normal, v = new THREE.Vector3(), c = new THREE.Vector3();
  for (let i = 0; i < p.count; i++) {
    v.fromBufferAttribute(p, i);
    /* pull the two inner rows out to the rounding lines, then round what lies beyond them */
    for (const [k, size] of [['x', w], ['y', h], ['z', d]]) {
      const half = size / 2, a = Math.abs(v[k]);
      if (a < half - 1e-6 && a > half * 0.25) v[k] = Math.sign(v[k]) * (half - r);
    }
    c.set(THREE.MathUtils.clamp(v.x, -w / 2 + r, w / 2 - r), THREE.MathUtils.clamp(v.y, -h / 2 + r, h / 2 - r), THREE.MathUtils.clamp(v.z, -d / 2 + r, d / 2 - r));
    v.sub(c);
    if (v.lengthSq() > 1e-9) { v.normalize(); n.setXYZ(i, v.x, v.y, v.z); v.multiplyScalar(r).add(c); } else v.add(c);
    p.setXYZ(i, v.x, v.y, v.z);
  }
  return g;
}

export function canvasTexture(c) {
  const t = new THREE.CanvasTexture(c);
  t.anisotropy = 8;
  t.colorSpace = THREE.NoColorSpace; // the shaders work in the colours as drawn
  return t;
}

export function room(scene, dark) {
  const add = (geo, mat, x = 0, y = 0, z = 0, parent = scene) => {
    const m = new THREE.Mesh(geo, mat);
    m.position.set(x, y, z);
    parent.add(m);
    return m;
  };
  const C = dark
    ? { wall: '#8A8070', desk: '#6A4528', kraft: '#8E7752', paper: '#E9E2D2', ink: '#1F1C18', frame: '#7A7062', metal: '#8C7446', mug: '#3B6B54' }
    : { wall: '#D9BE98', desk: '#8E6038', kraft: '#C9AD7A', paper: '#FDFBF7', ink: '#1F1C18', frame: '#EFE3CC', metal: '#A5824A', mug: '#2F5D73' };

  /* walls: the back one, and the right one with its window */
  const wall = surface({ color: C.wall, kind: 2, shadow: 2 });
  /* what stands behind everything: each of these runs far past any window shape, so nothing bare can show */
  const ground = [add(new THREE.PlaneGeometry(33.5, 30), wall, -13.25, 9, -1.75)];
  const side = surface({ color: C.wall, kind: 2 });
  const sidePart = (w, h, z, y) => { const m = add(new THREE.PlaneGeometry(w, h), side, 3.45, y, z); m.rotation.y = -Math.PI / 2; ground.push(m); };
  sidePart(0.3, 30, -1.6, 9);
  sidePart(28.8, 30, 15.6, 9);
  sidePart(2.65, 0.9, -0.125, 0.1);
  sidePart(2.65, 20, -0.125, 14);

  /* outside: an evening (or night) sky, and the blind in front of it */
  const sky = new THREE.ShaderMaterial({
    uniforms: { uNight: shared.uNight },
    vertexShader: 'varying vec2 vUv; void main(){ vUv = uv; gl_Position = projectionMatrix * modelViewMatrix * vec4(position,1.); }',
    fragmentShader: `${NOISE} varying vec2 vUv; uniform float uNight;
      void main(){
        vec3 day = mix(vec3(1.5,.72,.30), vec3(1.25,1.05,.78), vUv.y);
        vec3 night = mix(vec3(.05,.07,.12), vec3(.02,.03,.07), vUv.y);
        float roofs = step(vUv.y, .22 + .12*step(.5, noise(vec2(vUv.x*7., 1.))) + .06*noise(vec2(vUv.x*23.,2.)));
        day = mix(day, vec3(.55,.24,.14), roofs*.7);
        night = mix(night, vec3(.012,.014,.022), roofs) + vec3(.9,.6,.25) * roofs * step(.965, noise(vUv*vec2(60.,90.)));
        gl_FragColor = vec4(mix(day, night, uNight), 1.);
      }`
  });
  const pane = add(new THREE.PlaneGeometry(3.2, 4), sky, 3.7, 2.3, -0.125);
  pane.rotation.y = -Math.PI / 2;
  ground.push(pane);
  /* the sides of the window's recess, so a view along the wall cannot slip past the sky */
  for (const [z, turn] of [[-1.45, 0], [1.2, Math.PI]]) {
    const jamb = add(new THREE.PlaneGeometry(0.26, 3.45), side, 3.575, 2.275, z);
    jamb.rotation.y = turn;
    ground.push(jamb);
  }
  for (const [y, turn] of [[4.0, Math.PI / 2], [0.55, -Math.PI / 2]]) {
    const ledge = add(new THREE.PlaneGeometry(0.26, 2.65), side, 3.575, y, -0.125);
    ledge.rotation.set(turn, 0, 0);
    ground.push(ledge);
  }
  const slatMat = surface({ color: dark ? '#4A453D' : '#E7D4B0' });
  for (let i = 0; i < 18; i++) {
    const s = add(box(0.11, 0.014, 2.65, 0.005), slatMat, 3.49, 0.6 + i * 0.19, -0.125);
    s.rotation.z = 0.5;
  }
  const frame = surface({ color: C.frame });
  for (const [h, d, y, z] of [[0.09, 2.85, 0.53, -0.125], [0.09, 2.85, 4.02, -0.125], [3.55, 0.09, 2.28, -1.46], [3.55, 0.09, 2.28, 1.21], [3.45, 0.05, 2.28, -0.125]])
    add(box(0.1, h, d, 0.012), frame, 3.39, y, z);
  add(box(0.3, 0.06, 2.95, 0.015), frame, 3.33, 0.5, -0.125);

  /* desk */
  const wood = surface({ color: C.desk, kind: 1, shadow: 1 });
  ground.push(add(box(33.8, 0.16, 31.8, 0.035), wood, -13.1, -0.08, 14.1));

  /* cabinet and its six drawers */
  const body = surface({ color: C.desk, kind: 1 });
  const cabinet = new THREE.Group();
  scene.add(cabinet);
  const inside = surface({ color: dark ? '#4A3A28' : '#8C6B45' });
  const brass = surface({ color: C.metal, gloss: 1.6, wear: .4 });
  const drawers = SHELVES.map((name, i) => {
    const g = new THREE.Group();
    cabinet.add(g);
    const kraft = surface({ color: C.kraft, kind: 2 });
    const W = 0.8, H = 0.58, D = 0.72;
    add(box(W, 0.03, D, 0.008), inside, 0, -H / 2 + 0.015, 0, g);
    for (const x of [-W / 2 + 0.015, W / 2 - 0.015]) add(box(0.03, H * 0.72, D, 0.008), kraft, x, -H * 0.14, 0, g);
    add(box(W, H * 0.72, 0.03, 0.008), inside, 0, -H * 0.14, -D / 2, g);
    add(box(W + 0.02, H, 0.055, 0.02), kraft, 0, 0, D / 2, g);
    const face = add(new THREE.PlaneGeometry(W - 0.05, (W - 0.05) * 340 / 512), surface({ map: canvasTexture(drawerFace(name, PIGMENT[i], C.paper, C.ink, C.kraft)), kind: 3 }), 0, 0.004, D / 2 + 0.029, g);
    face.scale.y = Math.min(1, (H - 0.03) / ((W - 0.05) * 340 / 512));
    const handle = add(new THREE.TorusGeometry(0.085, 0.016, 8, 24, Math.PI), brass, 0, -0.08, D / 2 + 0.04, g);
    handle.rotation.z = Math.PI;
    /* the cavity behind, so a shut drawer leaves no gap */
    return { group: g, W, H, D, home: new THREE.Vector3(), open: 0, name, kraft };
  });
  const shell = [];
  function arrange(rows) {
    shell.splice(0).forEach(m => { cabinet.remove(m); m.geometry.dispose(); });
    const cols = 6 / rows, W = 0.84, H = 0.62;
    drawers.forEach((d, i) => {
      const row = Math.floor(i / cols), col = i % cols, up = rows - 1 - row;
      /* upper rows step back, so an open drawer is never hidden by the one above */
      d.home.set((col - (cols - 1) / 2) * W, 0.37 + up * H, -1.33 + row * 0.58 + (rows - 1) * 0.0);
      d.group.position.copy(d.home);
    });
    for (let row = 0; row < rows; row++) {
      const up = rows - 1 - row, z = -1.33 + row * 0.58, w = cols * W + 0.12;
      const part = (geo, x, y, pz) => shell.push(add(geo, body, x, y, pz, cabinet));
      part(box(w, 0.06, 0.74, 0.015), 0, 0.37 + up * H + 0.32, z - 0.02);
      part(box(w, 0.05, 0.74, 0.012), 0, 0.37 + up * H - 0.32, z - 0.02);
      part(box(w - 0.04, 0.62, 0.03, 0.006), 0, 0.37 + up * H, z - 0.385);
      for (let k = 0; k <= cols; k++) part(box(0.045, 0.62, 0.74, 0.012), (k - cols / 2) * W, 0.37 + up * H, z - 0.02);
    }
  }

  /* things on the desk */
  const lamp = new THREE.Group();
  scene.add(lamp);
  const lampMetal = surface({ color: dark ? '#35554A' : '#3B6B54', gloss: 1, wear: .6 });
  const base = new THREE.Mesh(new THREE.LatheGeometry([[0, 0], [.29, 0], [.295, .03], [.27, .055], [.2, .07], [.08, .085], [.055, .12], [0, .125]].map(([x, y]) => new THREE.Vector2(x, y)), 48), lampMetal);
  base.position.set(-2.98, 0, -0.82);
  lamp.add(base);
  for (const [x, y, z] of [[-3.2, 1.25, -0.9], [-2.5, 2.15, -0.62]]) add(new THREE.SphereGeometry(0.05, 16, 12), brass, x, y, z, lamp);
  add(new THREE.CylinderGeometry(0.018, 0.018, 0.12, 10), brass, -3.2, 1.25, -0.9, lamp).rotation.x = Math.PI / 2;
  const limb = (a, b) => {
    const dir = b.clone().sub(a), m = add(new THREE.CylinderGeometry(0.022, 0.022, dir.length(), 10), brass, 0, 0, 0, lamp);
    m.position.copy(a).addScaledVector(dir, 0.5);
    m.quaternion.setFromUnitVectors(new THREE.Vector3(0, 1, 0), dir.normalize());
  };
  limb(new THREE.Vector3(-2.98, 0.05, -0.82), new THREE.Vector3(-3.2, 1.25, -0.9));
  limb(new THREE.Vector3(-3.2, 1.25, -0.9), new THREE.Vector3(-2.5, 2.15, -0.62));
  const skin = surface({ color: dark ? '#4F7D6A' : '#3B6B54', gloss: 1, wear: .5 }), lining = surface({ color: dark ? '#F2D9A8' : '#E7DCC4', side: THREE.BackSide });
  if (dark) { skin.uniforms.uGlow.value = 0.16; lining.uniforms.uGlow.value = 0.85; }
  const cone = new THREE.LatheGeometry([[.345, -.2], [.362, -.18], [.34, -.17], [.3, -.09], [.235, .02], [.16, .11], [.12, .18]].map(([x, y]) => new THREE.Vector2(x, y)), 48);
  for (const mat of [skin, lining]) add(cone, mat, -2.34, 2.06, -0.56, lamp).rotation.set(-0.25, 0, 0.68);
  const cap = add(new THREE.SphereGeometry(0.125, 24, 8, 0, Math.PI * 2, 0, Math.PI / 2), skin, -2.45, 2.19, -0.605, lamp);
  cap.rotation.set(-0.25, 0, 0.68);
  const bulb = add(new THREE.SphereGeometry(0.075, 16, 12), new THREE.MeshBasicMaterial({ color: dark ? new THREE.Color(1.6, 1.25, .8) : new THREE.Color(0.75, 0.68, 0.55) }), -2.29, 2.0, -0.55, lamp);

  const ceramic = surface({ color: C.mug, gloss: 1, wear: .5, side: THREE.DoubleSide });
  const mug = new THREE.Group();
  scene.add(mug);
  const lathe = (pts, mat, seg = 40) => new THREE.Mesh(new THREE.LatheGeometry(pts.map(([x, y]) => new THREE.Vector2(x, y)), seg), mat);
  mug.add(lathe([[0, .012], [.112, .012], [.118, 0], [.134, 0], [.142, .03], [.157, .07], [.162, .2], [.158, .31], [.163, .345], [.156, .356], [.146, .346], [.144, .3], [.14, .1], [0, .08]], ceramic));
  add(new THREE.CircleGeometry(0.144, 40), surface({ color: '#2E1B10', gloss: 1.4 }), 0, 0.29, 0, mug).rotation.x = -Math.PI / 2;
  add(new THREE.TorusGeometry(0.084, 0.024, 12, 28, Math.PI * 1.2), ceramic, 0.175, 0.19, 0, mug).rotation.z = -Math.PI * .6;
  /* a pale glaze drip under the lip */
  add(new THREE.TorusGeometry(0.1605, 0.004, 8, 48), surface({ color: '#D9CBA8', gloss: 1 }), 0, 0.305, 0, mug).rotation.x = Math.PI / 2;
  mug.position.set(2.75, 0, -0.35);

  const pencil = new THREE.Group();
  scene.add(pencil);
  add(new THREE.CylinderGeometry(0.022, 0.022, 0.9, 6), surface({ color: '#C08A2E' }), 0, 0, 0, pencil);
  add(new THREE.ConeGeometry(0.022, 0.09, 6), surface({ color: '#D8B98A' }), 0, 0.495, 0, pencil);
  add(new THREE.CylinderGeometry(0.023, 0.023, 0.07, 12), surface({ color: '#A4472F' }), 0, -0.485, 0, pencil);
  pencil.rotation.set(0, 0, Math.PI / 2 - 0.5);
  pencil.rotation.order = 'YXZ';
  pencil.rotation.set(Math.PI / 2, 0.9, 0);
  pencil.position.set(-2.35, 0.022, 0.75);

  const pad = add(box(0.62, 0.05, 0.4, 0.015), surface({ color: '#5A2A24' }), 2.35, 0.025, 0.72);
  pad.rotation.y = -0.3;

  return { drawers, arrange, lamp, mug, pencil, pad, ground };
}

/* the rubber stamp: a turned wooden handle, a brass ferrule, red rubber that has seen ink */
export function stampTool() {
  const g = new THREE.Group();
  const wood = surface({ color: '#7E4526', gloss: .8, wear: .8 }), brass = surface({ color: '#B59050', gloss: 1.8, wear: .5 });
  const lathe = (pts, mat) => g.add(new THREE.Mesh(new THREE.LatheGeometry(pts.map(([x, y]) => new THREE.Vector2(x, y)), 40), mat));
  lathe([[0, .15], [.092, .155], [.098, .175], [.062, .2], [.05, .27], [.056, .33], [.088, .39], [.118, .45], [.128, .5], [.116, .55], [.084, .59], [.04, .612], [0, .616]], wood);
  lathe([[0, .12], [.128, .12], [.132, .132], [.118, .14], [.126, .15], [.112, .16], [.1, .178], [0, .18]], brass);
  const block = new THREE.Mesh(box(0.56, 0.095, 0.24, 0.028), wood);
  block.position.y = 0.076;
  const plate = new THREE.Mesh(box(0.54, 0.014, 0.225, 0.004), surface({ color: '#2B1D14' }));
  plate.position.y = 0.033;
  const rubber = new THREE.Mesh(box(0.52, 0.028, 0.21, 0.008), surface({ color: '#8E2F22', wear: 1 }));
  rubber.position.y = 0.012;
  g.add(block, plate, rubber);
  return g;
}
