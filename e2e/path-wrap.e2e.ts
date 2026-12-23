// A long folder path breaks after its slashes, not in the middle of a name.
import { expect, test } from '@playwright/test';
import { layoutIssues } from './layout';
import { openApp } from './support';

const CASES = [
  { name: 'Windows', documents: 'C:\\Users\\Sam\\Documents', separator: '\\' },
  { name: 'Windows with a long folder name', documents: 'C:\\Users\\Sam\\Documents\\OneVeryLongFolderNameThatCannotFitOnOneLine', separator: '\\' },
  { name: 'Mac', documents: '/Users/sam/Documents', separator: '/' },
];

for (const one of CASES) {
  for (const textSize of [100, 200]) {
    test(`${one.name} path at ${textSize}% text breaks between names and copies whole`, async ({ page }) => {
      const path = `${one.documents}${one.separator}Ligpit Vault`;
      await page.setViewportSize({ width: 1200, height: 780 });
      await openApp(page, { status: { state: 'noVault', vault: null }, textSize, documents: one.documents });
      const box = page.locator('.pathbox');
      await expect(box).toBeVisible();
      await expect(box).toHaveText(path);
      await page.evaluate(() => Promise.all(document.getAnimations().filter((a) => a.effect!.getTiming().iterations !== Infinity).map((a) => a.finished.catch(() => {}))));

      for (const width of [1200, 960]) {
        await page.setViewportSize({ width, height: width === 1200 ? 780 : 640 });
        await page.evaluate(() => new Promise((done) => requestAnimationFrame(() => requestAnimationFrame(done))));
        const found = await box.evaluate((el) => {
          const text = el.textContent!;
          const style = getComputedStyle(el);
          const contentWidth = el.clientWidth - parseFloat(style.paddingLeft) - parseFloat(style.paddingRight);
          const walker = document.createTreeWalker(el, NodeFilter.SHOW_TEXT);
          const nodes: Text[] = [];
          while (walker.nextNode()) nodes.push(walker.currentNode as Text);
          const range = document.createRange();
          const rects: DOMRect[] = [];
          for (const node of nodes) {
            for (let i = 0; i < node.length; i += 1) {
              range.setStart(node, i);
              range.setEnd(node, i + 1);
              rects.push(range.getBoundingClientRect());
            }
          }
          const breaks: number[] = [];
          for (let i = 1; i < rects.length; i += 1) {
            if (Math.abs(rects[i]!.top - rects[i - 1]!.top) > 1) breaks.push(i);
          }
          const measure = document.createElement('span');
          measure.style.cssText = `position:absolute;visibility:hidden;white-space:nowrap;font:${style.font};`;
          document.body.append(measure);
          const bad: string[] = [];
          for (const at of breaks) {
            const before = text[at - 1] ?? '';
            let start = at - 1;
            while (start > 0 && text[start - 1] !== '/' && text[start - 1] !== '\\') start -= 1;
            let end = at;
            while (end < text.length && text[end] !== '/' && text[end] !== '\\') end += 1;
            if (end < text.length && text[end] !== '/' && text[end] !== '\\') end += 1;
            const segment = text.slice(start, end);
            measure.textContent = segment;
            const wide = measure.getBoundingClientRect().width;
            if (!/[\\/]/.test(before) && wide <= contentWidth + 0.5) {
              bad.push(`inside "${segment}" (${wide.toFixed(1)} <= ${contentWidth.toFixed(1)}) after "${text.slice(Math.max(0, at - 6), at)}"`);
            }
          }
          measure.remove();
          const copyRange = document.createRange();
          copyRange.selectNodeContents(el);
          const selection = getSelection()!;
          selection.removeAllRanges();
          selection.addRange(copyRange);
          const copied = selection.toString();
          selection.removeAllRanges();
          const outside = [...rects].some((rect) => rect.left < el.getBoundingClientRect().left - 1 || rect.right > el.getBoundingClientRect().right + 1);
          return { text, breaks, bad, copied, outside, scroll: el.scrollWidth > el.clientWidth + 1 };
        });
        expect(found.text).toBe(path);
        expect(found.copied).toBe(path);
        expect(found.bad).toEqual([]);
        expect(found.outside).toBe(false);
        expect(found.scroll).toBe(false);
        expect(await layoutIssues(page)).toEqual([]);
        if (one.documents.includes('OneVeryLong')) {
          expect(found.breaks.length).toBeGreaterThan(0);
        }
      }
    });
  }
}
