import { afterEach, describe, expect, it, vi } from 'vitest';
import { fake } from '../../dev/papers';
import { flight, TIMING } from './FilingAnimation';
import { buildPaper } from './paperModel';

const paper = () => {
  const p = fake(1, 'warranty');
  return buildPaper(p.view, p.suggestion, {}, false);
};

function setDesk() {
  document.body.innerHTML = '<div class="stage"><div class="sheet"></div></div><div class="cabinet"><div data-shelf="Warranties"></div></div>';
  const animate = vi.fn(() => ({ cancel: vi.fn(), onfinish: null as null | (() => void) }));
  Element.prototype.animate = animate as unknown as typeof Element.prototype.animate;
  return animate;
}

afterEach(() => {
  document.body.innerHTML = '';
  vi.unstubAllGlobals();
  delete (Element.prototype as { animate?: unknown }).animate;
});

describe('filing', () => {
  it('takes under half a second in three steps', () => {
    expect(TIMING.stamp + TIMING.hold + TIMING.drop).toBe(460);
  });

  it('stamps a copy with the drawer’s name, and can take it away again', () => {
    setDesk();
    const copy = flight(paper())!;
    expect(document.querySelector('.ghost .stamp')).toHaveTextContent(/^Warrantiesfiled \d{1,2} \w{3} \d{4}$/);
    expect(document.querySelector('.ghost')).toHaveAttribute('aria-hidden', 'true');
    copy.cancel();
    expect(document.querySelector('.ghost')).toBeNull();
  });

  it('is skipped with reduced motion', () => {
    const animate = setDesk();
    vi.stubGlobal('matchMedia', () => ({ matches: true }));
    expect(flight(paper())).toBeNull();
    expect(animate).not.toHaveBeenCalled();
    expect(document.querySelector('.ghost')).toBeNull();
  });
});
