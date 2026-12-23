/* Runs before the page is drawn: choose the film or the still desk, so nothing jumps later. */
(() => {
  const root = document.documentElement;
  let gl = null;
  try { gl = document.createElement('canvas').getContext('webgl2', { failIfMajorPerformanceCaveat: true }); } catch { /* no WebGL */ }
  root.classList.add(gl && !matchMedia('(prefers-reduced-motion: reduce)').matches ? 'film' : 'still');
  gl?.getExtension('WEBGL_lose_context')?.loseContext();
  /* a reload comes back where the visitor was: a finished opening is short, so it is made short first */
  if (root.classList.contains('film')) {
    history.scrollRestoration = 'manual';
    const saved = history.state?.ligpit;
    if (saved?.done) root.classList.add('film-over');
    if (saved?.y) addEventListener('DOMContentLoaded', () => { if (!window.ligpitPlaced) scrollTo({ top: saved.y, behavior: 'instant' }); });
  }
  /* if the film's script never arrives, show the still desk rather than an empty stage */
  addEventListener('load', () => {
    if (!window.ligpitFilm && root.classList.contains('film')) root.classList.replace('film', 'still');
  });
})();
