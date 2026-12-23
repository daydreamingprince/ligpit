/* Paper, stamp and drawer, synthesised. Nothing plays until the visitor asks. */
export function sounds(button) {
  let ctx = null, on = false, noise = null;
  button.addEventListener('click', () => {
    on = !on;
    if (on && !ctx) {
      try {
        ctx = new AudioContext();
        noise = ctx.createBuffer(1, ctx.sampleRate, ctx.sampleRate);
        const d = noise.getChannelData(0);
        for (let i = 0; i < d.length; i++) d[i] = Math.random() * 2 - 1;
      } catch { ctx = null; on = false; }
    }
    ctx?.resume();
  });
  function burst(type, freq, q, level, attack, length, at = 0) {
    const t = ctx.currentTime + at;
    const src = ctx.createBufferSource(), f = ctx.createBiquadFilter(), g = ctx.createGain();
    src.buffer = noise;
    f.type = type; f.frequency.value = freq; f.Q.value = q;
    g.gain.setValueAtTime(0, t);
    g.gain.linearRampToValueAtTime(level, t + attack);
    g.gain.exponentialRampToValueAtTime(0.001, t + length);
    src.connect(f).connect(g).connect(ctx.destination);
    src.start(t, Math.random() * 0.5, length + 0.05);
  }
  function tone(from, to, level, length, at = 0) {
    const t = ctx.currentTime + at, o = ctx.createOscillator(), g = ctx.createGain();
    o.frequency.setValueAtTime(from, t);
    o.frequency.exponentialRampToValueAtTime(to, t + length);
    g.gain.setValueAtTime(level, t);
    g.gain.exponentialRampToValueAtTime(0.001, t + length);
    o.connect(g).connect(ctx.destination);
    o.start(t); o.stop(t + length + 0.02);
  }
  let last = 0;
  return {
    rustle(level = 1) {
      if (!on || !ctx || ctx.currentTime - last < 0.09) return;
      last = ctx.currentTime;
      for (let i = 0; i < 3; i++) burst('bandpass', 2200 + Math.random() * 2600, 0.8, 0.05 * level, 0.02, 0.12 + Math.random() * 0.1, i * 0.035);
    },
    thump() {
      if (!on || !ctx) return;
      tone(130, 46, 0.5, 0.22);
      burst('lowpass', 900, 0.7, 0.3, 0.004, 0.09);
    },
    drawer() {
      if (!on || !ctx) return;
      burst('lowpass', 520, 1.2, 0.09, 0.08, 0.2);
      tone(180, 90, 0.14, 0.09, 0.17);
    }
  };
}
