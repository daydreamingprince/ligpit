'use strict';
// The page the phone sees. It loads nothing from outside and writes no style attributes.
(() => {
  const LIMIT = 20 * 1024 * 1024;

  /**
   * The one way a photo leaves the phone.
   * send(file, onProgress) resolves once the computer has the photo. onProgress gets 0 to 1,
   * counted from bytes really sent. It rejects with { reason }, one of
   * 'failed', 'tooLarge', 'notPicture', 'expired', 'closed', 'taken', 'full' or 'rescan'.
   * This stand-in sends nothing. The real one, send.js, sets window.ligpitSend before this script.
   */
  const standIn = (file, onProgress) =>
    new Promise((done) => {
      let part = 0;
      const step = setInterval(() => {
        part += 0.1;
        onProgress(Math.min(part, 1));
        if (part >= 1) {
          clearInterval(step);
          done();
        }
      }, 120);
    });
  const send = window.ligpitSend || standIn;

  // state: [lead, tip, first button, second button]
  const STATES = {
    ready: ['Lay the paper flat in good light, then take one photo.', 'Keep all four corners in view.', ['Take a photo', 'camera'], null],
    look: ['Can you read every word?', '', ['Use this photo', 'send'], ['Take it again', 'camera']],
    sending: ['Sending…', 'Keep this page open.', null, null],
    sent: ['It’s on your desk.', 'Look on your computer.', ['Take another', 'camera'], null],
    failed: ['That didn’t send.', 'Check the Wi-Fi and try again. Your photo is still here.', ['Try again', 'send'], ['Take it again', 'camera']],
    tooLarge: ['That photo is over 20 MB.', 'Take it again at a smaller size.', ['Take a photo', 'camera'], null],
    notPicture: ['That file is not a picture.', 'Take a photo of the paper instead.', ['Take a photo', 'camera'], null],
    expired: ['This code has expired.', 'Make a new code on your computer, then scan it.', null, null],
    closed: ['Ligpit is closed on your computer.', 'Open it, choose Snap with phone and scan the new code.', null, null],
    taken: ['Another phone is using this code.', 'Make a new code on your computer, then scan it.', null, null],
    full: ['This code has taken all it can.', 'Make a new code on your computer, then scan it.', null, null],
    rescan: ['Scan the code again.', 'Point your camera at the code on your computer.', null, null],
  };
  // Nothing more can be sent from this page.
  const OVER = ['expired', 'closed', 'taken', 'full', 'rescan'];

  const $ = (id) => document.getElementById(id);
  const camera = $('camera');
  const saved = $('saved');
  const canvas = $('photo');
  const bar = $('bar');
  let file = null;
  let actions = ['camera', null];
  let turn = 0;

  function show(state) {
    const [lead, tip, first, second] = STATES[state];
    document.body.dataset.state = state;
    $('lead').textContent = lead;
    $('tip').textContent = tip;
    $('tip').hidden = !tip;
    actions = [first && first[1], second && second[1]];
    [['first', first], ['second', second]].forEach(([id, button]) => {
      $(id).hidden = !button;
      if (button) $(id).textContent = button[0];
    });
    $('library').hidden = !(state === 'ready' || state === 'sent' || state === 'tooLarge' || state === 'notPicture');
    document.querySelector('.drawer').hidden = !first;
  }

  // Drawn on a canvas, so the page needs no permission to load pictures.
  async function draw(picture, mine) {
    const holder = canvas.parentElement;
    holder.classList.remove('blind');
    canvas.width = canvas.height = 1;
    try {
      const bitmap = await createImageBitmap(picture);
      if (mine !== turn) return;
      const scale = Math.min(1, 1200 / Math.max(bitmap.width, bitmap.height));
      canvas.width = Math.round(bitmap.width * scale);
      canvas.height = Math.round(bitmap.height * scale);
      canvas.getContext('2d').drawImage(bitmap, 0, 0, canvas.width, canvas.height);
      bitmap.close();
    } catch {
      if (mine === turn) holder.classList.add('blind');
    }
  }

  function chosen(input) {
    const picture = input.files && input.files[0];
    // The same picture can be chosen twice in a row.
    input.value = '';
    if (!picture) return;
    turn += 1;
    file = null;
    if (picture.type && !picture.type.startsWith('image/')) show('notPicture');
    else if (picture.size > LIMIT) show('tooLarge');
    else {
      file = picture;
      show('look');
      draw(picture, turn);
    }
    $('first').focus({ preventScroll: true });
  }

  async function deliver() {
    bar.value = 0;
    show('sending');
    try {
      await send(file, (part) => {
        bar.value = part;
      });
      $('when').textContent = new Date().toLocaleTimeString([], { hour: '2-digit', minute: '2-digit' });
      file = null;
      show('sent');
    } catch (error) {
      const reason = error && error.reason;
      show(Object.prototype.hasOwnProperty.call(STATES, reason) ? reason : 'failed');
    }
    if (!document.querySelector('.drawer').hidden) $('first').focus({ preventScroll: true });
  }

  function act(action) {
    if (action === 'camera') camera.click();
    else if (action === 'send' && file) deliver();
  }

  $('first').addEventListener('click', () => act(actions[0]));
  $('second').addEventListener('click', () => act(actions[1]));
  $('library').addEventListener('click', () => saved.click());
  camera.addEventListener('change', () => chosen(camera));
  saved.addEventListener('change', () => chosen(saved));
  show('ready');
  // Meet the computer at once, so its window can say the phone is connected. A failed send
  // is left for later: only a code that cannot be used changes what is on screen.
  if (window.ligpitHello) {
    window.ligpitHello().catch((error) => {
      if (OVER.includes(error && error.reason)) show(error.reason);
    });
  }
})();
