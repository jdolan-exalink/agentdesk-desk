// AgentDesk Web (F0): conectar por ID + contraseña, ver la pantalla y manejar mouse y teclado.
// El cifrado y el protocolo viven en el núcleo Rust compilado a WebAssembly (pkg/).

import init, { WebSession, core_version } from './pkg/agentdesk_web_core.js';
import { Keyboard } from './keys.js';

const $ = (id) => document.getElementById(id);
const QUALITY = {
  auto: [1920, 70, 30],
  alta: [2560, 85, 30],
  baja: [1280, 55, 15],
};

let session = null;

function toast(msg, bad = false) {
  const t = $('toast');
  t.textContent = msg;
  t.className = bad ? 'toast bad show' : 'toast show';
  clearTimeout(toast.timer);
  toast.timer = setTimeout(() => (t.className = 'toast'), 5000);
}

function show(view) {
  for (const v of ['connect', 'viewer']) $(v).hidden = v !== view;
}

async function api(path, body) {
  const res = await fetch('/api/v1/' + path, {
    method: 'POST',
    credentials: 'same-origin',
    headers: { 'content-type': 'application/json' },
    body: JSON.stringify(body),
  });
  let data = {};
  try { data = await res.json(); } catch { /* sin cuerpo */ }
  if (!res.ok) {
    const msg = data.error || data.message || '';
    if (res.status === 401 || res.status === 403) throw new Error(msg || 'ID o contraseña incorrectos.');
    if (res.status === 404) throw new Error(msg || 'No existe un equipo con ese ID.');
    if (res.status === 409) throw new Error(msg || 'El equipo no está conectado.');
    if (res.status === 429) throw new Error(msg || 'Demasiados intentos. Esperá unos minutos.');
    throw new Error(msg || `Error del servidor (${res.status}).`);
  }
  return data;
}

$('connect-form').addEventListener('submit', async (e) => {
  e.preventDefault();
  const id = $('device-id').value.replace(/[^a-zA-Z0-9]/g, '').toUpperCase();
  const password = $('device-pw').value;
  if (!id || !password) return toast('Completá ID y contraseña.', true);
  const btn = $('connect-btn');
  btn.disabled = true;
  const ask = $('ask-consent').checked;
  $('connect-status').textContent = ask ? 'Esperando que acepten en el equipo…' : 'Conectando…';
  try {
    const answer = await api('sessions/connect-by-id', {
      connection_id: id,
      password,
      caller_name: 'AgentDesk Web',
      allow_control: $('allow-control').checked,
      allow_clipboard: false,
      require_consent: ask,
    });
    if (!/^\/ws\/relay\/[0-9a-fA-F-]{36}$/.test(answer.relay_ws_path || '') || !/^[0-9a-fA-F]{64}$/.test(answer.device_pubkey || ''))
      throw new Error('Respuesta inesperada del servidor.');
    $('device-pw').value = '';
    session = new Session(answer, $('allow-control').checked);
  } catch (err) {
    toast(err.message || String(err), true);
  } finally {
    btn.disabled = false;
    $('connect-status').textContent = '';
  }
});

class Session {
  constructor(answer, control) {
    this.control = control;
    this.core = new WebSession(answer.device_pubkey);
    this.name = answer.target_hostname || 'Equipo remoto';
    this.canvas = $('screen');
    this.ime = $('ime');
    this.ctx = this.canvas.getContext('2d', { alpha: false, desynchronized: true });
    this.queue = Promise.resolve();
    this.closed = false;
    this.hasImage = false;
    this.pendingMove = null;
    this.keyboard = new Keyboard((kind, v, pressed) => {
      if (kind === 'text') for (const m of this.core.text(v)) this.send(m);
      else this.send(this.core.key(v, pressed));
    });
    $('session-name').textContent = this.name;
    $('wait').hidden = false;
    show('viewer');
    const url = new URL(answer.relay_ws_path, location.href);
    url.protocol = location.protocol === 'https:' ? 'wss:' : 'ws:';
    url.searchParams.set('role', 'viewer');
    url.searchParams.set('token', answer.viewer_relay_token);
    this.ws = new WebSocket(url);
    this.ws.binaryType = 'arraybuffer';
    this.ws.onopen = () => this.ws.send(this.core.hello());
    this.ws.onmessage = (ev) => this.onMessage(new Uint8Array(ev.data));
    this.ws.onclose = () => this.finish('Se cerró la conexión con el equipo.');
    this.ws.onerror = () => this.finish('Se cortó el enlace con el servidor.');
    this.noImage = setTimeout(() => { if (!this.hasImage) this.finish('Sin imagen después de 25 segundos.'); }, 25000);
    this.bindInput();
    this.resize = new ResizeObserver(() => this.fit());
    this.resize.observe($('stage'));
  }

