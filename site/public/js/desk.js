/* The live desk. State changes first and instantly; motion only shows what already happened.
   Each paper is a single element that is moved, never copied, so fast input cannot duplicate it. */
(() => {
  'use strict';
  const $ = (s, r = document) => r.querySelector(s);
  const $$ = (s, r = document) => [...r.querySelectorAll(s)];
  const desk = $('#desk'), stage = $('#stage');
  const papers = $$('.paper', stage);
  const reduced = matchMedia('(prefers-reduced-motion: reduce)');
  const mac = /Mac|iPhone|iPad/.test(navigator.platform);
  const flights = new Map();
  let queue = [...papers], history = [], order = 10;

  const title = p => p.dataset.name;
  const drawer = shelf => $(`.drawer[data-shelf="${shelf}"]`, desk);
  const say = text => { const l = $('#live'); l.textContent = ''; l.textContent = text; };
  const sentence = p => $(`.note-for[data-for="${p.dataset.id}"] .sentence`).textContent;

  function render() {
    const top = queue[0];
    queue.forEach((p, i) => { p.dataset.slot = i; });
    $$('.note-for').forEach(n => { n.hidden = !top || n.dataset.for !== top.dataset.id; });
    $('#waiting').textContent = queue.length;
    $$('.drawer', desk).forEach(d => {
      const filed = history.filter(p => p.dataset.shelf === d.dataset.shelf);
      d.classList.toggle('goes', !!top && top.dataset.shelf === d.dataset.shelf);
      d.classList.toggle('has', filed.length > 0);
      $('em', d).textContent = filed.length;
      $('.last', d).textContent = filed.length ? title(filed[filed.length - 1]) : '';
    });
  }

  function finished(on) {
    const done = $('#done'), fan = $('#fan');
    desk.classList.toggle('clear', on);
    done.hidden = !on;
    done.classList.toggle('in', on && !reduced.matches);
    fan.replaceChildren(...(on ? history.map(p => {
      const figure = document.createElement('figure'), copy = p.cloneNode(true), caption = document.createElement('figcaption');
      copy.removeAttribute('data-slot');
      copy.style.zIndex = '';
      figure.className = [...p.classList].find(c => c.startsWith('p-'));
      caption.textContent = p.dataset.shelf;
      figure.append(copy, caption);
      return figure;
    }) : []));
  }

  /* stamp, hold, then into the drawer: 90 + 70 + 300 ms */
  function fly(p, from) {
    const d = drawer(p.dataset.shelf), front = $('.front', d);
    const arrive = () => { d.classList.remove('got'); void d.offsetWidth; d.classList.add('got'); };
    if (reduced.matches) return;
    const s = stage.getBoundingClientRect(), f = front.getBoundingClientRect();
    const scale = Math.min((f.width - 24) / p.offsetWidth, (f.height - 18) / p.offsetHeight, 0.34);
    const dx = f.left + f.width / 2 - (s.left + s.width / 2);
    const inside = f.top + f.height / 2 - (s.top + s.height / 2);
    const above = f.top - (s.top + s.height / 2) - p.offsetHeight * scale * 0.2;
    const at = (x, y, k, turn) => `translate(-50%,-50%) translate(${x}px,${y}px) rotate(${turn}deg) scale(${k})`;
    const show = { opacity: 1, visibility: 'visible', zIndex: ++order };
    const flight = p.animate([
      { offset: 0, transform: from, ...show },
      { offset: 0.2, transform: at(0, 4, 0.988, -0.8), ...show },
      { offset: 0.35, transform: at(0, 0, 1, -0.8), easing: 'cubic-bezier(.45,0,.2,1)', ...show },
      { offset: 0.82, transform: at(dx, above, scale, 2), ...show },
      { offset: 0.96, transform: at(dx, inside, scale, 0), ...show },
      { offset: 1, transform: at(dx, inside, scale, 0), ...show, opacity: 0 }
    ], { duration: 460 });
    const stamp = $('.stamp', p).animate([
      { opacity: 0, transform: 'translate(-50%,-50%) rotate(-11deg) scale(1.4)', easing: 'cubic-bezier(.3,.7,.4,1)' },
      { opacity: 1, transform: 'translate(-50%,-50%) rotate(-11deg) scale(1)' }
    ], { duration: 90, fill: 'forwards' });
    flights.set(p, [flight, stamp]);
    flight.onfinish = () => { stop(p); arrive(); };
  }
  function stop(p) {
    (flights.get(p) || []).forEach(a => a.cancel());
    flights.delete(p);
  }

  function slip(text, shelf, late = false) {
    const el = $('#slip');
    el.classList.remove('on', 'late');
    void el.offsetWidth;
    el.classList.toggle('late', late && !reduced.matches);
    $('#slip-msg').textContent = text;
    $('#undo').hidden = !history.length;
    el.classList.add('on');
    const d = drawer(shelf), box = desk.getBoundingClientRect(), r = d.getBoundingClientRect(), w = el.offsetWidth;
    el.style.left = `${Math.max(12, Math.min(r.left + r.width / 2 - box.left - w / 2, box.width - w - 12))}px`;
  }

  function file() {
    const p = queue[0];
    if (!p) return;
    const inSay = $('#say').contains(document.activeElement);
    const from = getComputedStyle(p).transform;
    queue.shift();
    history.push(p);
    $('#cue')?.remove();
    p.dataset.slot = 'away';
    render();
    fly(p, from);
    sound();
    const shelf = p.dataset.shelf;
    if (!queue.length) {
      finished(true);
      if (inSay) $('#again').focus({ preventScroll: true });
    }
    slip(`Filed in ${shelf}.`, shelf, true);
    say(`Filed ${title(p)} in ${shelf}. ${queue.length ? `Next: ${sentence(queue[0])}` : 'All four are put away.'}`);
  }

  function undo() {
    const p = history.pop();
    if (!p) return;
    const inHidden = [$('#undo'), $('#again')].includes(document.activeElement);
    stop(p);
    queue.unshift(p);
    finished(false);
    render();
    slip('Put back on your desk.', p.dataset.shelf);
    say(`Put ${title(p)} back on the desk.`);
    if (inHidden) $('#file').focus({ preventScroll: true });
  }

  function again() {
    papers.forEach(stop);
    queue = [...papers];
    history = [];
    finished(false);
    render();
    $('#slip').classList.remove('on');
    say(`Four papers are back on the desk. ${sentence(queue[0])}`);
    $('#file').focus({ preventScroll: true });
  }

  /* sound: only after the visitor turns it on; the recipe is the app's "filed" sound */
  let audio, loud = false;
  function noise(t, length, frequency, q, gain) {
    const buffer = audio.createBuffer(1, Math.ceil(audio.sampleRate * length), audio.sampleRate), data = buffer.getChannelData(0);
    for (let i = 0; i < data.length; i++) data[i] = (Math.random() * 2 - 1) * Math.sin(Math.PI * i / data.length);
    const source = audio.createBufferSource(), filter = audio.createBiquadFilter(), level = audio.createGain();
    source.buffer = buffer; filter.type = 'bandpass'; filter.frequency.value = frequency; filter.Q.value = q; level.gain.value = gain;
    source.connect(filter).connect(level).connect(audio.destination);
    source.start(t);
  }
  function tone(t, from, to, length, gain) {
    const o = audio.createOscillator(), level = audio.createGain();
    o.frequency.setValueAtTime(from, t);
    o.frequency.exponentialRampToValueAtTime(to, t + length);
    level.gain.setValueAtTime(0.0001, t);
    level.gain.exponentialRampToValueAtTime(gain, t + 0.006);
    level.gain.exponentialRampToValueAtTime(0.0001, t + length);
    o.connect(level).connect(audio.destination);
    o.start(t);
    o.stop(t + length + 0.02);
  }
  function sound() {
    if (!loud || !audio) return;
    if (audio.state === 'suspended') audio.resume();
    const t = audio.currentTime + 0.005;
    tone(t + 0.07, 230, 80, 0.11, 0.28); noise(t + 0.07, 0.04, 900, 1.5, 0.18);
    noise(t + 0.2, 0.17, 1600, 0.8, 0.09); tone(t + 0.38, 140, 75, 0.12, 0.16);
  }
  $('#sound').addEventListener('click', () => {
    loud = !loud;
    if (loud && !audio) { try { audio = new AudioContext(); } catch { loud = false; } }
    $('#sound span').textContent = loud ? 'Turn sound off' : 'Turn sound on';
    $('#sound-icon').setAttribute('d', loud ? 'M3 6h2l3-3v10l-3-3H3zM11 5.5c1.3 1.4 1.3 3.6 0 5' : 'M3 6h2l3-3v10l-3-3H3zM10.5 6l4 4M14.5 6l-4 4');
    sound();
  });

  $('#file').addEventListener('click', file);
  $('#undo').addEventListener('click', undo);
  $('#again').addEventListener('click', again);
  stage.addEventListener('click', e => {
    const top = queue[0];
    if (!top) return;
    /* The middle of the desk always means the top paper, even while it is still sliding there,
       so quick clicks and taps are never lost. */
    const s = stage.getBoundingClientRect();
    if (Math.abs(e.clientX - s.left - s.width / 2) <= top.offsetWidth / 2 &&
        Math.abs(e.clientY - s.top - s.height / 2) <= top.offsetHeight / 2) return file();
    const p = e.target.closest('.paper');
    if (!p || !queue.includes(p)) return;
    if (p === top) return file();
    queue = [p, ...queue.filter(x => x !== p)];
    render();
    say(sentence(p));
  });

  /* Enter files only when nothing else wants it: never on a link or button, never while held,
     and never once the desk has been scrolled away. */
  const deskInView = () => {
    const r = stage.getBoundingClientRect();
    return Math.min(r.bottom, innerHeight) - Math.max(r.top, 0) > r.height / 2;
  };
  /* The top desk's keys belong to the top desk: not while typing, and not while a later section is in use. */
  const deskHasKeys = e => !e.target.closest?.('input,select,textarea,[contenteditable]') &&
    (e.target === document.body || e.target === document.documentElement || !!e.target.closest?.('.screen, .bar')) && deskInView();
  addEventListener('keydown', e => {
    if (e.key === 'Enter' && e.repeat) { e.preventDefault(); return; }
    if (e.defaultPrevented || e.altKey || e.shiftKey) return;
    if ((e.metaKey || e.ctrlKey) && e.key.toLowerCase() === 'z') {
      if (history.length && deskHasKeys(e)) { e.preventDefault(); undo(); }
      return;
    }
    if (e.key !== 'Enter' || e.metaKey || e.ctrlKey || e.target.closest?.('a,button,summary')) return;
    if (queue.length && deskHasKeys(e)) { e.preventDefault(); file(); }
  });
  addEventListener('resize', () => { papers.forEach(stop); $('#slip').classList.remove('on'); });

  $('#undo-key').textContent = mac ? '⌘Z' : 'Ctrl Z';
  $('#sound').hidden = $('#acts').hidden = $('#hint').hidden = $('#cue').hidden = false;
  render();
})();
