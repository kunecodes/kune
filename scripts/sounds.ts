#!/usr/bin/env bun
// Synthesizes the notification sounds into assets/sounds/.
// Usage: bun scripts/sounds.ts

import { mkdir } from "node:fs/promises";
import { join } from "node:path";

const RATE = 48000;
const PEAK_CEILING = 10 ** (-2 / 20);

type Stereo = [Float64Array, Float64Array];
type Partial = { ratio: number; gain: number; decay: number };
type Note = { at: number; hz: number; gain?: number; pan?: number; decay?: number };
type Voice = {
  partials: Partial[];
  attack: number;
  // Cents the second copy of each partial is off by; 0 for a single copy.
  detune: number;
  // How far above the note it starts, and how fast it falls to it.
  bend: { ratio: number; time: number };
  strike: { gain: number; hz: number; decay: number };
  room: { wet: number; length: number; cutoff: number };
};

const mallet: Voice = {
  partials: [
    { ratio: 1, gain: 1, decay: 0.2 },
    { ratio: 2, gain: 0.16, decay: 0.13 },
    { ratio: 3.93, gain: 0.2, decay: 0.055 },
    { ratio: 9.4, gain: 0.035, decay: 0.02 },
  ],
  attack: 0.002,
  detune: 0,
  bend: { ratio: 1, time: 0.01 },
  strike: { gain: 0.16, hz: 1100, decay: 0.007 },
  room: { wet: 0.16, length: 0.45, cutoff: 3800 },
};

const D4 = 293.66, F4 = 349.23, A4 = 440, B4 = 493.88, D5 = 587.33, E5 = 659.26;
const FS5 = 739.99, A5 = 880, B5 = 987.77, CS6 = 1108.73;

const events: Record<string, { lufs: number; notes: Note[] }> = {
  // Up a fourth onto the home note, the two sides meeting in the middle.
  done: {
    lufs: -20,
    notes: [
      { at: 0, hz: A4, pan: -0.5, gain: 0.8, decay: 0.7 },
      { at: 0.115, hz: D5 },
      { at: 0.115, hz: A5, gain: 0.38 },
    ],
  },
  // A knock, then up to an open fifth that doesn't settle.
  approval: {
    lufs: -18,
    notes: [
      { at: 0, hz: E5, pan: -0.3, gain: 0.85, decay: 0.5 },
      { at: 0.125, hz: E5, pan: -0.3, gain: 0.85, decay: 0.5 },
      { at: 0.25, hz: B5, pan: 0.3, gain: 0.8 },
    ],
  },
  // One wide step up, like the end of a spoken question.
  question: {
    lufs: -19,
    notes: [
      { at: 0, hz: E5, pan: -0.25, gain: 0.8, decay: 0.55 },
      { at: 0.15, hz: CS6, pan: 0.25, gain: 0.75 },
    ],
  },
  // Down and darker, onto a low minor third.
  failed: {
    lufs: -20,
    notes: [
      { at: 0, hz: A4, pan: -0.2, gain: 0.85, decay: 0.8 },
      { at: 0.17, hz: F4, pan: 0.2, gain: 0.75, decay: 1.15 },
      { at: 0.17, hz: D4, gain: 0.8, decay: 1.25 },
    ],
  },
  // A call from one side and its answer from the other.
  pairing: {
    lufs: -18,
    notes: [
      { at: 0, hz: A4, pan: -0.65, decay: 0.6 },
      { at: 0.1, hz: E5, pan: -0.65, gain: 0.85, decay: 0.8 },
      { at: 0.34, hz: B4, pan: 0.65, decay: 0.6 },
      { at: 0.44, hz: FS5, pan: 0.65, gain: 0.85 },
    ],
  },
};

// Seeded, so a sound only changes when its recipe does.
function noise(seed: number) {
  let state = seed >>> 0;
  return () => {
    state = (state + 0x6d2b79f5) >>> 0;
    let t = Math.imul(state ^ (state >>> 15), 1 | state);
    t = (t + Math.imul(t ^ (t >>> 7), 61 | t)) ^ t;
    return ((t ^ (t >>> 14)) >>> 0) / 2147483648 - 1;
  };
}

