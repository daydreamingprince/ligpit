/* Textures drawn in code. The paper faces are the page's own invented SVG papers, painted onto a canvas. */
const num = (e, n, d = 0) => (e.hasAttribute(n) ? parseFloat(e.getAttribute(n)) : d);

function paint(g, node) {
  for (const e of node.children) {
    const tag = e.tagName.toLowerCase();
    g.save();
    const tf = e.getAttribute('transform');
    if (tf) for (const [, op, args] of tf.matchAll(/(translate|rotate)\(([^)]*)\)/g)) {
      const a = args.split(/[ ,]+/).map(Number);
      if (op === 'translate') g.translate(a[0], a[1] || 0); else g.rotate(a[0] * Math.PI / 180);
    }
    g.globalAlpha *= num(e, 'opacity', 1);
    const fill = e.getAttribute('fill') ?? (tag === 'g' ? null : '#000');
    const stroke = e.getAttribute('stroke');
    g.lineWidth = num(e, 'stroke-width', 1);
    g.lineCap = e.getAttribute('stroke-linecap') || 'butt';
    g.setLineDash((e.getAttribute('stroke-dasharray') || '').split(/[ ,]+/).filter(Boolean).map(Number));
    const both = path => {
      if (fill && fill !== 'none') { g.fillStyle = fill; g.fill(path); }
      if (stroke && stroke !== 'none') { g.strokeStyle = stroke === 'currentColor' ? '#6E665B' : stroke; g.stroke(path); }
    };
    if (tag === 'g') paint(g, e);
    else if (tag === 'rect') {
      if (!e.classList.contains('hl')) {
        const p = new Path2D();
        p.roundRect(num(e, 'x'), num(e, 'y'), num(e, 'width'), num(e, 'height'), num(e, 'rx'));
        both(p);
      }
    } else if (tag === 'path') both(new Path2D(e.getAttribute('d')));
    else if (tag === 'circle') { const p = new Path2D(); p.arc(num(e, 'cx'), num(e, 'cy'), num(e, 'r'), 0, Math.PI * 2); both(p); }
    else if (tag === 'text') {
      const mono = (e.getAttribute('font-family') || '').includes('Mono');
      g.font = `${e.getAttribute('font-weight') || 400} ${num(e, 'font-size', 12)}px "IBM Plex ${mono ? 'Mono' : 'Sans'}"`;
      g.textAlign = { middle: 'center', end: 'right' }[e.getAttribute('text-anchor')] || 'left';
      g.letterSpacing = `${num(e, 'letter-spacing')}px`;
      g.fillStyle = fill;
      g.fillText(e.textContent.replace(/\s+/g, ' '), num(e, 'x'), num(e, 'y'));
    }
    g.restore();
  }
}

export function canvas(w, h) {
  const c = document.createElement('canvas');
  c.width = w;
  c.height = h;
  return [c, c.getContext('2d')];
}

/* draw one SVG (or <symbol>) into a box, keeping its shape */
export function place(g, svg, x, y, w, h) {
  const [, , vw, vh] = svg.getAttribute('viewBox').split(/\s+/).map(Number);
  const k = Math.min(w / vw, h / vh);
  g.save();
  g.translate(x, y);
  g.scale(k, k);
  paint(g, svg);
  g.restore();
  return [vw * k, vh * k, vw / vh];
}

/* What is left off a design so that the ink has bare paper to land on. */
const drop = (svg, test) => [...svg.children].forEach(e => { if (test(e)) e.remove(); });
const after = y => svg => { /* everything under the rule that starts at this height */
  const rule = [...svg.querySelectorAll('path')].find(p => p.getAttribute('d').startsWith(`M38 ${y}`));
  while (rule?.nextElementSibling) rule.nextElementSibling.remove();
};
const bars = (from) => svg => drop(svg, e => num(e, 'y') >= from);
const redraw = (start, d) => svg => svg.querySelector(`path[d^="${start}"]`).setAttribute('d', d);

/* each design: where to find it, how wide it is on the desk, the drawer it belongs in (0 to 5), and
   where the ink goes: the middle (from the left, from the top) and width, as shares of the page */
export const DESIGNS = [
  { from: '.stage .paper[data-id="w"] > svg', width: 0.54, drawer: 1, ink: [.5, .845, .56], trim: svg => { after(388)(svg); drop(svg, e => e.getAttribute('x') === '14'); } }, // one frame line, not two
  { from: '.stage .paper[data-id="r"] > svg', width: 0.25, drawer: 0, ink: [.5, .875, .72], trim: bars(470) },
  { from: '.stage .paper[data-id="b"] > svg', width: 0.52, drawer: 2, ink: [.5, .912, .44], trim: bars(510) },
  { from: '.stage .paper[data-id="i"] > svg', width: 0.40, drawer: 3, ink: [.62, .85, .4], trim: svg => drop(svg, e => num(e, 'y') === 246) },
  { from: 'template[data-id="m"]', width: 0.50, drawer: 4, ink: [.37, .685, .46] },
  { from: 'template[data-id="l"]', width: 0.55, drawer: 5, ink: [.7, .845, .46] },
  { from: '#check-paper svg', width: 0.24, drawer: 0, ink: [.5, .855, .7], trim: bars(385) },
  { from: '#s-env', width: 0.55, drawer: 5, ink: [.36, .775, .52] },
  { from: '#s-env', width: 0.46, drawer: 2, ink: [.36, .775, .52] },
  { from: '#s-ticket', width: 0.38, drawer: 3, ink: [.62, .65, .54], trim: redraw('M50 20', 'M50 14h70') },
  { from: '#s-note', width: 0.26, drawer: 4, ink: [.42, .77, .64], trim: redraw('M14 24', 'M14 24c14-6 22 6 38 0M14 42c20-5 30 4 52-1') },
  { from: '#s-stub', width: 0.24, drawer: 1, ink: [.5, .77, .72], trim: svg => drop(svg, e => e.getAttribute('d')?.startsWith('M14 90')) }
];

