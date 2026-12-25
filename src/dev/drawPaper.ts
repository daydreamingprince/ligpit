// Draws the invented papers on a canvas, standing in for get_page_image.
import type { Art, FakePaper } from './papers';

const INK = '#231F1A';
const MUTE = '#5C554A';
const SANS = '"IBM Plex Sans", sans-serif';
const MONO = '"IBM Plex Mono", monospace';

const SIZE: Record<Art, [number, number]> = {
  warranty: [440, 600], receipt: [300, 600], bill: [440, 600], idcard: [460, 290], medical: [440, 600],
  letter: [440, 600], photo: [420, 560], crumpled: [320, 560], locked: [440, 600],
  longReceipt: [300, 1500],
};

type Ctx = CanvasRenderingContext2D;

function text(c: Ctx, x: number, y: number, value: string, size = 13, o: { mono?: boolean; fill?: string; weight?: number; align?: CanvasTextAlign } = {}) {
  c.font = `${o.weight ?? 400} ${size}px ${o.mono ? MONO : SANS}`;
  c.fillStyle = o.fill ?? INK;
  c.textAlign = o.align ?? 'left';
  c.fillText(value, x, y);
}

function rule(c: Ctx, x1: number, y: number, x2: number, color = '#CFC6B4') {
  c.fillStyle = color;
  c.fillRect(x1, y, x2 - x1, 1.2);
}

function filler(c: Ctx, x: number, y: number, width: number, count: number) {
  c.fillStyle = '#D8D0C0';
  for (let i = 0; i < count; i += 1) c.fillRect(x, y + i * 17, width * [1, 0.92, 0.97, 0.74, 0.95, 0.6][i % 6]!, 5);
}

