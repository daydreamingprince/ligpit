import type { Page } from '@playwright/test';
import { roles } from 'aria-query';

export interface AuditIssue {
  kind: 'name' | 'role' | 'contrast';
  selector: string;
  detail: string;
}

export async function auditPage(page: Page): Promise<AuditIssue[]> {
  const lookup = roles as unknown as {
    keys(): IterableIterator<string>;
    get(name: string): { abstract?: boolean; accessibleNameRequired?: boolean } | undefined;
  };
  const specs = Object.fromEntries(
    [...lookup.keys()]
      .filter((name) => !lookup.get(name)?.abstract)
      .map((name) => [name, { nameRequired: Boolean(lookup.get(name)?.accessibleNameRequired) }]),
  );
  return page.evaluate((roleSpecs) => {
    const issues: AuditIssue[] = [];
    const describe = (el: Element) => {
      const id = el.id ? `#${el.id}` : '';
      const cls = typeof el.className === 'string' && el.className.trim()
        ? `.${el.className.trim().split(/\s+/).slice(0, 3).join('.')}` : '';
      const text = (el.textContent ?? '').trim().replace(/\s+/g, ' ').slice(0, 32);
      return `${el.tagName.toLowerCase()}${id}${cls}${text ? ` "${text}"` : ''}`;
    };
    const hidden = (el: Element) => {
      const style = getComputedStyle(el);
      if (style.display === 'none' || style.visibility === 'hidden') return true;
      if (el.closest('[inert], [aria-hidden="true"]')) return true;
      return false;
    };
    const visible = (el: Element) => {
      if (hidden(el)) return false;
      const style = getComputedStyle(el);
      if (Number(style.opacity) === 0) return false;
      const rect = (el as HTMLElement).getBoundingClientRect();
      return rect.width > 0 && rect.height > 0;
    };
    const collapse = (text: string) => text.replace(/\s+/g, ' ').trim();
    const nameOf = (el: Element): string => {
      const labelledby = el.getAttribute('aria-labelledby');
      if (labelledby) {
        const text = labelledby.split(/\s+/).map((id) => document.getElementById(id)?.textContent ?? '').join(' ');
        if (collapse(text)) return collapse(text);
      }
      const aria = el.getAttribute('aria-label');
      if (aria && collapse(aria)) return collapse(aria);
      if (el instanceof HTMLInputElement || el instanceof HTMLSelectElement || el instanceof HTMLTextAreaElement) {
        const labels = el.labels ? [...el.labels].map((label) => label.textContent ?? '').join(' ') : '';
        if (collapse(labels)) return collapse(labels);
        if (el instanceof HTMLInputElement && ['button', 'submit', 'reset'].includes(el.type) && el.value.trim()) return el.value.trim();
      }
      if (el instanceof HTMLImageElement && el.alt.trim()) return el.alt.trim();
      const title = el.getAttribute('title');
      // Rows out of sight are not laid out (content-visibility), so innerText is empty there although the name is not.
      const skipped = getComputedStyle(el).contentVisibility === 'auto' && !(el as HTMLElement).innerText;
      const text = collapse((skipped ? el.textContent : (el as HTMLElement).innerText) ?? '');
      if (text) return text;
      if (title && collapse(title)) return collapse(title);
      return '';
    };
    const roleOf = (el: Element): string | null => {
      const explicit = el.getAttribute('role')?.trim().split(/\s+/)[0];
      if (explicit) return explicit;
      if (el.matches('button, summary')) return 'button';
      if (el.matches('a[href]')) return 'link';
      if (el.matches('input, textarea')) return 'textbox';
      if (el.matches('select')) return 'combobox';
      if (el.matches('[contenteditable="true"], [contenteditable="plaintext-only"]')) return 'textbox';
      if (el.matches('h1, h2, h3, h4, h5, h6')) return 'heading';
      return null;
    };

    // Names and roles.
    for (const el of document.querySelectorAll('*')) {
      if (hidden(el)) continue;
      const explicit = el.getAttribute('role')?.trim().split(/\s+/).filter(Boolean) ?? [];
      for (const role of explicit) {
        if (!(role in roleSpecs)) issues.push({ kind: 'role', selector: describe(el), detail: `unknown role "${role}"` });
      }
      const role = roleOf(el);
      const interactive = el.matches('button, a[href], input, select, textarea, summary, [contenteditable="true"], [contenteditable="plaintext-only"]');
      const spec = role ? roleSpecs[role] : undefined;
      if ((interactive || (role && spec?.nameRequired)) && !nameOf(el)) {
        issues.push({ kind: 'name', selector: describe(el), detail: `no accessible name${role ? ` for role "${role}"` : ''}` });
      }
      if (el.matches('section[aria-labelledby]') && !nameOf(el)) {
        issues.push({ kind: 'name', selector: describe(el), detail: 'section has no accessible name' });
      }
      if (el.hasAttribute('aria-label') || el.hasAttribute('aria-labelledby')) {
        const generic = !explicit.length && !el.matches('button, a, input, select, textarea, section, aside, nav, header, main, footer, form, dialog, h1, h2, h3, h4, h5, h6, [contenteditable]');
        if (generic) {
          issues.push({ kind: 'role', selector: describe(el), detail: 'aria-label on a generic element with no role' });
        }
      }
      if (role === 'option' && !el.closest('[role="listbox"]')) {
        issues.push({ kind: 'role', selector: describe(el), detail: 'option outside a listbox' });
      }
      if (role === 'menuitemradio' && !el.closest('[role="menu"]')) {
        issues.push({ kind: 'role', selector: describe(el), detail: 'menuitemradio outside a menu' });
      }
      if (el.hasAttribute('aria-selected') && role !== 'option') {
        issues.push({ kind: 'role', selector: describe(el), detail: `aria-selected on role "${role}"` });
      }
      if (el.hasAttribute('aria-checked') && !['menuitemradio', 'radio', 'checkbox', 'switch'].includes(role ?? '')) {
        issues.push({ kind: 'role', selector: describe(el), detail: `aria-checked on role "${role}"` });
      }
      if (el.hasAttribute('aria-expanded') && !['button', 'combobox', 'link'].includes(role ?? '')) {
        issues.push({ kind: 'role', selector: describe(el), detail: `aria-expanded on role "${role}"` });
      }
      if (role === 'dialog') {
        const modal = el.getAttribute('aria-modal');
        if (modal !== 'true') issues.push({ kind: 'role', selector: describe(el), detail: 'dialog without aria-modal="true"' });
        if (!nameOf(el)) issues.push({ kind: 'name', selector: describe(el), detail: 'dialog has no accessible name' });
      }
      if (role === 'combobox' && !el.matches('select')) {
        if (!el.hasAttribute('aria-expanded')) issues.push({ kind: 'role', selector: describe(el), detail: 'combobox without aria-expanded' });
        if (!el.hasAttribute('aria-controls')) issues.push({ kind: 'role', selector: describe(el), detail: 'combobox without aria-controls' });
      }
      for (const attr of ['aria-labelledby', 'aria-describedby', 'aria-controls', 'aria-activedescendant', 'aria-owns']) {
        const value = el.getAttribute(attr);
        if (!value) continue;
        for (const id of value.split(/\s+/)) {
          if (id && !document.getElementById(id)) {
            issues.push({ kind: 'role', selector: describe(el), detail: `${attr} points to missing id "${id}"` });
          }
        }
      }
      if (interactive && el.querySelector('button, a[href], input, select, textarea, [role="button"], [role="menuitemradio"]')) {
        issues.push({ kind: 'role', selector: describe(el), detail: 'interactive control inside another interactive control' });
      }
    }

    // Contrast for visible text.
    const parseColor = (value: string): [number, number, number, number] | null => {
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
      const gray = value.match(/^rgb\(([^)]+)%\)$/);
      if (gray) {
        const n = Number(gray[1]) * 2.55;
        return [n, n, n, 1];
      }
      return null;
    };
    const over = (top: [number, number, number, number], bottom: [number, number, number, number]): [number, number, number, number] => {
      const alpha = top[3] + bottom[3] * (1 - top[3]);
      if (alpha <= 0) return [0, 0, 0, 0];
      return [
        (top[0] * top[3] + bottom[0] * bottom[3] * (1 - top[3])) / alpha,
        (top[1] * top[3] + bottom[1] * bottom[3] * (1 - top[3])) / alpha,
        (top[2] * top[3] + bottom[2] * bottom[3] * (1 - top[3])) / alpha,
        alpha,
      ];
    };
    const channel = (value: number) => {
      const n = value / 255;
      return n <= 0.03928 ? n / 12.92 : ((n + 0.055) / 1.055) ** 2.4;
    };
    const luminance = ([r, g, b]: [number, number, number, number]) => 0.2126 * channel(r) + 0.7152 * channel(g) + 0.0722 * channel(b);
    const ratio = (a: [number, number, number, number], b: [number, number, number, number]) => {
      const first = luminance(a);
      const second = luminance(b);
      return (Math.max(first, second) + 0.05) / (Math.min(first, second) + 0.05);
    };
    const backgroundOf = (el: Element) => {
      const layers: [number, number, number, number][] = [];
      for (let node: Element | null = el; node; node = node.parentElement) {
        const color = parseColor(getComputedStyle(node).backgroundColor);
        if (color && color[3] > 0) layers.push(color);
      }
      let result: [number, number, number, number] = [255, 255, 255, 1];
      for (let i = layers.length - 1; i >= 0; i -= 1) result = over(layers[i]!, result);
      return result;
    };
    const contrastTargets = new Set<Element>();
    for (const el of document.querySelectorAll('*')) {
      if (!visible(el) || el.closest('.sr') || el.closest('.ghost')) continue;
      if (el.matches(':disabled, [aria-disabled="true"]')) continue;
      const hasText = [...el.childNodes].some((node) => node.nodeType === Node.TEXT_NODE && (node.textContent ?? '').trim().length > 0);
      if (hasText || el.matches('input, textarea')) contrastTargets.add(el);
    }
    for (const el of contrastTargets) {
      if (el.closest(':disabled, [aria-disabled="true"]')) continue;
      const style = getComputedStyle(el);
      const fg = parseColor(style.color);
      if (!fg) continue;
      const bg = backgroundOf(el);
      const shownFg = over(fg, bg);
      const needed = (() => {
        const size = Number.parseFloat(style.fontSize);
        const weight = Number.parseInt(style.fontWeight, 10) || 400;
        return size >= 24 || (size >= 18.66 && weight >= 700) ? 3 : 4.5;
      })();
      const got = ratio(shownFg, bg);
      if (got + 0.005 < needed) {
        const text = collapse((el as HTMLElement).innerText ?? el.textContent ?? '').slice(0, 32);
        issues.push({
          kind: 'contrast',
          selector: describe(el),
          detail: `${got.toFixed(2)}:1 (needs ${needed}:1) for "${text}" ${style.color} on rgb(${Math.round(bg[0])}, ${Math.round(bg[1])}, ${Math.round(bg[2])})`,
        });
      }
    }
    return issues;
  }, specs);
}
