// Video H.264 del equipo con WebCodecs (Chrome, Edge, Safari y Firefox recientes): el equipo
// usa su codificador por hardware y gasta mucho menos ancho de banda que las tiles. Si el
// navegador no lo decodifica o el decodificador falla, se vuelve a tiles sin cortar la sesión.

export async function h264Supported() {
  if (!('VideoDecoder' in window)) return false;
  try {
    const r = await VideoDecoder.isConfigSupported({ codec: 'avc1.42e01f', optimizeForLatency: true });
    return Boolean(r.supported);
  } catch { return false; }
}

export class H264 {
  /** `s`: Session (canvas, ctx, send, core, fit, firstImage). */
  constructor(s) {
    this.s = s;
    this.dec = null;
    this.codec = '';
    this.waitKey = true;
    this.lastAsk = 0;
    this.pending = new Map(); // timestamp -> [seq, inicio]
    this.failed = false;
  }

  push(ev) {
    if (this.failed) { this.s.send(this.s.core.frame_ack(BigInt(ev.seq), 0)); return; }
    // Si en 4 s no salió ningún cuadro (sin SPS, decodificador mudo), mejor tiles.
    const now = performance.now();
    this.since = this.since || now;
    if (!this.shown && now - this.since > 4000) { this.fail(); return; }
    try {
      if (ev.codec && (ev.codec !== this.codec || !this.dec || this.dec.state === 'closed')) this.configure(ev.codec);
      if (!this.dec || (this.waitKey && !ev.key)) {
        this.askKey();
        this.s.send(this.s.core.frame_ack(BigInt(ev.seq), 0));
        return;
      }
      this.waitKey = false;
      // El decodificador atrasado: se descarta hasta el próximo cuadro clave.
      if (this.dec.decodeQueueSize > 8) {
        this.waitKey = true;
        this.askKey();
        this.s.send(this.s.core.frame_ack(BigInt(ev.seq), 0));
        return;
      }
      const ts = ev.seq * 1000;
      this.pending.set(ts, [ev.seq, performance.now()]);
      this.dec.decode(new EncodedVideoChunk({ type: ev.key ? 'key' : 'delta', timestamp: ts, data: ev.data }));
    } catch (e) {
      this.fail();
    }
  }

  configure(codec) {
    this.close();
    this.codec = codec;
    this.waitKey = true;
    this.dec = new VideoDecoder({
      output: (frame) => this.output(frame),
      error: () => this.fail(),
    });
    this.dec.configure({ codec, optimizeForLatency: true, hardwareAcceleration: 'no-preference' });
  }

  output(frame) {
    const s = this.s;
    const meta = this.pending.get(frame.timestamp);
    this.pending.delete(frame.timestamp);
    if (s.closed) { frame.close(); return; }
    const w = frame.displayWidth, h = frame.displayHeight;
    if (s.canvas.width !== w || s.canvas.height !== h) { s.canvas.width = w; s.canvas.height = h; s.fit(); }
    s.ctx.drawImage(frame, 0, 0, w, h);
    this.shown = true;
    frame.close();
    s.firstImage();
    if (meta) s.send(s.core.frame_ack(BigInt(meta[0]), Math.min(65535, Math.round(performance.now() - meta[1]))));
    if (this.pending.size > 64) this.pending.clear();
  }

  askKey() {
    const now = performance.now();
    if (now - this.lastAsk > 250) { this.lastAsk = now; this.s.send(this.s.core.keyframe()); }
  }

  /** Sin decodificador que sirva: volver a tiles. */
  fail() {
    if (this.failed) return;
    this.failed = true;
    this.close();
    try { this.s.send(this.s.core.codec_policy(false)); this.s.send(this.s.core.keyframe()); } catch { /* sesión cerrada */ }
  }

  close() {
    try { if (this.dec && this.dec.state !== 'closed') this.dec.close(); } catch { /* ya cerrado */ }
    this.dec = null;
    this.pending.clear();
  }
}
