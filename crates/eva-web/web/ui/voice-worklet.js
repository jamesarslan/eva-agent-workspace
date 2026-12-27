// Runs beside the page and hands the sound of the microphone over in pieces of 100 ms: 16 bit, one
// channel, 16,000 times a second, whatever the sound device works with.
const RATE = 16000;

class Listen extends AudioWorkletProcessor {
  constructor() {
    super();
    // How many samples of the device make one of ours, and how much of that one is still missing.
    this.step = this.missing = sampleRate / RATE;
    this.sum = 0;
    this.empty();
    this.port.onmessage = () => {
      this.done = true;
      if (this.full) this.give(this.piece.slice(0, this.full));
      this.port.postMessage(null);
    };
  }

  empty() {
    this.piece = new Int16Array(RATE / 10);
    this.full = 0;
    // A microphone that is switched off gives nothing but zeros. A quiet room does not.
    this.alive = false;
  }

  give(piece) {
    this.port.postMessage({ piece, alive: this.alive }, [piece.buffer]);
  }

  write(value) {
    this.piece[this.full++] = Math.max(-1, Math.min(1, value)) * 0x7fff;
    if (this.full < this.piece.length) return;
    this.give(this.piece);
    this.empty();
  }

  process([[sound]]) {
    if (this.done) return false;
    for (const value of sound || []) {
      let left = 1;
      this.alive ||= value !== 0;
      while (this.missing <= left) {
        this.write((this.sum + value * this.missing) / this.step);
        left -= this.missing;
        this.missing = this.step;
        this.sum = 0;
      }
      this.sum += value * left;
      this.missing -= left;
    }
    return true;
  }
}

registerProcessor("listen", Listen);
