// The three sounds from the spec, section 19, made with Web Audio. No audio files.
export type SoundName = 'arrive' | 'filed';

let context: AudioContext | null = null;

function noise(ac: AudioContext, at: number, length: number, frequency: number, q: number, gain: number) {
  const buffer = ac.createBuffer(1, Math.ceil(ac.sampleRate * length), ac.sampleRate);
  const data = buffer.getChannelData(0);
  for (let i = 0; i < data.length; i += 1) data[i] = (Math.random() * 2 - 1) * Math.sin((Math.PI * i) / data.length);
  const source = ac.createBufferSource();
  const filter = ac.createBiquadFilter();
  const level = ac.createGain();
  source.buffer = buffer;
  filter.type = 'bandpass';
  filter.frequency.value = frequency;
  filter.Q.value = q;
  level.gain.value = gain;
  source.connect(filter).connect(level).connect(ac.destination);
  source.start(at);
}

function tone(ac: AudioContext, at: number, from: number, to: number, length: number, gain: number) {
  const oscillator = ac.createOscillator();
  const level = ac.createGain();
  oscillator.frequency.setValueAtTime(from, at);
  oscillator.frequency.exponentialRampToValueAtTime(to, at + length);
  level.gain.setValueAtTime(0.0001, at);
  level.gain.exponentialRampToValueAtTime(gain, at + 0.006);
  level.gain.exponentialRampToValueAtTime(0.0001, at + length);
  oscillator.connect(level).connect(ac.destination);
  oscillator.start(at);
  oscillator.stop(at + length + 0.02);
}

const RECIPES: Record<SoundName, (ac: AudioContext, t: number) => void> = {
  arrive: (ac, t) => {
    noise(ac, t, 0.05, 2600, 1.2, 0.12);
    tone(ac, t, 520, 380, 0.07, 0.05);
  },
  filed: (ac, t) => {
    tone(ac, t + 0.07, 230, 80, 0.11, 0.28);
    noise(ac, t + 0.07, 0.04, 900, 1.5, 0.18);
    noise(ac, t + 0.2, 0.17, 1600, 0.8, 0.09);
    tone(ac, t + 0.38, 140, 75, 0.12, 0.16);
  },
};

// Creating the AudioContext can block the main thread for hundreds of milliseconds, so it is
// never done at the moment of a stamp: only after a first click or key, when nothing is moving.
const RETRY_MS = 100;
const LATE_MS = 1500;
let allowed: () => boolean = () => false;
let opening: ReturnType<typeof setTimeout> | undefined;
/** A sound asked for before the device was open. It plays on opening if still timely. */
let waiting: { name: SoundName; at: number } | null = null;

const moving = () =>
  !!document.querySelector('.ghost') || (document.getAnimations?.().some((a) => a.playState === 'running') ?? false);

function play(name: SoundName) {
  try {
    if (context!.state === 'suspended') void context!.resume();
    RECIPES[name](context!, context!.currentTime + 0.005);
  } catch {
    // A machine without sound output still files papers.
  }
}

function open() {
  opening = undefined;
  if (context || typeof AudioContext === 'undefined' || !allowed()) return;
  if (moving()) {
    opening = setTimeout(open, RETRY_MS);
    return;
  }
  try {
    context = new AudioContext();
  } catch {
    return;
  }
  if (waiting && Date.now() - waiting.at < LATE_MS) play(waiting.name);
  else if (context.state === 'suspended') void context.resume();
  waiting = null;
}

function warm() {
  if (!context) opening ??= setTimeout(open, RETRY_MS);
}

/** Opens the sound device after the first click or key, while `soundOn` says sound is wanted. */
export function listenForSound(soundOn: () => boolean) {
  allowed = soundOn;
  window.addEventListener('pointerdown', warm, true);
  window.addEventListener('keydown', warm, true);
  return () => {
    window.removeEventListener('pointerdown', warm, true);
    window.removeEventListener('keydown', warm, true);
    clearTimeout(opening);
    opening = undefined;
  };
}

export function playSound(name: SoundName) {
  if (context) return play(name);
  waiting = { name, at: Date.now() };
  warm();
}