/* as the sheet measures it: centre (up from the bottom) and size; the stamp is 2.5 times as wide as tall */
export const inkAt = ([x, y, w], aspect) => [x, 1 - y, w, w * aspect / 2.5];

export function atlas() {
  const COLS = 4, ROWS = 3, S = 2048, cw = S / COLS, ch = S / ROWS;
  const [c, g] = canvas(S, S);
  const cells = DESIGNS.map((d, i) => {
    const found = document.querySelector(d.from);
    const svg = (found.tagName === 'TEMPLATE' ? found.content.querySelector('svg') : found).cloneNode(true);
    d.trim?.(svg);
    const x = (i % COLS) * cw + 6, y = Math.floor(i / COLS) * ch + 6;
    const [w, h, aspect] = place(g, svg, x, y, cw - 12, ch - 12);
    return { uv: [x / S, 1 - (y + h) / S, w / S, h / S], w: d.width, h: d.width / aspect, drawer: d.drawer, ink: inkAt(d.ink, aspect) };
  });
  return { canvas: c, cells };
}

export function heroPage() {
  const svg = document.querySelector(DESIGNS[0].from).cloneNode(true);
  DESIGNS[0].trim(svg); // the signature and the shop's mark are left off: the stamp lands on bare paper
  const [c, g] = canvas(1100, 1500);
  place(g, svg, 0, 0, 1100, 1500);
  return c;
}

/* the drawers' names as stamps, one under another, each in its drawer's colour */
export function stampInks(words, colors) {
  const [c, g] = canvas(640, 256 * words.length);
  words.forEach((word, i) => g.drawImage(stampInk(word, colors[i]), 0, 256 * i));
  return c;
}

function stampInk(word, color) {
  const [c, g] = canvas(640, 256);
  g.strokeStyle = g.fillStyle = color;
  g.lineWidth = 9; g.beginPath(); g.roundRect(14, 14, 612, 228, 30); g.stroke();
  g.lineWidth = 5; g.beginPath(); g.roundRect(34, 34, 572, 188, 18); g.stroke();
  g.textAlign = 'center';
  g.letterSpacing = '6px';
  let size = 86;
  const name = word === 'IDs' ? word : word.toUpperCase();
  do g.font = `600 ${size--}px "IBM Plex Sans"`; while (g.measureText(name).width > 520);
  g.fillText(name, 323, 138);
  g.font = '600 39px "IBM Plex Mono"'; g.letterSpacing = '1px';
  g.fillText('filed 22 Dec 2026', 320, 192);
  /* uneven ink: a rubber stamp never prints evenly */
  g.globalCompositeOperation = 'destination-out';
  let seed = 7;
  const r = () => (seed = (seed * 16807) % 2147483647) / 2147483647;
  for (let i = 0; i < 2600; i++) {
    const alpha = 0.25 + r() * 0.6, x = r() * 640, y = r() * 256, dot = r() * r() * 3.4;
    g.globalAlpha = y > 158 && y < 202 && x > 90 && x < 550 ? alpha * .35 : alpha; // the date stays readable
    g.beginPath(); g.arc(x, y, dot, 0, 7); g.fill();
  }
  return c;
}

export function drawerFace(name, color, paper, ink, kraft) {
  const [c, g] = canvas(512, 340);
  g.fillStyle = kraft; g.fillRect(0, 0, 512, 340);
  let seed = 11 + name.length;
  const r = () => (seed = (seed * 16807) % 2147483647) / 2147483647;
  for (let i = 0; i < 2400; i++) {
    g.fillStyle = r() > 0.5 ? 'rgba(90,60,25,.10)' : 'rgba(255,250,235,.12)';
    g.fillRect(r() * 512, r() * 340, 1 + r() * 9, 1);
  }
  /* the drawer's colour along its top, and a large card with its name */
  g.fillStyle = color; g.fillRect(0, 0, 512, 40);
  g.fillStyle = paper; g.beginPath(); g.roundRect(34, 62, 444, 122, 12); g.fill();
  g.fillStyle = color; g.fillRect(34, 62, 30, 122);
  g.fillStyle = ink; g.textAlign = 'center';
  g.font = '600 68px "IBM Plex Sans"';
  g.fillText(name, 271, 147, 390);
  return c;
}
