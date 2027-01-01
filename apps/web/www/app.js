// AgentDesk Web: visor remoto en el navegador.
//
// - Inicio: conectar por ID + contraseña y, con sesión iniciada, Dispositivos (el mismo árbol
//   de carpetas del cliente de escritorio, en devices.js).
// - Ventana de sesión: `?device=<uuid>&name=<alias>` conecta directo con la cuenta (lo usa el
//   botón Conectar de la consola /app, que la abre como ventana emergente). `&view=1` abre
//   solo para ver y `&ask=1` pide aceptación en el equipo.
// El cifrado y el protocolo viven en el núcleo Rust compilado a WebAssembly (pkg/).

import init, { WebSession } from './pkg/agentdesk_web_core.js';
import { Keyboard } from './keys.js';
import { Devices, rememberRecent, isAdminRole } from './devices.js';
import { Support } from './support.js';
import { Automation } from './ia.js';
import { Reports } from './reports.js';
import { openSsh } from './ssh.js';
import { Files, dropped } from './files.js';
import { Extras } from './extras.js';
import { RemoteAudio, opusSupported } from './audio.js';
import { Board } from './board.js';
import { H264, h264Supported } from './h264.js';
import { TouchView, TOUCH } from './touch.js';
import { BlackWatch } from './black.js';
import { Logon } from './logon.js';
import { setupInstall, IOS_APP } from './install.js';

const APP_VERSION = '__VERSION__';
const $ = (id) => document.getElementById(id);
const QUALITY = { auto: [1920, 70, 30], alta: [2560, 85, 30], baja: [1280, 55, 15] };
const params = new URLSearchParams(location.search);
const WINDOW_DEVICE = /^[0-9a-f-]{36}$/i.test(params.get('device') || '') ? params.get('device') : null;
const WINDOW_NAME = (params.get('name') || '').slice(0, 120);
const WINDOW_VIEW = params.get('view') === '1';
const WINDOW_ASK = params.get('ask') === '1';
const WINDOW_SSH = params.get('ssh') === '1';

let session = null;
let me = null;
let coreReady = null;
// H.264 por WebCodecs si el navegador lo decodifica (se puede apagar con agentdesk.h264=off).
let h264ok = false;
if (localStorage.getItem('agentdesk.h264') !== 'off') h264Supported().then((v) => { h264ok = v; });

// ---------------------------------------------------------------- utilidades de interfaz

function toast(msg, bad = false) {
  const t = $('toast');
  t.textContent = msg;
  t.className = bad ? 'toast bad show' : 'toast show';
  clearTimeout(toast.timer);
  toast.timer = setTimeout(() => (t.className = 'toast'), 5000);
}

function show(view) {
  for (const v of ['home', 'status', 'viewer', 'term']) $(v).hidden = v !== view;
}

function status(title, text, { busy = false, actions = false } = {}) {
  $('status-title').textContent = title;
  $('status-text').textContent = text || '';
  $('status-spin').hidden = !busy;
  $('status-actions').hidden = !actions;
  show('status');
}