function fft(re: Float64Array, im: Float64Array, inverse: boolean) {
  const n = re.length;
  for (let i = 1, j = 0; i < n; i++) {
    let bit = n >> 1;
    for (; j & bit; bit >>= 1) j ^= bit;
    j ^= bit;
    if (i < j) {
      [re[i], re[j]] = [re[j], re[i]];
      [im[i], im[j]] = [im[j], im[i]];
    }
  }
  for (let size = 2; size <= n; size <<= 1) {
    const half = size >> 1;
    const step = ((inverse ? 2 : -2) * Math.PI) / size;
    for (let k = 0; k < half; k++) {
      const c = Math.cos(step * k), s = Math.sin(step * k);
      for (let a = k; a < n; a += size) {
        const b = a + half;
        const x = re[b] * c - im[b] * s, y = re[b] * s + im[b] * c;
        re[b] = re[a] - x;
        im[b] = im[a] - y;
        re[a] += x;
        im[a] += y;
      }
    }
  }
  if (inverse) for (let i = 0; i < n; i++) (re[i] /= n), (im[i] /= n);
}

function convolve(signal: Float64Array, impulse: Float64Array): Float64Array {
  let n = 1;
  while (n < signal.length + impulse.length) n <<= 1;
  const ar = new Float64Array(n), ai = new Float64Array(n);
  const br = new Float64Array(n), bi = new Float64Array(n);
  ar.set(signal);
  br.set(impulse);
  fft(ar, ai, false);
  fft(br, bi, false);
  for (let i = 0; i < n; i++) {
    const r = ar[i] * br[i] - ai[i] * bi[i];
    ai[i] = ar[i] * bi[i] + ai[i] * br[i];
    ar[i] = r;
  }
  fft(ar, ai, true);
  return ar.slice(0, signal.length);
}

function roomImpulse({ length, cutoff }: Voice["room"], seed: number): Float64Array {
  const impulse = new Float64Array(Math.round(length * RATE));
  const random = noise(seed);
  const delay = Math.round(0.008 * RATE);
  let low = 0, energy = 0;
  for (let i = delay; i < impulse.length; i++) {
    const t = (i - delay) / RATE;
    const k = 1 - Math.exp((-2 * Math.PI * cutoff * Math.exp((-1.5 * t) / length)) / RATE);
    low += k * (random() - low);
    impulse[i] = low * Math.exp((-6.9 * t) / length) * Math.min(1, t / 0.004);
    energy += impulse[i] ** 2;
  }
  return impulse.map((v) => v / Math.sqrt(energy));
}

function play(out: Stereo, voice: Voice, note: Note, seed: number) {
  const start = Math.round(note.at * RATE);
  const angle = (((note.pan ?? 0) + 1) * Math.PI) / 4;
  const gains = [Math.cos(angle), Math.sin(angle)];
  const gain = note.gain ?? 1;
  const random = noise(seed);
  const copies = voice.detune ? [-voice.detune / 2, voice.detune / 2] : [0];
  const phases = voice.partials.map(() => copies.map(() => 0));
  let low = 0;

  for (let i = start; i < out[0].length; i++) {
    const t = (i - start) / RATE;
    const attack = t < voice.attack ? 0.5 - 0.5 * Math.cos((Math.PI * t) / voice.attack) : 1;
    const bend = 1 + (voice.bend.ratio - 1) * Math.exp(-t / voice.bend.time);
    let sample = 0;
    voice.partials.forEach((partial, p) => {
      const level = partial.gain * Math.exp(-t / (partial.decay * (note.decay ?? 1)));
      copies.forEach((cents, c) => {
        sample += (Math.sin(phases[p][c]) * level) / copies.length;
        phases[p][c] += (2 * Math.PI * note.hz * partial.ratio * bend * 2 ** (cents / 1200)) / RATE;
      });
    });
    low += (1 - Math.exp((-2 * Math.PI * voice.strike.hz) / RATE)) * (random() - low);
    sample += low * voice.strike.gain * Math.exp(-t / voice.strike.decay) * 3;
    for (const side of [0, 1]) out[side][i] += sample * attack * gain * gains[side];
  }
}

