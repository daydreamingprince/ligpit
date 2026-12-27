/* The smaller things to do further down the page. Native controls; nothing here listens to the whole window. */
(() => {
  'use strict';
  const $ = (s, r = document) => r.querySelector(s);
  const $$ = (s, r = document) => [...r.querySelectorAll(s)];
  const el = (tag, cls, text) => {
    const e = document.createElement(tag);
    if (cls) e.className = cls;
    if (text !== undefined) e.textContent = text;
    return e;
  };

  /* ---- it reads, you check: the name follows the words ---- */
  const item = $('#f-item'), store = $('#f-store'), shelf = $('#f-shelf'), swap = $('#f-swap'), check = $('#check'), mine = $('#mine'), yearMine = $('#yr-mine');
  const dates = [['4 Mar 2026', '2026-03-04'], ['3 Apr 2026', '2026-04-03']];
  let reading = 0;
  /* the same clean-up the app plans: no characters a file system would refuse */
  const slug = s => s.normalize('NFC').replace(/&/g, 'and').replace(/[<>:"/\\|?*,\u0000-\u001f]/g, '').trim().replace(/\s+/g, '-').replace(/^\.+|\.+$/g, '');
  const breakable = (node, text) => node.replaceChildren(...text.split(/(?<=[_/])/).flatMap(part => [part, document.createElement('wbr')]));

  function name() {
    const what = [slug(item.value).toLowerCase(), 'receipt'].filter(Boolean).join('-');
    const file = [dates[reading][1], slug(store.value), what].filter(Boolean).join('_') + '.jpg';
    breakable($('#f-name'), `${shelf.value}/2026/${file}`);
    breakable(mine, file);
    breakable(yearMine, file);
    const target = $(`.vault details[data-shelf="${shelf.value}"] ul`);
    if (mine.parentNode !== target) target.append(mine);
  }
  for (const field of [item, store]) {
    field.readOnly = false;
    const fit = () => { field.size = Math.max(4, (field.value || field.placeholder).length); };
    field.addEventListener('input', () => { fit(); name(); });
    field.addEventListener('keydown', e => { if (e.key === 'Enter' && !e.isComposing) field.blur(); });
  }
  shelf.disabled = swap.disabled = false;
  shelf.addEventListener('change', () => { $('#f-pick').className = `pick p-${shelf.value.toLowerCase()}`; name(); });
  swap.addEventListener('click', () => {
    reading = 1 - reading;
    $('#f-date').textContent = dates[reading][0];
    $('#f-date').classList.add('sure');
    swap.textContent = dates[1 - reading][0];
    swap.setAttribute('aria-label', `Use ${dates[1 - reading][0]} instead`);
    name();
  });
  /* point at the place on the paper each word was read from */
  for (const [node, word] of [[item, 'item'], [store, 'store'], [swap, 'date'], [$('#f-date'), 'date']]) {
    for (const [on, off] of [['focus', 'blur'], ['pointerenter', 'pointerleave']]) {
      node.addEventListener(on, () => check.classList.add(`on-${word}`));
      node.addEventListener(off, () => { if (document.activeElement !== node) check.classList.remove(`on-${word}`); });
    }
  }

  /* ---- the receipt has a dollar sign and no currency: asked once, as the app does ---- */
  const cur = $('#f-cur'), curs = $('#f-curs'), amount = $('#f-amount');
  cur.disabled = false;
  cur.addEventListener('click', () => {
    curs.hidden = !curs.hidden;
    cur.setAttribute('aria-expanded', !curs.hidden);
    if (!curs.hidden) $('[data-code="USD"]', curs).focus({ preventScroll: true });
  });
  $$('button', curs).forEach(b => b.addEventListener('click', () => {
    const { code, sign } = b.dataset;
    const shown = sign + '73.03';
    $$('button', curs).forEach(o => o.setAttribute('aria-pressed', o === b));
    amount.textContent = shown;
    cur.textContent = code;
    cur.setAttribute('aria-label', `${code}. Change`);
    $('#f-note').textContent = `Ligpit remembers ${code} for ${store.value.trim() || 'this shop'}.`;
    curs.hidden = true;
    cur.setAttribute('aria-expanded', 'false');
    cur.focus({ preventScroll: true });
    tell('ligpit:amount', { shown, code });
  }));
  for (const [on, off] of [['focus', 'blur'], ['pointerenter', 'pointerleave']]) {
    cur.addEventListener(on, () => check.classList.add('on-amount'));
    cur.addEventListener(off, () => { if (document.activeElement !== cur) check.classList.remove('on-amount'); });
  }

  /* ---- found again: search the words that are really on the made-up pages ---- */
  const q = $('#q'), results = $('#results'), shown = $('#shown');
  const linesOf = svg => {
    const rows = new Map();
    $$('text', svg).forEach(t => {
      const key = t.parentNode === svg ? t.getAttribute('y') : t;
      rows.set(key, [rows.get(key), t.textContent.replace(/\s+/g, ' ')].filter(Boolean).join('  '));
    });
    return [...rows.values()];
  };
  const paper = (name, where, svg) => ({ name, where, svg, lines: linesOf(svg) });
  const fromDesk = id => $(`.stage .paper[data-id="${id}"] > svg`);
  const library = [
    paper('Water bill', 'Bills / 2026', fromDesk('b')),
    paper('Groceries receipt', 'Receipts / 2026', fromDesk('r')),
    paper('Hedge trimmer warranty', 'Warranties / 2026', fromDesk('w')),
    paper('Resident pass', 'IDs / 2022', fromDesk('i')),
    paper('Paint receipt', 'Receipts / 2026', $('#check-paper svg')),
    ...$$('.found template').map(t => paper(t.dataset.name, t.dataset.where, t.content.querySelector('svg')))
  ];
  const marked = (text, needle) => {
    const out = el('span', 'snip'), at = text.toLowerCase().indexOf(needle);
    /* start on a whole word: the next one after the cut, or else the word the cut fell in */
    let from = Math.max(0, at - 18);
    if (from && text[from - 1] !== ' ') {
      const next = text.indexOf(' ', from);
      from = next >= 0 && next < at ? next + 1 : text.lastIndexOf(' ', from) + 1;
    }
    out.append((from ? '…' : '') + text.slice(from, at), el('mark', '', text.slice(at, at + needle.length)), text.slice(at + needle.length));
    return out;
  };
  const copy = svg => {
    const c = svg.cloneNode(true);
    $$('.hl', c).forEach(h => h.remove());
    return c;
  };

  /* the room, when there is one, shows the same things */
  const tell = (type, detail) => { window.ligpitSaid = { ...window.ligpitSaid, [type]: detail }; dispatchEvent(new CustomEvent(type, { detail })); };

  /* draw the page large, with a marker stroke behind each match */
  function show(p, needle) {
    tell('ligpit:found', { svg: p.svg, needle, where: p.where });
    const svg = copy(p.svg);
    shown.replaceChildren(svg);
    if (!needle || !shown.getClientRects().length) return; /* hidden while the room shows it */
    $$('text', svg).forEach(t => {
      t.textContent = t.textContent.replace(/\s+/g, ' ');
      const text = t.textContent.toLowerCase();
      for (let at = text.indexOf(needle); at >= 0; at = text.indexOf(needle, at + needle.length)) {
        const box = t.getBBox(), start = t.getStartPositionOfChar(at), mark = document.createElementNS('http://www.w3.org/2000/svg', 'rect');
        /* light words sit on dark bands: underline them, so they stay readable */
        const light = /^#[EF]/i.test(t.getAttribute('fill'));
        mark.setAttribute('class', light ? 'found-mark under' : 'found-mark');
        mark.setAttribute('x', start.x - 1);
        mark.setAttribute('y', light ? box.y + box.height - 2 : box.y);
        mark.setAttribute('width', t.getSubStringLength(at, needle.length) + 1.5);
        mark.setAttribute('height', light ? 4 : box.height);
        t.before(mark);
      }
    });
  }

  const upright = matchMedia('(max-aspect-ratio:19/20)');
  upright.addEventListener('change', () => search());
  function search() {
    const needle = q.value.trim().replace(/\s+/g, ' ').toLowerCase();
    const names = needle ? library.filter(p => p.name.toLowerCase().includes(needle)) : [];
    const inside = needle ? library.filter(p => !names.includes(p) && p.lines.some(l => l.toLowerCase().includes(needle))) : [];
    const rows = [];
    let first;
    /* on a slip in the room only whole results are shown, and never a list to scroll within it */
    let room = !/\b(film|still)\b/.test(document.documentElement.className) ? Infinity : upright.matches ? 2 : 3;
    const group = (title, all) => {
      const list = all.slice(0, room);
      room -= list.length;
      if (!list.length) return;
      rows.push(el('li', 'group', title));
      list.forEach(p => {
        const li = el('li'), button = el('button', 'hit'), mini = el('span', 'mini'), words = el('span', 't');
        button.type = 'button';
        mini.append(copy(p.svg));
        words.append(el('b', '', p.name), el('small', '', p.where));
        const line = needle && p.lines.find(l => l.toLowerCase().includes(needle));
        if (line) words.append(marked(line, needle));
        button.append(mini, words);
        const choose = () => {
          $$('.hit', results).forEach(h => h.setAttribute('aria-pressed', h === button));
          show(p, needle);
        };
        button.addEventListener('click', choose);
        button.setAttribute('aria-pressed', 'false');
        first ||= choose;
        li.append(button);
        rows.push(li);
      });
    };
    if (needle) { group('Names', names); group('Words inside', inside); } else group('Recent', library.slice(0, 4));
    const more = (needle ? names.length + inside.length : 0) - rows.filter(r => r.querySelector('.hit')).length;
    if (more > 0) rows.push(el('li', 'none', `And ${more} more. Another word narrows it down.`));
    if (!rows.length) rows.push(el('li', 'none', `No files match “${q.value.trim()}”. Try fewer words, or part of a name.`));
    results.replaceChildren(...rows);
    results.scrollTop = 0;
    if (first) first(); else { shown.replaceChildren(); tell('ligpit:found', null); }
    const n = names.length + inside.length;
    $('#q-status').textContent = needle ? `${n} ${n === 1 ? 'paper' : 'papers'} found` : '';
  }
  q.readOnly = false;
  q.addEventListener('input', search);
  $('#tries').hidden = false;
  $$('#tries button').forEach(b => b.addEventListener('click', () => { q.value = b.textContent; search(); }));
  /* measure text only once the fonts are in */
  document.fonts.ready.then(search);

  /* ---- the folders: pull a year forward ---- */
  const years = {
    2026: ['2026-12-18_Fennel-and-Rye_groceries-receipt.jpg', null],
    2025: ['2025-11-02_Meridian-Water_water-bill.pdf', '2025-06-14_Fennel-and-Rye_groceries-receipt.jpg'],
    2024: ['2024-03-04_Quay-Hardware_ladder-receipt.jpg'],
    2023: ['2023-09-21_Harbourside_kettle-receipt.jpg']
  };
  const yearList = $('#yr-files');
  let opened = '2026';
  const line = name => { const li = el('li'); breakable(li, name); return li; };
  function year(y) {
    opened = y;
    $('#yr').textContent = y;
    $('#yr-drawer').textContent = shelf.value;
    /* Receipts has a few years behind it; the other drawers hold what the made-up desk put in them */
    const names = shelf.value === 'Receipts' ? years[y]
      : $$(`.vault details[data-shelf="${shelf.value}"] li`).filter(li => li !== mine && li.textContent.startsWith(y)).map(li => li.textContent);
    if (y === '2026' && shelf.value !== 'Receipts') names.push(null);
    yearList.replaceChildren(...(names.length ? names.map(n => n === null ? yearMine : line(n)) : [el('li', 'none', `Nothing from ${y} in this drawer.`)]));
    $$('.years button').forEach(b => b.setAttribute('aria-pressed', b.textContent === y));
    tell('ligpit:year', { year: y });
  }
  shelf.addEventListener('change', () => { tell('ligpit:shelf', { shelf: shelf.value }); year(opened); });
  $$('.years button').forEach(b => b.addEventListener('click', () => year(b.textContent)));

  /* ---- the calendar page ---- */
  const due = [
    ['Dec', '29', 'Water bill, Meridian Water', 'Due 29 Dec 2026', 'b'],
    ['Jan', '17', 'Resident pass, Valley of Nowhere', 'Runs out 17 Jan 2027', 'i']
  ];
  let done = 0;
  const doneButton = $('#cal-done'), undoButton = $('#cal-undo');
  function calendar(message) {
    const [month, day, title, when] = due[done] || ['', '', 'Nothing else due.', 'Reminders you add to papers show up here.'];
    $('#cal-m').textContent = month;
    $('#cal-d').textContent = day;
    $('#cal-t').textContent = title;
    $('#cal-s').textContent = when + (done === 0 ? ', and 1 more coming up' : '');
    doneButton.hidden = done === due.length;
    undoButton.hidden = !done;
    $('#cal-msg').textContent = message;
    pinned();
    const leaf = $('#cal .leaf');
    leaf.classList.remove('torn');
    void leaf.offsetWidth;
    leaf.classList.add('torn');
  }
  const pinned = () => tell('ligpit:calendar', { done, paper: due[done] ? fromDesk(due[done][4]) : null, papers: due.map(d => fromDesk(d[4])) });
  pinned();
  doneButton.hidden = false;
  doneButton.addEventListener('click', () => { done++; calendar('Marked done.'); if (doneButton.hidden) undoButton.focus(); });
  undoButton.addEventListener('click', () => { done--; calendar('Put back.'); if (undoButton.hidden) doneButton.focus(); });
})();

/* at the very end of the desk: a note to stamp, if you care to */
{
  const stamp = document.querySelector('#stamper'), mark = document.querySelector('#salamat');
  if (stamp) {
    stamp.hidden = false;
    stamp.addEventListener('click', () => {
      mark.textContent = '';
      mark.classList.remove('down');
      void mark.offsetWidth;
      mark.textContent = 'Salamat';
      mark.classList.add('down');
      dispatchEvent(new Event('ligpit:thump'));
    });
  }
}
