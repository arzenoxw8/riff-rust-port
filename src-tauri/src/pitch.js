const SIZE = 16384;
const MASK = SIZE - 1;
const MATCH = 512;
const FADE = 384;
const MIN_JUMP = 420;
const MAX_JUMP = 2000;
const HIGH = 4200;

registerProcessor('riff-pitch', class extends AudioWorkletProcessor {
  constructor() {
    super();
    this.ratio = 1;
    this.alive = true;
    this.rings = [new Float32Array(SIZE), new Float32Array(SIZE)];
    this.write = SIZE;
    this.read = SIZE - 2400;
    this.old = 0;
    this.fade = 0;
    this.port.onmessage = ({ data }) => {
      if (data === null) this.alive = false;
      else this.ratio = data;
    };
  }

  match(direction) {
    const [left, right] = this.rings;
    const at = Math.floor(this.read);
    const limit = direction > 0 ? Math.min(MAX_JUMP, this.write - at - MATCH - FADE * 2) : MAX_JUMP;
    const score = (jump, step) => {
      let cross = 0;
      let energy = 1e-9;
      for (let i = 0; i < MATCH; i += step) {
        const a = (at + i) & MASK;
        const b = (at + i + direction * jump) & MASK;
        const y = left[b] + right[b];
        cross += (left[a] + right[a]) * y;
        energy += y * y;
      }
      return cross / Math.sqrt(energy);
    };
    let best = MIN_JUMP;
    let top = -Infinity;
    for (let jump = MIN_JUMP; jump <= limit; jump += 4) {
      const value = score(jump, 4);
      if (value > top) { top = value; best = jump; }
    }
    top = -Infinity;
    const centre = best;
    for (let jump = centre - 4; jump <= centre + 4; jump++) {
      const value = score(jump, 1);
      if (value > top) { top = value; best = jump; }
    }
    return direction * best;
  }

  sample(ring, position) {
    const i = Math.floor(position);
    const t = position - i;
    const a = ring[(i - 1) & MASK];
    const b = ring[i & MASK];
    const c = ring[(i + 1) & MASK];
    const d = ring[(i + 2) & MASK];
    return b + 0.5 * t * (c - a + t * (2 * a - 5 * b + 4 * c - d + t * (3 * (b - c) + d - a)));
  }

  process([input], [output]) {
    const frames = output[0].length;
    for (let i = 0; i < frames; i++) {
      const slot = (this.write + i) & MASK;
      for (let c = 0; c < 2; c++) this.rings[c][slot] = input.length ? (input[c] || input[0])[i] : 0;
    }
    this.write += frames;
    const low = Math.max(MATCH, FADE * this.ratio) + frames * this.ratio + 4;
    for (let i = 0; i < frames; i++) {
      if (!this.fade) {
        const behind = this.write - this.read;
        const direction = behind < low ? -1 : behind > HIGH ? 1 : 0;
        if (direction) {
          this.old = this.read;
          this.read += this.match(direction);
          this.fade = FADE;
        }
      }
      const mix = this.fade / FADE;
      for (let c = 0; c < output.length; c++) {
        const ring = this.rings[c] || this.rings[0];
        let value = this.sample(ring, this.read);
        if (mix) value += (this.sample(ring, this.old) - value) * mix;
        output[c][i] = value;
      }
      this.read += this.ratio;
      if (this.fade) { this.old += this.ratio; this.fade--; }
    }
    return this.alive;
  }
});
