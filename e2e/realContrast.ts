// Measures rendered text against the pixels really behind it, not just the nearest CSS background.
// The page is photographed once with every word hidden; each word is then checked against the
// pixels under its own lines. This catches gradients, wood, stamps, translucent paper and faded controls.
import type { Page } from '@playwright/test';
import { pixel, readPng } from './png';

type Rgba = [number, number, number, number];

interface Rect {
  x: number;
  y: number;
  width: number;
  height: number;
}

interface Target {
  selector: string;
  text: string;
  fg: Rgba;
  opacity: number;
  fontSize: number;
  fontWeight: number;
  rects: Rect[];
  control: boolean;
}

export interface TextMeasurement {
  selector: string;
  text: string;
  ratio: number;
  fg: string;
  bg: string;
  fontSize: number;
  fontWeight: number;
}

export interface ContrastReport {
  measurements: TextMeasurement[];
  failures: TextMeasurement[];
}

const round = (value: number) => Math.round(value * 100) / 100;

function channel(value: number) {
  const n = value / 255;
  return n <= 0.03928 ? n / 12.92 : ((n + 0.055) / 1.055) ** 2.4;
}

function luminance(color: Rgba) {
  return 0.2126 * channel(color[0]) + 0.7152 * channel(color[1]) + 0.0722 * channel(color[2]);
}

function ratio(a: Rgba, b: Rgba) {
  const one = luminance(a);
  const two = luminance(b);
  return (Math.max(one, two) + 0.05) / (Math.min(one, two) + 0.05);
}

function over(top: Rgba, bottom: Rgba): Rgba {
  const alpha = top[3] + bottom[3] * (1 - top[3]);
  if (alpha <= 0) return [0, 0, 0, 0];
  return [
    (top[0] * top[3] + bottom[0] * bottom[3] * (1 - top[3])) / alpha,
    (top[1] * top[3] + bottom[1] * bottom[3] * (1 - top[3])) / alpha,
    (top[2] * top[3] + bottom[2] * bottom[3] * (1 - top[3])) / alpha,
    alpha,
  ];
}

const show = (color: Rgba) => `rgb(${Math.round(color[0])}, ${Math.round(color[1])}, ${Math.round(color[2])})${color[3] < 1 ? ` / ${round(color[3])}` : ''}`;

const HIDE_WORDS = `
  *, *::before, *::after {
    color: transparent !important;
    -webkit-text-fill-color: transparent !important;
    text-shadow: none !important;
    text-decoration-color: transparent !important;
    caret-color: transparent !important;
  }
`;

/** Where every word and picture stands, to notice a page that is still settling. */
const places = (page: Page) => page.evaluate(() => [...document.querySelectorAll('body *')].map((el) => {
  const box = el.getBoundingClientRect();
  return `${Math.round(box.left)},${Math.round(box.top)},${Math.round(box.width)},${Math.round(box.height)}`;
}).join(';'));

/** Measures words against a picture of the page, and again if anything moved between the two. */
export async function measureTextContrast(page: Page): Promise<ContrastReport> {
  for (let tries = 0; tries < 5; tries++) {
    const before = await places(page);
    const report = await measureTextOnce(page);
    if (await places(page) === before) return report;
  }
  throw new Error('The page never stood still long enough to measure its contrast.');
}