const DRAW: Record<Art, (c: Ctx, p: FakePaper) => void> = {
  longReceipt: (c, p) => {
    text(c, 150, 54, (p.suggestion.store ?? 'Quay Hardware').toUpperCase().slice(0, 20), 21, { align: 'center', weight: 600 });
    rule(c, 22, 80, 278, '#9B9283');
    for (let i = 0; i < 62; i += 1) {
      text(c, 22, 108 + i * 21, `Item ${String(i + 1).padStart(2, '0')}`, 13, { mono: true });
      text(c, 278, 108 + i * 21, `${(i % 9) + 1}.50`, 13, { mono: true, align: 'right' });
    }
    rule(c, 22, 1420, 278, '#9B9283');
    text(c, 150, 1456, 'thank you, see you soon', 12, { align: 'center', mono: true });
  },
  warranty: (c, p) => {
    c.strokeStyle = '#7E988A';
    c.lineWidth = 3;
    c.strokeRect(19, 19, 402, 562);
    text(c, 220, 62, (p.suggestion.store ?? 'Harbourside').toUpperCase().slice(0, 40), 13, { align: 'center', weight: 600, fill: '#2F5D45' });
    text(c, 220, 148, 'Warranty Card', 36, { align: 'center', weight: 600, fill: '#21402F' });
    text(c, 220, 176, '24 months, parts and labour', 13, { align: 'center', fill: MUTE });
    rule(c, 38, 194, 402);
    [['Product', 'Cordless hedge trimmer'], ['Model', 'HT-40C / 520 mm'], ['Serial no.', 'HB26-004417-K'], ['Bought', '04.03.2026'], ['Covered until', '04.03.2028'], ['Paid', '$ 189.00']].forEach(([a, b], i) => {
      text(c, 40, 228 + i * 28, a!, 13.5, { fill: MUTE });
      text(c, 154, 228 + i * 28, b!, 13.5, { mono: i > 0 });
    });
    rule(c, 38, 388, 402);
    text(c, 40, 414, 'Keep this card with your receipt.', 12, { fill: MUTE });
    rule(c, 40, 526, 232, INK);
    text(c, 40, 542, 'Dealer signature', 11);
  },
  receipt: (c, p) => {
    text(c, 150, 54, (p.suggestion.store ?? 'Fennel & Rye').toUpperCase().slice(0, 20), 21, { align: 'center', weight: 600 });
    text(c, 150, 76, 'MARKET · 8 ORCHARD ROW', 12, { align: 'center', mono: true });
    rule(c, 22, 94, 278, '#9B9283');
    [['Sourdough loaf', '6.50'], ['Eggs, dozen', '5.20'], ['Oat milk x2', '7.40'], ['Tomatoes 0.8kg', '4.96'], ['Olive oil 500ml', '11.90'], ['Coffee beans', '14.00'], ['Lemons x4', '2.80'], ['Dish soap', '3.45'], ['Dark chocolate', '4.10']].slice(0, p.total === undefined ? 9 : 0).concat(p.total === undefined ? [] : [[p.suggestion.item ?? 'items', p.total.replace(/^[^\d−-]+/, '')]]).forEach(([a, b], i) => {
      text(c, 22, 120 + i * 21, a!, 13, { mono: true });
      text(c, 278, 120 + i * 21, b!, 13, { mono: true, align: 'right' });
    });
    rule(c, 22, 312, 278, '#9B9283');
    text(c, 22, 344, 'TOTAL', 20, { mono: true, weight: 500 });
    text(c, 278, 344, p.total ?? '$60.31', p.total && p.total.length > 14 ? 14 : 20, { mono: true, weight: 500, align: 'right' });
    rule(c, 22, 372, 278, '#9B9283');
    text(c, 150, 456, '18/12/2026  17:42  TILL 3', 12, { align: 'center', mono: true });
    for (let x = 56, i = 0; x < 242; i += 1) {
      const w = [2, 1, 3, 1, 2][i % 5]!;
      c.fillStyle = INK;
      c.fillRect(x, 474, w, 38);
      x += w + [2, 3, 1, 2][i % 4]!;
    }
    text(c, 150, 540, 'thank you, see you soon', 12, { align: 'center', mono: true });
  },
  bill: (c, p) => {
    c.fillStyle = '#23526A';
    c.fillRect(0, 0, 440, 92);
    text(c, 30, 52, p.suggestion.store ?? 'Meridian Water', 25, { weight: 600, fill: '#F4F8F8' });
    text(c, 30, 74, 'Your household account', 12, { fill: '#F4F8F8' });
    text(c, 30, 122, 'R. Sample');
    text(c, 30, 141, '27 Larkspur Walk, Port Ellery');
    c.fillStyle = '#EAF1F2';
    c.fillRect(30, 160, 380, 82);
    text(c, 46, 184, 'Amount due', 12, { fill: '#4A5C62' });
    text(c, 46, 224, p.total ?? '$48.20', p.total && p.total.length > 12 ? 20 : 36, { mono: true, weight: 500 });
    text(c, 394, 218, '29 Dec 2026', 20, { mono: true, align: 'right' });
    [52, 61, 70, 66, 49, 44].forEach((v, i) => {
      c.fillStyle = i === 5 ? '#23526A' : '#B7CBD1';
      c.fillRect(38 + i * 63, 356 - v, 34, v);
    });
    rule(c, 30, 388, 410);
    (p.total === undefined ? [['Water, 1,320 L', '21.45'], ['Wastewater', '18.35'], ['Service charge', '8.40']] : [['This period', p.total.replace(/^[^\d−-]+/, '')]]).forEach(([a, b], i) => {
      text(c, 30, 414 + i * 24, a!);
      text(c, 410, 414 + i * 24, b!, 13, { align: 'right', mono: true });
    });
  },
  idcard: (c) => {
    c.fillStyle = '#E6EDE6';
    c.fillRect(0, 0, 460, 290);
    c.fillStyle = '#4B3A62';
    c.fillRect(0, 0, 460, 44);
    text(c, 22, 28, 'VALLEY OF NOWHERE', 13, { weight: 600, fill: '#F6F1FA' });
    text(c, 438, 28, 'RESIDENT PASS', 13, { weight: 600, fill: '#F6F1FA', align: 'right' });
    c.fillStyle = '#C9D8CB';
    c.fillRect(22, 64, 112, 140);
    c.fillStyle = '#4B3A62';
    c.beginPath();
    c.arc(78, 120, 28, 0, Math.PI * 2);
    c.fill();
    c.fillStyle = '#2F5D45';
    c.beginPath();
    c.ellipse(78, 204, 44, 52, 0, Math.PI, 0);
    c.fill();
    text(c, 154, 102, 'Robin Sample', 22, { weight: 600 });
    text(c, 154, 145, 'VN-000-000-27', 15, { mono: true });
    text(c, 154, 190, '18 Jan 2022', 13, { mono: true });
    text(c, 290, 190, '17 Jan 2027', 13, { mono: true, weight: 500 });
    text(c, 22, 250, 'P<NWHSAMPLE<<ROBIN<<<<<<<<<<<<<', 14, { mono: true });
  },
  medical: (c, p) => {
    c.fillStyle = '#3B6B54';
    c.fillRect(52, 36, 12, 44);
    c.fillRect(36, 52, 44, 12);
    text(c, 100, 56, p.suggestion.store ?? 'Juniper Street Pharmacy', 19, { weight: 600 });
    rule(c, 30, 108, 410, INK);
    text(c, 30, 146, 'PRESCRIPTION', 15, { weight: 600, fill: '#3B6B54' });
    text(c, 30, 184, 'For: R. Sample');
    text(c, 30, 262, 'Rx', 34, { weight: 600 });
    text(c, 84, 252, 'Sample tablets 10 mg', 15, { weight: 600 });
    filler(c, 84, 310, 320, 4);
    rule(c, 30, 500, 200, INK);
    text(c, 30, 516, 'Pharmacist', 11);
  },
  letter: (c, p) => {
    text(c, 40, 62, p.suggestion.store ?? 'Ashgrove Housing', 21, { weight: 600, fill: '#5A2A32' });
    rule(c, 40, 102, 400, '#8A3A45');
    text(c, 400, 134, '1 October 2026', 12, { align: 'right', mono: true });
    text(c, 40, 170, 'Dear R. Sample,');
    text(c, 40, 204, 'Your tenancy, 27 Larkspur Walk', 14, { weight: 600 });
    filler(c, 40, 230, 360, 6);
    filler(c, 40, 346, 360, 5);
    text(c, 40, 468, 'Yours sincerely,');
    text(c, 40, 540, 'The lettings team', 12);
  },
  photo: (c) => {
    c.fillStyle = '#D9D3C7';
    c.fillRect(0, 0, 420, 560);
    c.fillStyle = '#B9AD97';
    c.fillRect(0, 330, 420, 230);
    c.fillStyle = '#8F9C8A';
    c.beginPath();
    [[0, 330], [120, 240], [210, 300], [310, 190], [420, 290], [420, 330]].forEach(([x, y]) => c.lineTo(x!, y!));
    c.fill();
    c.fillStyle = '#C4693F';
    c.beginPath();
    c.arc(318, 96, 34, 0, Math.PI * 2);
    c.fill();
    c.fillStyle = '#6E665B';
    c.fillRect(72, 296, 276, 180);
  },
  crumpled: (c) => {
    c.fillStyle = '#F1ECE0';
    c.fillRect(0, 0, 320, 560);
    c.globalAlpha = 0.3;
    filler(c, 40, 70, 240, 26);
    c.globalAlpha = 1;
    c.strokeStyle = '#C9BFAA';
    c.lineWidth = 2;
    c.beginPath();
    c.moveTo(0, 150);
    c.lineTo(120, 190);
    c.lineTo(220, 120);
    c.lineTo(320, 170);
    c.moveTo(140, 0);
    c.lineTo(170, 190);
    c.lineTo(110, 370);
    c.lineTo(150, 560);
    c.stroke();
  },
  locked: () => {},
};

export async function drawPaper(paper: FakePaper, maxPx: number): Promise<ArrayBuffer> {
  await Promise.all([`400 13px ${SANS}`, `600 13px ${SANS}`, `400 13px ${MONO}`].map((f) => document.fonts.load(f)));
  const [w, h] = SIZE[paper.art];
  // As the engine does: the longest side is what is capped, and never past 3500 pixels.
  const scale = Math.min(Math.min(maxPx, 3500) / Math.max(w, h), 2.5);
  const canvas = document.createElement('canvas');
  canvas.width = Math.round(w * scale);
  canvas.height = Math.round(h * scale);
  const c = canvas.getContext('2d')!;
  c.scale(scale, scale);
  c.fillStyle = '#FFFDF8';
  c.fillRect(0, 0, w, h);
  DRAW[paper.art](c, paper);
  const blob = await new Promise<Blob>((resolve) => canvas.toBlob((b) => resolve(b!), 'image/png'));
  return blob.arrayBuffer();
}