  send(bytes) {
    if (!this.closed && this.ws.readyState === WebSocket.OPEN) this.ws.send(bytes);
  }

  onMessage(data) {
    if (this.closed) return;
    try {
      if (!this.core.ready) {
        this.send(this.core.accept(data));
        const [w, q, fps] = QUALITY[$('quality').value] || QUALITY.auto;
        for (const m of this.core.start(Math.min(w, Math.round(screen.width * devicePixelRatio)) || w, q, fps)) this.send(m);
        return;
      }
      const ev = this.core.open(data);
      switch (ev.type) {
        case 'frame': this.queue = this.queue.then(() => this.draw(ev)).catch((e) => this.finish('No se pudo dibujar la pantalla: ' + e.message)); break;
        case 'skipped': this.send(this.core.frame_ack(BigInt(ev.seq), 0)); break;
        case 'ping': this.send(this.core.pong(BigInt(ev.ts))); break;
        case 'end': this.finish(ev.reason || 'El equipo finalizó la conexión.'); break;
        case 'monitors': this.monitors(ev.names, ev.active); break;
        case 'cursor': if (this.control) this.canvas.style.cursor = ev.visible ? ev.shape : 'none'; break;
      }
    } catch (e) {
      const msg = String(e.message || e);
      this.finish(this.core.ready ? 'No se pudo interpretar la transmisión.' : 'No se pudo verificar la identidad del equipo. Conexión cancelada. ' + msg);
    }
  }

  async draw(ev) {
    if (this.closed) return;
    const start = performance.now();
    if (this.canvas.width !== ev.width || this.canvas.height !== ev.height) {
      this.canvas.width = ev.width;
      this.canvas.height = ev.height;
      this.fit();
    }
    // Los JPEG se decodifican en paralelo (nativo del navegador) y se pintan en orden.
    const images = await Promise.all(ev.tiles.map((t) => t.jpeg
      ? createImageBitmap(new Blob([t.data], { type: 'image/jpeg' }))
      : null));
    ev.tiles.forEach((t, i) => {
      if (images[i]) { this.ctx.drawImage(images[i], t.x, t.y, t.w, t.h); images[i].close(); }
      else this.ctx.putImageData(new ImageData(new Uint8ClampedArray(t.data.buffer, t.data.byteOffset, t.w * t.h * 4), t.w, t.h), t.x, t.y);
    });
    if (!this.hasImage) { this.hasImage = true; $('wait').hidden = true; }
    this.send(this.core.frame_ack(BigInt(ev.seq), Math.min(65535, Math.round(performance.now() - start))));
  }

  fit() {
    const stage = $('stage').getBoundingClientRect();
    const w = this.canvas.width || 16, h = this.canvas.height || 9;
    const s = Math.min(stage.width / w, stage.height / h);
    this.canvas.style.width = Math.floor(w * s) + 'px';
    this.canvas.style.height = Math.floor(h * s) + 'px';
  }

  monitors(names, active) {
    const sel = $('monitor');
    sel.innerHTML = '';
    names.forEach((n, i) => sel.add(new Option(`${i + 1}. ${n}`, i, false, i === active)));
    sel.hidden = names.length < 2;
  }

  norm(e) {
    const r = this.canvas.getBoundingClientRect();
    return [(e.clientX - r.left) / r.width, (e.clientY - r.top) / r.height];
  }