function esc(s) {
  return String(s ?? '').replace(/[&<>"']/g, (c) => ({ '&': '&amp;', '<': '&lt;', '>': '&gt;', '"': '&quot;', "'": '&#39;' }[c]));
}

class ApiError extends Error {
  constructor(status, code, message) { super(message); this.status = status; this.code = code; }
}

async function api(path, { method = 'GET', body } = {}) {
  const res = await fetch('/api/v1/' + path, {
    method,
    credentials: 'same-origin',
    headers: body ? { 'content-type': 'application/json' } : {},
    body: body ? JSON.stringify(body) : undefined,
  });
  let data = {};
  try { data = await res.json(); } catch { /* sin cuerpo */ }
  if (!res.ok) {
    const code = data.error || '';
    const human = {
      401: 'ID o contraseña incorrectos.',
      403: 'No tenés permiso para este equipo.',
      404: 'No existe un equipo con ese ID.',
      409: 'El equipo no está conectado.',
      429: 'Demasiados intentos. Esperá unos minutos.',
    }[res.status];
    const msg = code.startsWith('login_required')
      ? 'Iniciá sesión con tu cuenta de AgentDesk para conectarte a otros equipos.'
      : code && !/^[a-z_]+$/.test(code) ? code : human || `Error del servidor (${res.status}).`;
    throw new ApiError(res.status, code, msg);
  }
  return data;
}

const validAnswer = (a) => /^\/ws\/relay\/[0-9a-fA-F-]{36}$/.test(a.relay_ws_path || '') && /^[0-9a-fA-F]{64}$/.test(a.device_pubkey || '');

// ---------------------------------------------------------------- conectar por ID

$('connect-form').addEventListener('submit', async (e) => {
  e.preventDefault();
  const id = $('device-id').value.replace(/[^a-zA-Z0-9]/g, '').toUpperCase();
  const password = $('device-pw').value;
  if (!id || !password) return toast('Completá ID y contraseña.', true);
  // Como TeamViewer: sin cuenta no hay conexiones salientes (el servidor también lo exige).
  if (!me) {
    toast('Iniciá sesión con tu cuenta de AgentDesk para conectarte.', true);
    setTimeout(() => { location.href = '/login?next=/app/cliente/'; }, 1200);
    return;
  }
  const btn = $('connect-btn');
  btn.disabled = true;
  try {
    const ask = $('ask-consent').checked;
    if (ask) toast('Esperando que acepten en el equipo…');
    const answer = await api('sessions/connect-by-id', {
      method: 'POST',
      body: {
        connection_id: id, password, caller_name: me ? `${me.display_name || me.email} (web)` : 'AgentDesk Web',
        allow_control: $('allow-control').checked, allow_clipboard: $('allow-control').checked,
        allow_files: $('allow-control').checked, require_consent: ask,
      },
    });
    if (!validAnswer(answer)) throw new Error('Respuesta inesperada del servidor.');
    $('device-pw').value = '';
    if ($('connect-dialog').open) $('connect-dialog').close();
    await coreReady;
    session = new Session(answer, answer.target_hostname || id, $('allow-control').checked);
  } catch (err) {
    toast(err.message || String(err), true);
  } finally {
    btn.disabled = false;
  }
});

// ---------------------------------------------------------------- equipos de la cuenta

async function loadAccount() {
  try {
    me = await api('auth/me');
  } catch { me = null; }
  const chip = $('me');
  if (!me) return;
  chip.querySelector('span').textContent = me.display_name || me.email;
  chip.href = '/app';
  chip.title = me.email;
  // Con sesión: el riel del escritorio (Inicio, Dispositivos, Soporte, Informes y, para
  // administradores, la administración al final) y Dispositivos como pantalla principal.
  $('home').classList.add('logged');
  $('rail').hidden = false;
  $('rail-admin').hidden = !isAdminRole(me.role);
  const initials = (me.display_name || me.email || '?').split(/[\s@.]+/).filter(Boolean).slice(0, 2).map((w) => w[0].toUpperCase()).join('');
  $('avatar-initials').textContent = initials;
  $('acc-initials').textContent = initials;
  $('acc-name').textContent = me.display_name || me.email;
  $('acc-email').textContent = me.email;
  $('rail-avatar').dataset.tip = `${me.display_name || me.email} · cuenta`;
  $('connect-form').querySelector('h2').insertAdjacentHTML('beforeend', '<span class="grow"></span><button type="button" class="icon" data-close title="Cerrar"><svg><use href="#i-x"/></svg></button>');
  $('connect-form').querySelector('[data-close]').onclick = () => $('connect-dialog').close();
  $('connect-dialog').addEventListener('close', () => $('connect-slot').after($('connect-form')));
  const devices = new Devices({
    api, me, appVersion: APP_VERSION, toast,
    connect: openSessionWindow,
    connectById: () => {
      if (page() === 'inicio') return $('device-id').focus();
      $('connect-dialog').appendChild($('connect-form'));
      $('connect-dialog').showModal();
      $('device-id').focus();
    },
    onChange: (dv) => {
      $('k-online').textContent = dv.devices.filter((d) => d.status === 'online').length;
      $('k-total').textContent = dv.devices.length;
      $('k-groups').textContent = dv.groups.length;
      $('recent-empty').hidden = dv.renderRecent($('recent-list')) > 0;
    },
  });
  window.addEventListener('hashchange', route);
  route();
  try { await devices.load(); } catch (e) { toast(e.message || String(e), true); }
  // Estas páginas nombran los equipos como en la agenda: arrancan con la lista ya cargada.
  const ctx = { me, toast, isAdmin: isAdminRole(me.role), connect: openSessionWindow, devices: () => devices };
  views = { soporte: new Support(ctx), ia: new Automation(ctx), informes: new Reports(ctx) };
  route();
}

const PAGES = { inicio: 'Inicio', dispositivos: 'Dispositivos', soporte: 'Soporte', ia: 'IA y automatización', informes: 'Informes' };
/** La dirección es #página/pestaña/id: «Atrás» vuelve de la ficha a la lista. */
const parts = () => location.hash.slice(1).split('/').map(decodeURIComponent);
const page = () => (Object.hasOwn(PAGES, parts()[0]) ? parts()[0] : 'dispositivos');
let views = {};

/** Páginas del riel que viven en esta app; las demás son enlaces a la consola. */
function route() {
  const p = page();
  for (const a of document.querySelectorAll('.rail-btn[data-page]')) a.classList.toggle('on', a.dataset.page === p);
  $('page-title').hidden = false;
  $('page-title').textContent = PAGES[p];
  document.title = `${PAGES[p]} · AgentDesk`;
  const grid = document.querySelector('.home-grid');
  grid.classList.toggle('logged', p !== 'inicio');
  grid.classList.toggle('page-inicio', p === 'inicio');
  $('devices').hidden = p !== 'dispositivos';
  $('inicio').hidden = p !== 'inicio';
  $('connect-form').hidden = p !== 'inicio' && !$('connect-dialog').open;
  for (const v of ['soporte', 'ia', 'informes']) {
    $(v).hidden = p !== v;
    if (p !== v && views[v] && views[v].close) views[v].close();
  }
  if (views[p]) views[p].open(parts().slice(1));
  if (p === 'inicio') $('device-id').focus();
}

$('rail-avatar').onclick = (e) => { e.stopPropagation(); $('account-menu').hidden = !$('account-menu').hidden; };
document.addEventListener('click', (e) => { if (!$('account-menu').contains(e.target)) $('account-menu').hidden = true; });
document.addEventListener('keydown', (e) => { if (e.key === 'Escape') $('account-menu').hidden = true; });
$('acc-theme').onclick = $('cfg-theme').onclick = () => $('btn-theme').click();
$('acc-config').onclick = () => { $('account-menu').hidden = true; $('config-dialog').showModal(); };
$('acc-logout').onclick = async () => {
  await fetch('/api/v1/auth/logout', { method: 'POST', credentials: 'same-origin' }).catch(() => {});
  location.href = '/login?next=/app/cliente/';
};

/** Una ventana por equipo (como las pestañas del cliente de escritorio). */
function openSessionWindow(id, name, { view = false, ask = false, ssh = false } = {}) {
  rememberRecent(id);
  let url = `/app/cliente/?device=${encodeURIComponent(id)}&name=${encodeURIComponent(name || '')}`;
  if (ssh) url += '&ssh=1';
  if (view) url += '&view=1';
  if (ask) url += '&ask=1';
  if (IOS_APP) { location.href = url; return; }
  const w = Math.min(screen.availWidth, 1440), h = Math.min(screen.availHeight, 900);
  const win = window.open(url, 'agentdesk-' + id, `popup=yes,width=${w},height=${h},left=${(screen.availWidth - w) / 2},top=${(screen.availHeight - h) / 2}`);
  if (!win) location.href = url; // ventanas emergentes bloqueadas: se abre acá mismo
}

// ---------------------------------------------------------------- sesión desde la cuenta

async function managedConnect(deviceId, name, password = null, save = false, { quiet = false } = {}) {
  document.title = `${name || 'Equipo'} · AgentDesk`;
  if (!quiet) status(`Conectando con ${name || 'el equipo'}`, WINDOW_ASK ? 'Esperando que acepten en el equipo…' : 'Abriendo un canal cifrado…', { busy: true });
  try {
    const body = { device_id: deviceId, ticket_id: null, allow_control: !WINDOW_VIEW, allow_clipboard: !WINDOW_VIEW, allow_files: !WINDOW_VIEW };
    if (WINDOW_ASK) body.require_consent = true;
    if (password) body.device_password = password;
    const answer = await api('sessions', { method: 'POST', body });
    if (!validAnswer(answer)) throw new Error('Respuesta inesperada del servidor.');
    if (password && save) {
      // La fija se guarda tal cual. Con la aleatoria (sirve una vez), el servidor le pone al
      // equipo una contraseña fija larga y guarda esa: el token de reconexión prueba que entramos.
      api(`devices/${deviceId}/saved-password`, { method: 'PUT', body: { password, reconnect_token: answer.reconnect_token || null, fix: true } })
        .then((r) => toast(r.fixed
          ? 'Contraseña guardada: el equipo tenía solo la aleatoria y le pusimos una fija en tu cuenta.'
          : 'Contraseña guardada en tu cuenta.'))
        .catch((e) => toast(`No se guardó la contraseña: ${e.message}`, true));
    }
    await coreReady;
    session = new Session(answer, name || 'Equipo remoto', !WINDOW_VIEW);
  } catch (err) {
    if (quiet) throw err;
    if (err.code === 'device_password_required') {
      const pw = await askPassword(name, Boolean(password));
      if (pw) return managedConnect(deviceId, name, pw.password, pw.save);
      return status('Hace falta la contraseña', 'La cuenta no tiene guardada la contraseña de este equipo.', { actions: true });
    }
    if (err.status === 401) {
      status('Iniciá sesión', 'Para conectar desde la libreta tenés que iniciar sesión en la consola.', { actions: true });
      $('btn-retry').lastChild.textContent = 'Iniciar sesión';
      $('btn-retry').onclick = () => { location.href = '/login?next=' + encodeURIComponent(location.pathname + location.search); };
      return;
    }
    status('No se pudo conectar', err.message || String(err), { actions: true });
  }
}

/** Después de "Reiniciar y volver a conectar": reintenta cada 10 s hasta 5 minutos. */
function rebootReconnect(deviceId, name) {
  const until = Date.now() + 5 * 60000;
  status(`Reiniciando ${name}`, 'La ventana se conecta sola cuando el equipo vuelva.', { busy: true });
  const tick = async () => {
    if (session) return;
    try {
      await managedConnect(deviceId, name, null, false, { quiet: true });
    } catch {
      if (Date.now() < until) setTimeout(tick, 10000);
      else status(`${name} no volvió`, 'Pasaron 5 minutos y el equipo sigue sin conectarse.', { actions: true });
    }
  };
  setTimeout(tick, 20000);
}

function askPassword(name, wrong) {
  const dlg = $('pw-dialog');
  $('pw-title').textContent = wrong ? 'Contraseña incorrecta' : `Contraseña de ${name || 'el equipo'}`;
  $('pw-input').value = '';
  dlg.returnValue = '';
  dlg.showModal();
  return new Promise((resolve) => {
    dlg.onclose = () => {
      const pw = $('pw-input').value;
      $('pw-input').value = '';
      resolve(dlg.returnValue === 'ok' && pw ? { password: pw, save: $('pw-save').checked } : null);
    };
  });
}

// Cancelar no es un botón de envío: si fuera el primero, Enter cancelaría en vez de aceptar.
document.addEventListener('click', (e) => {
  const b = e.target.closest('[data-cancel]');
  if (b) b.closest('dialog').close('cancel');
});
// Esc no cambia `returnValue`: sin esto valdría el «ok» de la vez anterior.
document.addEventListener('cancel', (e) => { if (e.target.tagName === 'DIALOG') e.target.returnValue = ''; }, true);

$('btn-retry').onclick = () => WINDOW_DEVICE ? managedConnect(WINDOW_DEVICE, WINDOW_NAME) : show('home');
$('btn-winclose').onclick = () => { window.close(); setTimeout(() => { location.href = '/app/cliente/'; }, 200); };

// ---------------------------------------------------------------- visor

class Session {
  constructor(answer, name, control) {
    this.ui = { toast };
    this.control = control;
    this.core = new WebSession(answer.device_pubkey);
    this.name = name;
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
    document.title = `${name} · AgentDesk`;
    $('session-name').textContent = name;
    $('monitor').hidden = true;
    $('wait').hidden = false;
    show('viewer');
    const url = new URL(answer.relay_ws_path, location.href);
    url.protocol = location.protocol === 'https:' ? 'wss:' : 'ws:';
    url.searchParams.set('role', 'viewer');
    url.searchParams.set('token', answer.viewer_relay_token);
    this.ws = new WebSocket(url);
    this.ws.binaryType = 'arraybuffer';
    this.opened = false;
    this.ws.onopen = () => { this.opened = true; this.ws.send(this.core.hello()); };
    this.ws.onmessage = (ev) => this.onMessage(new Uint8Array(ev.data));
    this.ws.onclose = () => this.finish('Se cerró la conexión con el equipo.');
    // Si el relay rechaza la entrada (403) es porque el equipo no aceptó la sesión: un servidor
    // Linux sin escritorio, otra sesión que la cerró o la confirmación denegada.
    this.ws.onerror = () => this.finish(this.opened
      ? 'Se cortó el enlace con el servidor.'
      : 'El equipo no aceptó la conexión. Si es un servidor Linux, se entra por SSH desde la app de escritorio.');
    this.noImage = setTimeout(() => { if (!this.hasImage) this.finish('Sin imagen después de 25 segundos.'); }, 25000);
    this.handlers = [];
    this.files = new Files(this, { toast });
    const unlock = () => this.audio && !this.audio.muted && this.audio.unlock();
    this.on($('viewer'), 'pointerdown', unlock, true);
    this.on($('viewer'), 'keydown', unlock, true);
    this.audio = new RemoteAudio();
    window.agentdeskSession = this; // para las pruebas automáticas
    this.audioIcon();
    this.board = new Board(this);
    this.h264 = new H264(this);
    this.extras = new Extras(this, { toast, api, onReboot: () => { this.rebooting = true; } });
    if (TOUCH) this.touch = new TouchView(this);
    this.black = new BlackWatch(this, { reconnect: WINDOW_DEVICE ? () => this.reconnect() : null });
    this.logon = new Logon(this, { api, toast, deviceId: WINDOW_DEVICE, confirm: (...a) => this.extras.confirm(...a) });
    this.bindInput();
    this.bindClipboard();
    this.bindDock();
    this.resize = new ResizeObserver(() => this.fit());
    this.resize.observe($('stage'));
  }

  on(target, type, fn, opts) {
    target.addEventListener(type, fn, opts);
    this.handlers.push([target, type, fn, opts]);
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
        // En el celular se hace zoom: hace falta la resolución del lado largo aunque esté vertical.
        const px = TOUCH ? Math.max(screen.width, screen.height) : screen.width;
        for (const m of this.core.start(Math.min(w, Math.round(px * devicePixelRatio)) || w, q, fps, h264ok)) this.send(m);
        // Audio: Opus si el navegador lo decodifica (si no, el equipo sigue en IMA-ADPCM).
        opusSupported().then((ok) => {
          if (ok) this.send(this.core.control(JSON.stringify({ SessionAction: { action: 'audio-opus', target_user: null, delay_secs: null } })));
          if (this.audio.muted) this.send(this.core.control(JSON.stringify({ AudioControl: { enabled: false } })));
        });
        // Explorador de archivos: el equipo contesta solo si la sesión tiene control.
        if (this.control) this.send(this.core.fs_hello());
        this.logon.hello();
        return;
      }
      const ev = this.core.open(data);
      switch (ev.type) {
        case 'frame': this.queue = this.queue.then(() => this.draw(ev)).catch((e) => this.finish('No se pudo dibujar la pantalla: ' + e.message)); break;
        case 'h264': this.h264.push(ev); break;
        case 'skipped': this.send(this.core.frame_ack(BigInt(ev.seq), 0)); break;
        case 'ping': this.send(this.core.pong(BigInt(ev.ts))); break;
        case 'end': this.finish(ev.reason || 'El equipo finalizó la conexión.'); break;
        case 'monitors': this.monitors(ev.names, ev.active); break;
        case 'fs': this.files.onMessage(ev.msg); break;
        case 'ctrl': if (ev.msg === 'WhiteboardClear') this.board.clear(false); else this.extras.onMessage(ev.msg); break;
        case 'audio': this.audio.push(ev); break;
        case 'fsdata': this.files.onData(ev.job, ev.data); break;
        case 'clipboard': this.remoteClipboard(ev.text); break;
        case 'cursor': if (this.touch) this.touch.remoteCursor(ev.x, ev.y); else if (this.control) this.canvas.style.cursor = ev.visible ? ev.shape : 'none'; break;
      }
    } catch (e) {
      this.finish(this.core.ready ? 'No se pudo interpretar la transmisión.' : 'No se pudo verificar la identidad del equipo. Conexión cancelada.');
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
    const images = await Promise.all(ev.tiles.map((t) => t.jpeg ? createImageBitmap(new Blob([t.data], { type: 'image/jpeg' })) : null));
    ev.tiles.forEach((t, i) => {
      if (images[i]) { this.ctx.drawImage(images[i], t.x, t.y, t.w, t.h); images[i].close(); }
      else this.ctx.putImageData(new ImageData(new Uint8ClampedArray(t.data.buffer, t.data.byteOffset, t.w * t.h * 4), t.w, t.h), t.x, t.y);
    });
    this.firstImage();
    this.send(this.core.frame_ack(BigInt(ev.seq), Math.min(65535, Math.round(performance.now() - start))));
  }

  firstImage() {
    if (!this.hasImage) { this.hasImage = true; $('wait').hidden = true; this.dockSoon(); if (this.touch) this.fit(); }
  }

  fit() {
    const stage = $('stage').getBoundingClientRect();
    const w = this.canvas.width || 16, h = this.canvas.height || 9;
    if (this.touch) this.touch.fit(stage, w, h);
    else {
      const s = Math.min(stage.width / w, stage.height / h);
      this.canvas.style.width = Math.floor(w * s) + 'px';
      this.canvas.style.height = Math.floor(h * s) + 'px';
    }
    if (this.board) this.board.fit();
  }

  monitors(names, active) {
    this.monitorNames = names;
    this.activeMonitor = active;
    const sel = $('monitor');
    sel.innerHTML = '';
    names.forEach((n, i) => sel.add(new Option(`${i + 1}. ${n}`, i, false, i === active)));
    sel.hidden = names.length < 2;
  }

  norm(e) {
    const r = this.canvas.getBoundingClientRect();
    return [(e.clientX - r.left) / r.width, (e.clientY - r.top) / r.height];
  }

  /** Barra flotante: se esconde a los 3 s y vuelve al acercar el mouse arriba. */
  bindDock() {
    const dock = $('dock');
    dock.classList.remove('hide');
    if (this.touch) return; // en el celular la barra está siempre a la vista, abajo
    this.on(window, 'pointermove', (e) => {
      if (e.clientY < 70 || dock.contains(e.target)) { dock.classList.remove('hide'); this.dockSoon(); }
    });
    this.on(dock, 'focusin', () => { dock.classList.remove('hide'); clearTimeout(this.dockTimer); });
  }

  dockSoon() {
    clearTimeout(this.dockTimer);
    if (this.touch) return;
    this.dockTimer = setTimeout(() => { if (!$('dock').matches(':hover, :focus-within')) $('dock').classList.add('hide'); }, 3000);
  }

  /** Devuelve el foco a la entrada del equipo; en el celular no, porque abriría el teclado. */
  focusInput() { if (!this.touch) this.ime.focus(); }

  /** Vuelve a entrar al mismo equipo (el agente arranca la captura de cero). */
  reconnect() {
    try { this.send(this.core.terminate()); } catch { /* canal no listo */ }
    this.finish('Reconectando…');
    managedConnect(WINDOW_DEVICE, this.name);
  }

  bindInput() {
    const c = this.canvas;
    const ime = this.ime;
    if (!this.control) return;
    // Con pantalla táctil los dedos y el teclado los maneja touch.js; acá queda el mouse, si hay.
    const finger = (e) => this.touch && e.pointerType !== 'mouse';
    this.on(c, 'pointermove', (e) => {
      if (finger(e)) return;
      this.pendingMove = this.norm(e);
      if (this.moveFrame) return;
      this.moveFrame = requestAnimationFrame(() => {
        this.moveFrame = 0;
        if (this.pendingMove) this.send(this.core.mouse_move(...this.pendingMove));
      });
    });
    this.on(c, 'pointerdown', (e) => {
      if (finger(e)) return;
      if (!this.touch) ime.focus({ preventScroll: true });
      c.setPointerCapture(e.pointerId);
      this.send(this.core.mouse_move(...this.norm(e)));
      this.send(this.core.mouse_button(e.button, true));
      e.preventDefault();
    });
    this.on(c, 'pointerup', (e) => { if (finger(e)) return; this.send(this.core.mouse_move(...this.norm(e))); this.send(this.core.mouse_button(e.button, false)); });
    this.on(c, 'contextmenu', (e) => e.preventDefault());
    this.on(c, 'wheel', (e) => {
      const dy = e.deltaMode === 1 ? e.deltaY * 40 : e.deltaMode === 2 ? e.deltaY * 400 : e.deltaY;
      if (dy) this.send(this.core.wheel(Math.round(-dy)));
      e.preventDefault();
    }, { passive: false });
    if (this.touch) return;
    // El foco vive en un textarea invisible: las teclas van por keydown/keyup y lo que el
    // sistema compone (acentos con tecla muerta, IME, teclado del celular) llega por `input`.
    this.on(ime, 'keydown', (e) => { if (!e.isComposing && this.keyboard.down(e)) e.preventDefault(); });
    this.on(ime, 'keyup', (e) => { if (this.keyboard.up(e)) e.preventDefault(); });
    this.on(ime, 'input', (e) => {
      if (e.isComposing) return;
      const text = e.data || ime.value;
      ime.value = '';
      if (text) for (const m of this.core.text(text)) this.send(m);
    });
    this.on(ime, 'compositionend', (e) => {
      ime.value = '';
      if (e.data) for (const m of this.core.text(e.data)) this.send(m);
    });
    this.on(ime, 'blur', () => this.keyboard.releaseAll());
    ime.focus();
  }

  audioIcon() {
    const b = $('btn-audio');
    b.querySelector('use').setAttribute('href', this.audio.muted ? '#i-volume-x' : '#i-volume');
    b.title = this.audio.muted ? 'Activar el sonido del equipo' : 'Silenciar el sonido del equipo';
  }

  toggleAudio() {
    this.audio.setMuted(!this.audio.muted);
    this.audioIcon();
    if (this.core.ready) this.send(this.core.control(JSON.stringify({ AudioControl: { enabled: !this.audio.muted } })));
  }

  /** Portapapeles de texto en los dos sentidos, como el escritorio (si el navegador lo permite). */
  bindClipboard() {
    if (!this.control) return;
    this.clip = '';
    const push = async () => {
      if (!this.core.ready || !navigator.clipboard || !navigator.clipboard.readText) return;
      try {
        const text = await navigator.clipboard.readText();
        if (text && text !== this.clip && text.length <= 1 << 20) { this.clip = text; this.send(this.core.clipboard(text)); }
      } catch { /* sin permiso o sin foco */ }
    };
    // En el celular leerlo abre un permiso que tapa la pantalla y cierra el teclado: ahí solo a
    // pedido, con «Escribir el portapapeles».
    if (!this.touch) {
      this.on(window, 'focus', push);
      this.on(this.ime, 'focus', push);
    }
    // Archivos del PC soltados sobre la pantalla: al portapapeles del equipo (Ctrl+V allá).
    const stage = $('stage'), hint = $('drop-hint');
    this.on(stage, 'dragover', (e) => { if (e.dataTransfer.types.includes('Files')) { e.preventDefault(); hint.hidden = false; } });
    this.on(stage, 'dragleave', (e) => { if (!stage.contains(e.relatedTarget)) hint.hidden = true; });
    this.on(stage, 'drop', async (e) => {
      e.preventDefault();
      hint.hidden = true;
      const items = await dropped(e.dataTransfer);
      if (items.length) this.files.upload(items, null);
    });
  }

  remoteClipboard(text) {
    this.clip = text;
    if (navigator.clipboard && navigator.clipboard.writeText && document.hasFocus()) navigator.clipboard.writeText(text).catch(() => {});
  }

  finish(reason) {
    if (this.closed) return;
    this.closed = true;
    if (this.touch) this.touch.close();
    this.black.close();
    this.logon.close();
    this.files.close();
    this.extras.close();
    this.audio.close();
    this.board.close();
    this.h264.close();
    clearTimeout(this.noImage);
    clearTimeout(this.dockTimer);
    try { this.ws.close(1000); } catch { /* ya cerrado */ }
    for (const [t, type, fn, opts] of this.handlers) t.removeEventListener(type, fn, opts);
    this.resize.disconnect();
    if (document.fullscreenElement) document.exitFullscreen().catch(() => {});
    try { this.core.free(); } catch { /* ya liberado */ }
    if (session === this) session = null;
    if (this.rebooting && WINDOW_DEVICE) {
      rebootReconnect(WINDOW_DEVICE, this.name);
    } else if (WINDOW_DEVICE) {
      status(`Sesión con ${this.name} terminada`, reason, { actions: true });
    } else {
      show('home');
      document.title = 'AgentDesk Web';
      if (reason) toast(reason);
    }
  }

  close() {
    try { this.send(this.core.terminate()); } catch { /* canal no listo */ }
    this.finish('Sesión cerrada.');
  }
}

$('btn-close').onclick = () => session && session.close();
$('btn-audio').onclick = () => session && session.toggleAudio();
$('btn-cad').onclick = () => session && session.core.ready && session.send(session.core.special_key('Ctrl+Alt+Del'));
$('btn-full').onclick = async () => {
  if (document.fullscreenElement) return document.exitFullscreen();
  await $('viewer').requestFullscreen().catch(() => {});
  // Con Keyboard Lock (Chrome/Edge), Win, Alt+Tab y Esc van al remoto en pantalla completa.
  if (navigator.keyboard && navigator.keyboard.lock) navigator.keyboard.lock().catch(() => {});
  session && session.focusInput();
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
  session.focusInput();
};
$('btn-theme').onclick = () => {
  const light = document.documentElement.dataset.theme === 'light';
  document.documentElement.dataset.theme = light ? '' : 'light';
  try { localStorage.setItem('agentdesk-theme', light ? 'dark' : 'light'); } catch { /* sin almacenamiento */ }
};
window.addEventListener('beforeunload', () => session && session.close());

setupInstall();

if ('serviceWorker' in navigator) navigator.serviceWorker.register('./sw.js').catch(() => {});

for (const el of document.querySelectorAll('[data-app-version]')) el.textContent = 'v' + APP_VERSION;
coreReady = init();
coreReady.then(() => { $('connect-btn').disabled = false; })
  .catch(() => toast('Este navegador no puede ejecutar WebAssembly.', true));

const sshUi = { api, status, show, toast, askPassword, coreReady };
if (WINDOW_DEVICE && WINDOW_SSH) {
  openSsh(sshUi, WINDOW_DEVICE, WINDOW_NAME);
  $('btn-retry').onclick = () => openSsh(sshUi, WINDOW_DEVICE, WINDOW_NAME);
} else if (WINDOW_DEVICE) {
  managedConnect(WINDOW_DEVICE, WINDOW_NAME);
} else {
  show('home');
  $('device-id').focus();
  loadAccount();
}