async function measureTextOnce(page: Page): Promise<ContrastReport> {
  const info = await page.evaluate(() => {
    const rgbaOf = (value: string): [number, number, number, number] | null => {
      const rgb = value.match(/^rgba?\(([^)]+)\)$/);
      if (rgb) {
        const parts = rgb[1]!.trim().split(/[\s,/]+/).filter(Boolean).map(Number);
        if (parts.length >= 3 && parts.slice(0, 3).every(Number.isFinite)) {
          return [parts[0]!, parts[1]!, parts[2]!, parts.length > 3 && Number.isFinite(parts[3]) ? parts[3]! : 1];
        }
      }
      const srgb = value.match(/^color\(srgb\s+([^)]+)\)$/);
      if (srgb) {
        const parts = srgb[1]!.trim().split(/[\s/]+/).filter(Boolean).map(Number);
        if (parts.length >= 3 && parts.slice(0, 3).every(Number.isFinite)) {
          return [parts[0]! * 255, parts[1]! * 255, parts[2]! * 255, parts.length > 3 ? parts[3]! : 1];
        }
      }
      return null;
    };
    const collapse = (text: string) => text.replace(/\s+/g, ' ').trim();
    const describe = (el: Element) => {
      const id = el.id ? `#${el.id}` : '';
      const cls = typeof el.className === 'string' && el.className.trim()
        ? `.${el.className.trim().split(/\s+/).slice(0, 3).join('.')}` : '';
      const text = collapse(el.textContent ?? '').slice(0, 28);
      return `${el.tagName.toLowerCase()}${id}${cls}${text ? ` "${text}"` : ''}`;
    };
    const opacityOf = (el: Element) => {
      let value = 1;
      for (let node: Element | null = el; node; node = node.parentElement) {
        if (node instanceof HTMLElement && node.hidden) return 0;
        const style = getComputedStyle(node);
        if (style.display === 'none' || style.visibility === 'hidden') return 0;
        value *= Number(style.opacity);
        if (value <= 0.001) return 0;
      }
      return value;
    };
    const clipped = (rect: DOMRect, el: Element) => {
      let left = Math.max(0, rect.left);
      let top = Math.max(0, rect.top);
      let right = Math.min(window.innerWidth, rect.right);
      let bottom = Math.min(window.innerHeight, rect.bottom);
      for (let node = el.parentElement; node && node !== document.documentElement; node = node.parentElement) {
        const style = getComputedStyle(node);
        const ox = style.overflowX;
        const oy = style.overflowY;
        if (ox !== 'visible' || oy !== 'visible') {
          const box = node.getBoundingClientRect();
          if (ox !== 'visible') {
            left = Math.max(left, box.left);
            right = Math.min(right, box.right);
          }
          if (oy !== 'visible') {
            top = Math.max(top, box.top);
            bottom = Math.min(bottom, box.bottom);
          }
        }
      }
      if (right - left < 1 || bottom - top < 1) return null;
      return { x: left, y: top, width: right - left, height: bottom - top };
    };
    const targets: Target[] = [];
    const add = (el: Element, text: string, rects: Rect[], fgValue: string, control = false) => {
      if (!text.trim() || el.closest('.sr') || el.closest('[aria-hidden="true"]') || el.closest('.stamp')) return;
      const opacity = opacityOf(el);
      if (opacity <= 0.001) return;
      const fg = rgbaOf(fgValue);
      if (!fg) return;
      const style = getComputedStyle(el);
      let angle = 0;
      for (let node: Element | null = el; node; node = node.parentElement) {
        const style = getComputedStyle(node);
        if (style.transform && style.transform !== 'none') {
          const matrix = new DOMMatrixReadOnly(style.transform);
          angle += Math.atan2(matrix.b, matrix.a);
        }
        const turned = style.rotate && style.rotate !== 'none' ? style.rotate.trim() : '';
        if (turned) {
          const match = /^([-+0-9.]+)(deg|rad|turn|grad)$/.exec(turned);
          if (match) {
            const value = Number(match[1]);
            const unit = match[2];
            angle += unit === 'rad' ? value : unit === 'turn' ? value * Math.PI * 2 : unit === 'grad' ? (value * Math.PI) / 200 : (value * Math.PI) / 180;
          }
        }
      }
      const sine = Math.abs(Math.sin(angle));
      const visibleRects: Rect[] = [];
      for (const rect of rects) {
        if (rect.width < 2 || rect.height < 2) continue;
        const clip = clipped(new DOMRect(rect.x, rect.y, rect.width, rect.height), el);
        if (!clip) continue;
        const insetX = sine > 0.001
          ? Math.min(clip.width * 0.2, (clip.height * sine) / 2 + 2)
          : Math.min(3, clip.width * 0.08);
        const insetY = sine > 0.001
          ? Math.min(clip.height * 0.4, (clip.width * sine) / 2 + 2)
          : Math.min(3, clip.height * 0.18);
        const inner = { x: clip.x + insetX, y: clip.y + insetY, width: clip.width - insetX * 2, height: clip.height - insetY * 2 };
        if (inner.width < 1 || inner.height < 1) continue;
        const passive = getComputedStyle(el).pointerEvents === 'none';
        let clear = true;
        for (const fx of [0.05, 0.5, 0.95]) {
          for (const fy of [0.1, 0.5, 0.9]) {
            const at = document.elementFromPoint(inner.x + inner.width * fx, inner.y + inner.height * fy);
            if (!at || !(at === el || el.contains(at) || at.contains(el))) {
              if (!passive && at) clear = false;
            }
          }
        }
        if (!clear) continue;
        visibleRects.push(inner);
      }
      if (!visibleRects.length) return;
      targets.push({
        selector: describe(el),
        text: text.slice(0, 48),
        fg,
        opacity,
        fontSize: Number.parseFloat(style.fontSize),
        fontWeight: Number.parseInt(style.fontWeight, 10) || 400,
        rects: visibleRects,
        control,
      });
    };
    for (const el of document.querySelectorAll('*')) {
      if (el instanceof HTMLInputElement || el instanceof HTMLTextAreaElement || el instanceof HTMLSelectElement) {
        const style = getComputedStyle(el);
        const box = el.getBoundingClientRect();
        const left = box.left + Number.parseFloat(style.borderLeftWidth) + Number.parseFloat(style.paddingLeft);
        const right = box.right - Number.parseFloat(style.borderRightWidth) - Number.parseFloat(style.paddingRight)
          - (el instanceof HTMLSelectElement || (el instanceof HTMLInputElement && el.type === 'date') ? 24 : 0);
        const top = box.top + Number.parseFloat(style.borderTopWidth) + 2;
        const bottom = box.bottom - Number.parseFloat(style.borderBottomWidth) - 2;
        const text = el instanceof HTMLSelectElement ? el.selectedOptions[0]?.textContent ?? '' : el.value || el.placeholder || el.getAttribute('aria-label') || '';
        const rect = { x: left, y: top, width: Math.max(0, right - left), height: Math.max(0, bottom - top) };
        if (rect.width >= 2 && rect.height >= 2) add(el, text, [rect], style.color, true);
        continue;
      }
      const direct = [...el.childNodes].filter((node): node is Text => node.nodeType === Node.TEXT_NODE && (node.textContent ?? '').trim().length > 0);
      if (direct.length) {
        const rects: Rect[] = [];
        for (const node of direct) {
          const range = document.createRange();
          range.selectNodeContents(node);
          for (const rect of range.getClientRects()) {
            if (rect.width >= 2 && rect.height >= 2) rects.push({ x: rect.left, y: rect.top, width: rect.width, height: rect.height });
          }
        }
        const style = getComputedStyle(el);
        add(el, direct.map((node) => node.textContent).join(' '), rects, style.color, el.matches('button, select, [role="button"], [role="switch"], [role="option"]'));
      } else if (el.matches('.ed[data-placeholder]:empty')) {
        const before = getComputedStyle(el, '::before');
        if (before.content && before.content !== 'none' && before.content !== 'normal') {
          const box = el.getBoundingClientRect();
          const rect = { x: box.left, y: box.top, width: box.width, height: box.height };
          if (rect.width >= 2 && rect.height >= 2) add(el, el.getAttribute('data-placeholder') ?? '', [rect], before.color, true);
        }
      }
    }
    return { targets, width: window.innerWidth, height: window.innerHeight, dpr: window.devicePixelRatio || 1 };
  });

  const styleTag = await page.addStyleTag({ content: HIDE_WORDS });
  let png: Buffer;
  try {
    await page.evaluate(() => new Promise((done) => requestAnimationFrame(() => requestAnimationFrame(done))));
    png = await page.screenshot({ fullPage: false });
  } finally {
    await styleTag.evaluate((node) => node.parentNode?.removeChild(node));
  }
  const picture = readPng(png);
  const scaleX = picture.width / info.width;
  const scaleY = picture.height / info.height;
  const measurements: TextMeasurement[] = [];
  for (const target of info.targets) {
    let worst = Infinity;
    let worstPixel: Rgba = [255, 255, 255, 255];
    for (const rect of target.rects) {
      const left = Math.max(0, Math.floor(rect.x * scaleX));
      const right = Math.min(picture.width, Math.ceil((rect.x + rect.width) * scaleX));
      const top = Math.max(0, Math.floor(rect.y * scaleY));
      const bottom = Math.min(picture.height, Math.ceil((rect.y + rect.height) * scaleY));
      for (let y = top; y < bottom; y += 1) {
        for (let x = left; x < right; x += 1) {
          const behind = pixel(picture, x, y);
          const alpha = target.fg[3] * target.opacity;
          const shownFg = over([target.fg[0], target.fg[1], target.fg[2], alpha], behind);
          const got = ratio(shownFg, behind);
          if (got < worst) {
            worst = got;
            worstPixel = behind;
          }
        }
      }
    }
    if (!Number.isFinite(worst)) continue;
    measurements.push({
      selector: target.selector,
      text: target.text,
      ratio: round(worst),
      fg: show([target.fg[0], target.fg[1], target.fg[2], target.fg[3] * target.opacity]),
      bg: show(worstPixel),
      fontSize: target.fontSize,
      fontWeight: target.fontWeight,
    });
  }
  measurements.sort((a, b) => a.ratio - b.ratio);
  const failures = measurements.filter((item) => item.ratio + 0.005 < (item.fontSize >= 24 || (item.fontSize >= 18.66 && item.fontWeight >= 700) ? 3 : 4.5));
  return { measurements, failures };
}