// ITU-R BS.1770 K-weighting at 48 kHz, as the loudest 400 ms.
function loudness(sound: Stereo): number {
  const filters = [
    [1.53512485958697, -2.69169618940638, 1.19839281085285, -1.69065929318241, 0.73248077421585],
    [1, -2, 1, -1.99004745483398, 0.99007225036621],
  ];
  const window = Math.round(0.4 * RATE);
  const power = new Float64Array(sound[0].length + window);
  for (const channel of sound) {
    let data = channel;
    for (const [b0, b1, b2, a1, a2] of filters) {
      let x1 = 0, x2 = 0, y1 = 0, y2 = 0;
      data = data.map((x) => {
        const y = b0 * x + b1 * x1 + b2 * x2 - a1 * y1 - a2 * y2;
        (x2 = x1), (x1 = x), (y2 = y1), (y1 = y);
        return y;
      });
    }
    data.forEach((v, i) => (power[i] += v * v));
  }
  let sum = 0, loudest = 0;
  for (let i = 0; i < power.length; i++) {
    sum += power[i] - (i >= window ? power[i - window] : 0);
    loudest = Math.max(loudest, sum);
  }
  return -0.691 + 10 * Math.log10(loudest / window);
}

const peakOf = (sound: Stereo) =>
  sound.reduce((peak, side) => side.reduce((p, v) => Math.max(p, Math.abs(v)), peak), 0);

function render(voice: Voice, event: (typeof events)[string], seed: number): Stereo {
  const length = Math.round(4 * RATE);
  const dry: Stereo = [new Float64Array(length), new Float64Array(length)];
  event.notes.forEach((note, i) => play(dry, voice, note, seed + i));
  const wet = dry.map((side, i) => convolve(side, roomImpulse(voice.room, 11 + i)));
  const sound = dry.map((side, i) => side.map((v, n) => v + wet[i][n] * voice.room.wet)) as Stereo;
  return master(sound, event.lufs);
}

// Sets the loudness, then cuts the silent end off with a short fade.
function master(sound: Stereo, lufs: number): Stereo {
  const gain = Math.min(
    10 ** ((lufs - loudness(sound)) / 20),
    PEAK_CEILING / peakOf(sound),
  );
  sound = sound.map((side) => side.map((v) => v * gain)) as Stereo;

  const length = sound[0].length;
  let end = length - 1;
  while (end > 0 && Math.max(Math.abs(sound[0][end]), Math.abs(sound[1][end])) < 0.0008) end--;
  const fade = Math.round(0.04 * RATE);
  end = Math.min(length, end + fade);
  return sound.map((side) =>
    side.slice(0, end).map((v, i) => v * Math.min(1, (end - 1 - i) / fade)),
  ) as Stereo;
}

function wav([left, right]: Stereo): Buffer {
  const data = Buffer.alloc(44 + left.length * 4);
  data.write("RIFF", 0);
  data.writeUInt32LE(data.length - 8, 4);
  data.write("WAVEfmt ", 8);
  data.writeUInt32LE(16, 16);
  data.writeUInt16LE(1, 20);
  data.writeUInt16LE(2, 22);
  data.writeUInt32LE(RATE, 24);
  data.writeUInt32LE(RATE * 4, 28);
  data.writeUInt16LE(4, 32);
  data.writeUInt16LE(16, 34);
  data.write("data", 36);
  data.writeUInt32LE(left.length * 4, 40);
  left.forEach((v, i) => {
    data.writeInt16LE(Math.round(v * 32767), 44 + i * 4);
    data.writeInt16LE(Math.round(right[i] * 32767), 46 + i * 4);
  });
  return data;
}

  const dir = join(import.meta.dir, "..", "assets", "sounds");
await mkdir(dir, { recursive: true });
for (const [i, [name, event]] of Object.entries(events).entries()) {
  const sound = render(mallet, event, 100 * (i + 1));
  await Bun.write(join(dir, `${name}.wav`), wav(sound));
  const seconds = (sound[0].length / RATE).toFixed(2);
  console.log(`✓ assets/sounds/${name}.wav (${seconds}s, ${loudness(sound).toFixed(1)} LUFS)`);
}
