import type { Page } from '@playwright/test';

/** Finds sideways scrolling and text clipped by its own box or the window. */
export async function layoutIssues(page: Page): Promise<string[]> {
  return page.evaluate(() => {
    const issues: string[] = [];
    const vw = window.innerWidth;
    const describe = (el: Element) => {
      const id = el.id ? `#${el.id}` : '';
      const cls = typeof el.className === 'string' && el.className.trim() ? `.${el.className.trim().split(/\s+/).slice(0, 3).join('.')}` : '';
      const text = (el.textContent ?? '').trim().replace(/\s+/g, ' ').slice(0, 34);
      return `${el.tagName.toLowerCase()}${id}${cls}${text ? ` "${text}"` : ''}`;
    };
    const visible = (el: Element) => {
      const html = el as HTMLElement;
      const style = getComputedStyle(el);
      if (style.display === 'none' || style.visibility === 'hidden' || Number(style.opacity) === 0) return false;
      if (el.closest('[aria-hidden="true"]') && !el.closest('.drop')) return false;
      const rect = html.getBoundingClientRect();
      return rect.width > 0 && rect.height > 0;
    };
    const doc = document.documentElement;
    if (doc.scrollWidth > doc.clientWidth + 1) {
      issues.push(`page has sideways scroll (${doc.scrollWidth} > ${doc.clientWidth})`);
    }
    if (document.body.scrollWidth > document.body.clientWidth + 1) {
      issues.push(`body has sideways scroll (${document.body.scrollWidth} > ${document.body.clientWidth})`);
    }
    const win = document.querySelector<HTMLElement>('.win');
    if (win && win.scrollWidth > win.clientWidth + 1) {
      issues.push(`window has sideways scroll (${win.scrollWidth} > ${win.clientWidth})`);
    }

    for (const el of document.querySelectorAll<HTMLElement>('*')) {
      if (!visible(el)) continue;
      const style = getComputedStyle(el);
      const inPreviewStage = Boolean(el.closest('.preview-stage'));
      const clamp = Boolean(style.webkitLineClamp && style.webkitLineClamp !== 'none');
      const ellipsis = style.textOverflow === 'ellipsis';
      const hiddenX = ['hidden', 'clip'].includes(style.overflowX);
      const hiddenY = ['hidden', 'clip'].includes(style.overflowY);
      const scrollsX = ['auto', 'scroll'].includes(style.overflowX);
      const hasOwnText = [...el.childNodes].some((node) => node.nodeType === Node.TEXT_NODE && (node.textContent ?? '').trim().length > 0);
      const label = describe(el);

      const hasText = (el.textContent ?? '').trim().length > 0;
      if (el !== win && hasText && el.scrollWidth > el.clientWidth + 1 && el.clientWidth > 0) {
        if (scrollsX && !inPreviewStage) issues.push(`sideways scroll inside ${label} (${el.scrollWidth} > ${el.clientWidth})`);
        else if (hiddenX && !clamp && !ellipsis && !el.closest('.sr')) {
          issues.push(`text cut off sideways in ${label} (${el.scrollWidth} > ${el.clientWidth})`);
        }
      }
      if (el !== win && hasText && el.scrollHeight > el.clientHeight + 1 && el.clientHeight > 0 && hiddenY && !clamp && !el.closest('.sr')) {
        issues.push(`text cut off vertically in ${label} (${el.scrollHeight} > ${el.clientHeight})`);
      }

      const rect = el.getBoundingClientRect();
      const textLike = hasOwnText || el.matches('button, a, input, textarea, select, summary, [role="option"], [role="button"], [role="menuitemradio"], [role="dialog"], [role="heading"]');
      if (!inPreviewStage && textLike && !el.closest('.sr') && (rect.right > vw + 1 || rect.left < -1)) {
        issues.push(`outside window horizontally: ${label} [${Math.round(rect.left)}, ${Math.round(rect.right)}] of ${vw}`);
      }
    }

    const walker = document.createTreeWalker(document.body, NodeFilter.SHOW_TEXT);
    while (walker.nextNode()) {
      const node = walker.currentNode as Text;
      const text = (node.textContent ?? '').trim();
      const parent = node.parentElement;
      if (!text || !parent || !visible(parent) || parent.closest('.sr') || parent.closest('.preview-stage')) continue;
      const range = document.createRange();
      range.selectNodeContents(node);
      for (const rect of range.getClientRects()) {
        if (rect.width < 1 || rect.height < 1) continue;
        if (rect.right > vw + 1 || rect.left < -1) {
          issues.push(`text outside window: "${text.slice(0, 30)}" in ${describe(parent)} [${Math.round(rect.left)}, ${Math.round(rect.right)}] of ${vw}`);
          break;
        }
      }
    }
    return [...new Set(issues)];
  });
}
