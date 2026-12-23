// Shows your own system first. It is worked out here from what the browser says about itself; nothing is sent anywhere.
// Without this script both systems are simply on the page.
(() => {
  const html = document.documentElement;
  const ua = navigator.userAgent;
  // a phone, or an iPad calling itself a Mac, is not the computer Ligpit is going on
  const handheld = /iPhone|iPad|Android|Mobi/.test(ua) || (/Macintosh/.test(ua) && navigator.maxTouchPoints > 1);
  const found = handheld ? 'none' : /Macintosh/.test(ua) ? 'mac' : /Windows/.test(ua) ? 'windows' : 'none';
  const asked = () => ({ '#mac': 'mac', '#windows': 'windows' })[location.hash];
  html.dataset.found = found;

  const show = os => {
    if (os !== 'none') html.dataset.os = os;
    for (const a of document.querySelectorAll('.pick a')) {
      if (a.hash === '#' + os) a.setAttribute('aria-current', 'true');
      else a.removeAttribute('aria-current');
    }
  };
  if (asked() || found !== 'none') html.dataset.os = asked() || found;

  document.addEventListener('DOMContentLoaded', () => {
    show(html.dataset.os || 'none');
    for (const a of document.querySelectorAll('.pick a')) a.addEventListener('click', event => {
      event.preventDefault();
      show(a.hash.slice(1));
      history.replaceState(null, '', a.hash);
    });
  });
  addEventListener('hashchange', () => asked() && show(asked()));
})();