  bindInput() {
    const c = this.canvas;
    this.handlers = [];
    const on = (target, type, fn, opts) => { target.addEventListener(type, fn, opts); this.handlers.push([target, type, fn, opts]); };
    if (this.control) {
      on(c, 'pointermove', (e) => {
        this.pendingMove = this.norm(e);
        if (this.moveFrame) return;
        this.moveFrame = requestAnimationFrame(() => {
          this.moveFrame = 0;
          if (this.pendingMove) this.send(this.core.mouse_move(...this.pendingMove));
        });
      });
      on(c, 'pointerdown', (e) => {
        this.ime.focus({ preventScroll: true });
        c.setPointerCapture(e.pointerId);
        this.send(this.core.mouse_move(...this.norm(e)));
        this.send(this.core.mouse_button(e.button, true));
        e.preventDefault();
      });
      on(c, 'pointerup', (e) => { this.send(this.core.mouse_move(...this.norm(e))); this.send(this.core.mouse_button(e.button, false)); });
      on(c, 'contextmenu', (e) => e.preventDefault());
      on(c, 'wheel', (e) => {
        const dy = e.deltaMode === 1 ? e.deltaY * 40 : e.deltaMode === 2 ? e.deltaY * 400 : e.deltaY;
        if (dy) this.send(this.core.wheel(Math.round(-dy)));
        e.preventDefault();
      }, { passive: false });
      // El foco vive en un textarea invisible: las teclas van por keydown/keyup y lo que
      // el sistema compone (acentos con tecla muerta, IME, teclado del celular) llega por
      // `input` y se manda como texto.
      const ime = this.ime;
      on(ime, 'keydown', (e) => { if (!e.isComposing && this.keyboard.down(e)) e.preventDefault(); });
      on(ime, 'keyup', (e) => { if (this.keyboard.up(e)) e.preventDefault(); });
      on(ime, 'input', (e) => {
        if (e.isComposing) return;
        const text = e.data || ime.value;
        ime.value = '';
        if (text) for (const m of this.core.text(text)) this.send(m);
      });
      on(ime, 'compositionend', (e) => {
        ime.value = '';
        if (e.data) for (const m of this.core.text(e.data)) this.send(m);
      });
      on(ime, 'blur', () => this.keyboard.releaseAll());
      ime.focus();
    }
  }

  finish(reason) {
    if (this.closed) return;
    this.closed = true;
    clearTimeout(this.noImage);
    try { this.ws.close(1000); } catch { /* ya cerrado */ }
    for (const [t, type, fn, opts] of this.handlers || []) t.removeEventListener(type, fn, opts);
    this.resize.disconnect();
    if (document.fullscreenElement) document.exitFullscreen().catch(() => {});
    try { this.core.free(); } catch { /* ya liberado */ }
    if (session === this) session = null;
    show('connect');
    if (reason) toast(reason);
  }

  close() {
    try { this.send(this.core.terminate()); } catch { /* canal no listo */ }
    this.finish('Sesión cerrada.');
  }
}

$('btn-close').onclick = () => session && session.close();
$('btn-cad').onclick = () => session && session.core.ready && session.send(session.core.special_key('Ctrl+Alt+Del'));
$('btn-full').onclick = async () => {
  if (document.fullscreenElement) return document.exitFullscreen();
  await $('viewer').requestFullscreen().catch(() => {});
  // Con Keyboard Lock (Chrome/Edge), Win, Alt+Tab y Esc van al remoto en pantalla completa.
  if (navigator.keyboard && navigator.keyboard.lock) navigator.keyboard.lock().catch(() => {});
  session && session.ime.focus();
};
$('monitor').onchange = (e) => session && session.send(session.core.select_monitor(Number(e.target.value)));
$('quality').onchange = (e) => {
  localStorage.setItem('agentdesk.quality', e.target.value);
  if (session && session.core.ready) session.send(session.core.stream_policy(...(QUALITY[e.target.value] || QUALITY.auto)));
};
$('quality').value = localStorage.getItem('agentdesk.quality') || 'auto';
$('btn-type').onclick = async () => {
  if (!session || !session.core.ready) return;
  try {
    const text = await navigator.clipboard.readText();
    if (text) for (const m of session.core.text(text.slice(0, 4096))) session.send(m);
  } catch { toast('El navegador no dio acceso al portapapeles.', true); }
  session.ime.focus();
};
window.addEventListener('beforeunload', () => session && session.close());

let deferredInstall = null;
window.addEventListener('beforeinstallprompt', (e) => { e.preventDefault(); deferredInstall = e; $('btn-install').hidden = false; });
$('btn-install').onclick = async () => { if (!deferredInstall) return; deferredInstall.prompt(); deferredInstall = null; $('btn-install').hidden = true; };

if ('serviceWorker' in navigator) navigator.serviceWorker.register('./sw.js').catch(() => {});

init().then(() => {
  $('version').textContent = 'núcleo ' + core_version();
  $('connect-btn').disabled = false;
}).catch(() => toast('Este navegador no puede ejecutar WebAssembly.', true));
