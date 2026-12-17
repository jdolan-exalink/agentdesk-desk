// Audio del equipo remoto en el navegador. Si el navegador decodifica Opus (WebCodecs:
// Chrome, Edge, Firefox reciente, Safari 17+) se lo anuncia al equipo con "audio-opus" y
// llega en Opus (~64 kbps); si no, el equipo sigue en IMA-ADPCM y el núcleo WASM ya lo
// entrega como PCM. Se reproduce con Web Audio con poca latencia (se descarta lo atrasado).

const MAX_LAG = 0.35; // s de audio en cola antes de saltar para no acumular retraso
const LEAD = 0.06; // colchón al arrancar o después de un corte

export async function opusSupported() {
  if (!('AudioDecoder' in window)) return false;
  try {
    const r = await AudioDecoder.isConfigSupported({ codec: 'opus', sampleRate: 48000, numberOfChannels: 2 });
    return Boolean(r.supported);
  } catch { return false; }
}

export class RemoteAudio {
  constructor() {
    this.ctx = null;
    this.next = 0;
    this.dec = null;
    this.decKey = '';
    this.muted = localStorage.getItem('agentdesk.audio') === 'off';
  }

  /** Crear el AudioContext necesita un gesto del usuario (clic o tecla en el visor). */
  unlock() {
    if (!this.ctx) {
      try { this.ctx = new AudioContext({ latencyHint: 'interactive' }); } catch { return; }
    }
    if (this.ctx.state === 'suspended') this.ctx.resume().catch(() => {});
  }

  get ready() { return this.ctx && this.ctx.state === 'running'; }

  push(ev) {
    if (this.muted || !this.ready) return;
    if (ev.opus) this.opus(ev);
    else this.play([deinterleave(ev.pcm, 0, 2), deinterleave(ev.pcm, 1, 2)], ev.rate);
  }

  opus(ev) {
    const key = `${ev.rate}/${ev.channels}`;
    if (!this.dec || this.decKey !== key || this.dec.state === 'closed') {
      try { if (this.dec && this.dec.state !== 'closed') this.dec.close(); } catch { /* ya cerrado */ }
      this.decKey = key;
      this.ts = 0;
      this.dec = new AudioDecoder({
        output: (data) => {
          const ch = [];
          for (let i = 0; i < data.numberOfChannels; i++) {
            const buf = new Float32Array(data.numberOfFrames);
            data.copyTo(buf, { planeIndex: i, format: 'f32-planar' });
            ch.push(buf);
          }
          const rate = data.sampleRate;
          data.close();
          this.play(ch.length === 1 ? [ch[0], ch[0]] : ch, rate);
        },
        error: () => { this.dec = null; },
      });
      this.dec.configure({ codec: 'opus', sampleRate: ev.rate, numberOfChannels: ev.channels });
    }
    // Payload: tramas de 20 ms con su largo (u16 LE) delante.
    const d = ev.data;
    for (let i = 0; i + 2 <= d.length;) {
      const len = d[i] | (d[i + 1] << 8);
      i += 2;
      if (!len || i + len > d.length) break;
      this.dec.decode(new EncodedAudioChunk({ type: 'key', timestamp: this.ts, duration: 20000, data: d.subarray(i, i + len) }));
      this.ts += 20000;
      i += len;
    }
  }

  play(channels, rate) {
    const n = channels[0].length;
    if (!n) return;
    const buf = this.ctx.createBuffer(2, n, rate);
    buf.copyToChannel(channels[0], 0);
    buf.copyToChannel(channels[1] || channels[0], 1);
    const now = this.ctx.currentTime;
    if (this.next < now || this.next - now > MAX_LAG) this.next = now + LEAD;
    const src = this.ctx.createBufferSource();
    src.buffer = buf;
    src.connect(this.ctx.destination);
    src.start(this.next);
    this.next += buf.duration;
    this.played = (this.played || 0) + n;
  }

  setMuted(m) {
    this.muted = m;
    localStorage.setItem('agentdesk.audio', m ? 'off' : 'on');
    if (!m) this.unlock();
  }

  close() {
    try { if (this.dec && this.dec.state !== 'closed') this.dec.close(); } catch { /* ya cerrado */ }
    this.dec = null;
    if (this.ctx) this.ctx.close().catch(() => {});
    this.ctx = null;
  }
}

function deinterleave(pcm, offset, step) {
  const out = new Float32Array(Math.floor(pcm.length / step));
  for (let i = 0, j = offset; i < out.length; i++, j += step) out[i] = pcm[j];
  return out;
}
