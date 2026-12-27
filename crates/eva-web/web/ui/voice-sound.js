// The microphone of this computer: 16 bit sound of one channel, 16,000 times a second. It stays in memory.
const WORKLET = new URL("./voice-worklet.js", import.meta.url);
const RATE = 16000;
// Nothing is played, so no loudspeaker is needed. Otherwise one that hangs stops the sound of the microphone.
const UNHEARD = { sinkId: { type: "none" } };

/** Whether this page may ask for a microphone at all. */
export const canListen = () => Boolean(globalThis.isSecureContext) && Boolean(navigator.mediaDevices?.getUserMedia) && typeof AudioWorkletNode === "function";

/**
 * Open the microphone. Call it in the press itself. `onSound(piece, alive)` gets 100 ms at a time as an
 * Int16Array, and whether it was more than zeros. `onGone` is told when the microphone was taken away.
 * When `wanted()` says no after the question of the browser, it is closed again at once. The answer has
 * `close()`, which gives the last sound before it resolves, and `stop()`, which ends it at once.
 */
export async function openMicrophone({ onSound, onGone, wanted }) {
  // Without the browser's filter against noise: it is made for calls between people and takes parts of
  // words away, and a speech model understands them better with the noise.
  const asked = navigator.mediaDevices.getUserMedia({ audio: { echoCancellation: true, noiseSuppression: false, autoGainControl: true } });
  // The rest gets ready while the microphone opens, because people begin to speak right after the press.
  const early = prepare({ ...UNHEARD, sampleRate: RATE });
  early.catch(() => {});
  let stream = null, context = null, node = null, closing = null;
  const stop = () => {
    stream?.getTracks().forEach((track) => { track.onended = null; track.stop(); });
    if (context?.state !== "closed") context?.close();
  };
  try {
    stream = await asked;
    if (!wanted()) throw new Error();
    try {
      context = await early;
      node = connect(context, stream);
    } catch {
      // A browser may refuse to mix the rate of the microphone with ours. Then the worklet does all of it.
      context?.close();
      context = await prepare();
      node = connect(context, stream);
    }
  } catch (error) {
    if (!context) early.then((unused) => unused.close(), () => {});
    stop();
    throw stream ? new Error("The microphone did not start.") : error;
  }
  let last;
  node.port.onmessage = ({ data }) => (data ? onSound(data.piece, data.alive) : last?.());
  stream.getAudioTracks()[0].onended = onGone;
  context.onstatechange = () => { if (!closing && context.state !== "running") context.resume().catch(() => {}); };
  return {
    stop: () => { closing ||= Promise.resolve(); stop(); },
    close: () => closing ||= new Promise((done) => {
      last = done;
      node.port.postMessage("end");
      setTimeout(done, 200);
    }).finally(stop),
  };
}

async function prepare(options) {
  const context = new AudioContext(options);
  try {
    await context.audioWorklet.addModule(WORKLET);
    return context;
  } catch (error) {
    context.close();
    throw error;
  }
}

function connect(context, stream) {
  const node = new AudioWorkletNode(context, "listen", { channelCount: 1, channelCountMode: "explicit" });
  context.createMediaStreamSource(stream).connect(node);
  // Nothing is ever played: the worklet leaves its output empty. Some browsers only run what has one.
  node.connect(context.destination);
  context.resume().catch(() => {});
  return node;
}

/** How loud a piece is, from 0 to 1. */
export function loudness(piece) {
  let sum = 0;
  for (const value of piece) sum += value * value;
  return Math.sqrt(sum / (piece.length || 1)) / 0x8000;
}

/** Five steps for the eye. */
export const loudSteps = (loud) => [0.003, 0.01, 0.03, 0.1].filter((step) => loud > step).length;

/** Tells speech from a room: clearly louder than the quietest sound of the last seconds. */
export function speechFinder() {
  let quiet = 0.002;
  return (loud) => {
    quiet = loud < quiet ? loud : quiet + (loud - quiet) * 0.003;
    return loud > 0.0056 && loud > quiet * 3;
  };
}