export interface EdgeMeasurement {
  selector: string;
  kind: 'border' | 'outline';
  side: string;
  ratio: number;
  color: string;
  behind: string;
}

export interface EdgeReport {
  measurements: EdgeMeasurement[];
  failures: EdgeMeasurement[];
}

const CONTROL_SELECTOR = [
  'button', 'a[href]', 'input', 'select', 'textarea',
  '[role="button"]', '[role="switch"]', '[role="option"]', '[role="tab"]',
  '[role="switch"] > i',
].join(', ');

/** Measures visible control borders and focus outlines against the pixels beside them. */
export async function measureControlEdges(page: Page): Promise<EdgeReport> {
  const info = await page.evaluate((selector) => {
    const rgbaOf = (value: string): [number, number, number, number] | null => {
      const rgb = value.match(/^rgba?\(([^)]+)\)$/);
      if (rgb) {
        const parts = rgb[1]!.trim().split(/[\s,/]+/).filter(Boolean).map(Number);
        if (parts.length >= 3 && parts.slice(0, 3).every(Number.isFinite)) {
          return [parts[0]!, parts[1]!, parts[2]!, parts.length > 3 && Number.isFinite(parts[3]) ? parts[3]! : 1];
        }
      }
      const srgb = value.match(/^color\(srgb\s+([^)]+)\)$/);
      if (srgb) {
        const parts = srgb[1]!.trim().split(/[\s/]+/).filter(Boolean).map(Number);
        if (parts.length >= 3 && parts.slice(0, 3).every(Number.isFinite)) {
          return [parts[0]! * 255, parts[1]! * 255, parts[2]! * 255, parts.length > 3 ? parts[3]! : 1];
        }
      }
      return null;
    };
    const collapse = (text: string) => text.replace(/\s+/g, ' ').trim();
    const describe = (el: Element) => {
      const id = el.id ? `#${el.id}` : '';
      const cls = typeof el.className === 'string' && el.className.trim()
        ? `.${el.className.trim().split(/\s+/).slice(0, 3).join('.')}` : '';
      const text = collapse(el.textContent ?? '').slice(0, 28);
      return `${el.tagName.toLowerCase()}${id}${cls}${text ? ` "${text}"` : ''}`;
    };
    const opacityOf = (el: Element) => {
      let value = 1;
      for (let node: Element | null = el; node; node = node.parentElement) {
        if (node instanceof HTMLElement && node.hidden) return 0;
        const style = getComputedStyle(node);
        if (style.display === 'none' || style.visibility === 'hidden') return 0;
        value *= Number(style.opacity);
        if (value <= 0.001) return 0;
      }
      return value;
    };
    const targets: {
      selector: string; rect: Rect; opacity: number;
      border: { side: string; color: Rgba }[];
      fill: Rgba | null;
      outline: { color: Rgba; width: number; offset: number; ring: Rgba | null } | null;
    }[] = [];
    for (const el of document.querySelectorAll(selector)) {
      if (el.closest('.sr') || el.closest('[aria-hidden="true"]')) continue;
      const style = getComputedStyle(el);
      if (style.display === 'none' || style.visibility === 'hidden') continue;
      const box = el.getBoundingClientRect();
      if (box.width < 2 || box.height < 2) continue;
      const opacity = opacityOf(el);
      if (opacity <= 0.001) continue;
      // Only the part on screen and in the topmost layer.
      const left = Math.max(0, box.left);
      const top = Math.max(0, box.top);
      const right = Math.min(window.innerWidth, box.right);
      const bottom = Math.min(window.innerHeight, box.bottom);
      if (right - left < 2 || bottom - top < 2) continue;
      if (el.closest('[role="dialog"], [role="alertdialog"]')) {
        // A dialog's controls are checked; the page behind it is not.
      } else if (document.querySelector('[role="dialog"], [role="alertdialog"]')) {
        continue;
      }
      const cx = left + (right - left) / 2;
      const cy = top + (bottom - top) / 2;
      const at = document.elementFromPoint(cx, cy);
      if (!at || !(at === el || el.contains(at) || at.contains(el))) continue;
      const rect: Rect = { x: left, y: top, width: right - left, height: bottom - top };
      const isTrack = el.matches('[role="switch"] > i');
      const outlineVisible = !isTrack && el.matches(':focus-visible');
      const outlineStyle = isTrack ? 'none' : style.outlineStyle;
      const outlineWidth = parseFloat(style.outlineWidth) || 0;
      const outlineColor = rgbaOf(style.outlineColor);
      const outline = outlineVisible && outlineStyle !== 'none' && outlineWidth >= 1 && outlineColor
        ? { color: outlineColor, width: outlineWidth, offset: parseFloat(style.outlineOffset) || 0, ring: null as Rgba | null }
        : null;
      if (outline && style.boxShadow && style.boxShadow !== 'none') {
        const ring = /(rgba?\([^)]+\)|color\(srgb [^)]+\))\s+(-?[\d.]+)px\s+(-?[\d.]+)px\s+(-?[\d.]+)px\s+([\d.]+)px/g;
        let match: RegExpExecArray | null;
        while ((match = ring.exec(style.boxShadow))) {
          const [, raw, x, y, blur, spread] = match;
          const [px, py, pb, ps] = [x, y, blur, spread].map(Number);
          if (px === 0 && py === 0 && pb === 0 && ps > 0) {
            const color = rgbaOf(raw!);
            if (color && color[3] >= 0.85) outline.ring = color;
          }
        }
      }
      const border: { side: string; color: Rgba }[] = [];
      if (!outline) {
        for (const [side, prop] of [['left', 'Left'], ['right', 'Right'], ['top', 'Top'], ['bottom', 'Bottom']] as const) {
          const width = parseFloat(style[`border${prop}Width` as 'borderLeftWidth']) || 0;
          const kind = style[`border${prop}Style` as 'borderLeftStyle'];
          const color = rgbaOf(style[`border${prop}Color` as 'borderLeftColor']);
          if (width >= 1 && kind !== 'none' && color && color[3] >= 0.85) border.push({ side, color });
        }
      }
      const bg = rgbaOf(style.backgroundColor);
      const fill = !isTrack && !outline && bg && bg[3] > 0 ? bg : null;
      if (!outline && !border.length && !fill) continue;
      targets.push({ selector: describe(el), rect, opacity, border, fill, outline });
    }
    return { targets, width: window.innerWidth, height: window.innerHeight };
  }, CONTROL_SELECTOR);

  const styleTag = await page.addStyleTag({ content: `${HIDE_WORDS}\n *, *::before, *::after { outline-color: transparent !important; box-shadow: none !important; }` });
  let png: Buffer;
  try {
    await page.evaluate(() => new Promise((done) => requestAnimationFrame(() => requestAnimationFrame(done))));
    png = await page.screenshot({ fullPage: false });
  } finally {
    await styleTag.evaluate((node) => node.parentNode?.removeChild(node));
  }
  const picture = readPng(png);
  const scaleX = picture.width / info.width;
  const scaleY = picture.height / info.height;
  const at = (x: number, y: number): Rgba => {
    const px = Math.round(x * scaleX);
    const py = Math.round(y * scaleY);
    const [r, g, b, a] = pixel(picture, px, py);
    return [r, g, b, a];
  };
  const measurements: EdgeMeasurement[] = [];
  const check = (selector: string, kind: 'border' | 'outline', side: string, color: Rgba, opacity: number, x: number, y: number) => {
    const behind = at(x, y);
    const top: Rgba = [color[0], color[1], color[2], color[3] * opacity];
    const shown = over(top, behind);
    const got = ratio(shown, behind);
    measurements.push({
      selector, kind, side,
      ratio: round(got),
      color: show(top),
      behind: show(behind),
    });
  };
  for (const target of info.targets) {
    const { rect } = target;
    if (target.outline) {
      // Sample the real background under the ring stroke, with outlines hidden in the photograph.
      const stroke = target.outline.offset + target.outline.width / 2;
      const points: [string, number, number][] = [
        ['left', rect.x - stroke, rect.y + rect.height / 2],
        ['right', rect.x + rect.width + stroke, rect.y + rect.height / 2],
        ['top', rect.x + rect.width / 2, rect.y - stroke],
        ['bottom', rect.x + rect.width / 2, rect.y + rect.height + stroke],
      ];
      const under: [string, number, number][] = [
        ['left', rect.x - 1, rect.y + rect.height / 2],
        ['right', rect.x + rect.width + 1, rect.y + rect.height / 2],
        ['top', rect.x + rect.width / 2, rect.y - 1],
        ['bottom', rect.x + rect.width / 2, rect.y + rect.height + 1],
      ];
      for (let i = 0; i < points.length; i += 1) {
        const [side, x, y] = points[i]!;
        if (x < 0 || y < 0 || x >= info.width || y >= info.height) continue;
        const behind = at(x, y);
        const outlineTop: Rgba = [target.outline.color[0], target.outline.color[1], target.outline.color[2], target.outline.color[3]];
        let shown = over(outlineTop, behind);
        let got = ratio(shown, behind);
        let color = show(outlineTop);
        if (got < 3 && target.outline.ring) {
          const ux = Number(under[i]![1]);
          const uy = Number(under[i]![2]);
          if (ux >= 0 && uy >= 0 && ux < info.width && uy < info.height) {
            const underPixel = at(ux, uy);
            const ringTop: Rgba = [target.outline.ring[0], target.outline.ring[1], target.outline.ring[2], target.outline.ring[3]];
            const ringShown = over(ringTop, underPixel);
            const ringRatio = ratio(ringShown, underPixel);
            if (ringRatio > got) {
              got = ringRatio;
              color = show(ringTop);
              shown = ringShown;
            }
          }
        }
        measurements.push({ selector: target.selector, kind: 'outline', side, ratio: round(got), color, behind: show(behind) });
      }
      continue;
    }
    let fillCovers = false;
    if (target.fill) {
      const inside = at(rect.x + Math.min(12, rect.width * 0.2), rect.y + rect.height / 2);
      const outside = at(rect.x - 4, rect.y + rect.height / 2);
      if (ratio(inside, outside) >= 3) fillCovers = true;
    }
    if (fillCovers) continue;
    for (const edge of target.border) {
      const gap = 2;
      const point: Record<string, [number, number]> = {
        left: [rect.x - gap, rect.y + rect.height / 2],
        right: [rect.x + rect.width + gap, rect.y + rect.height / 2],
        top: [rect.x + rect.width / 2, rect.y - gap],
        bottom: [rect.x + rect.width / 2, rect.y + rect.height + gap],
      };
      const [x, y] = point[edge.side]!;
      if (x < 0 || y < 0 || x >= info.width || y >= info.height) continue;
      check(target.selector, 'border', edge.side, edge.color, target.opacity, x, y);
    }
  }
  measurements.sort((a, b) => a.ratio - b.ratio);
  return { measurements, failures: measurements.filter((item) => item.ratio + 0.005 < 3) };
}
