// Terminal SSH en el navegador para servidores Linux con el agente de AgentDesk.
//
// El servidor abre un túnel por el relay hasta 127.0.0.1:22 del equipo (POST devices/<id>/ssh,
// igual que la app de escritorio). El cliente SSH corre en el núcleo WebAssembly (russh), así
// que el cifrado es de punta a punta; la terminal es xterm.js (vendor/, licencia MIT).
// Usuarios y contraseñas se guardan cifrados en la cuenta (ssh-credentials), como en el escritorio.

import { WebSsh } from './pkg/agentdesk_web_core.js';

const HOSTKEYS = 'agentdesk.ssh.hostkeys';
const LAST_USER = 'agentdesk.ssh.user.';
const $ = (id) => document.getElementById(id);

function hostkeys() {
  try { return JSON.parse(localStorage.getItem(HOSTKEYS) || '{}') || {}; } catch { return {}; }
}
function setHostkey(id, fp) {
  const all = hostkeys();
  if (fp) all[id] = fp; else delete all[id];
  try { localStorage.setItem(HOSTKEYS, JSON.stringify(all)); } catch { /* sin almacenamiento */ }
}

let xtermReady = null;
function loadXterm() {
  if (window.Terminal && window.FitAddon) return Promise.resolve();
  if (!xtermReady) {
    const css = document.createElement('link');
    css.rel = 'stylesheet';
    css.href = 'vendor/xterm.css';
    document.head.appendChild(css);
    const script = (src) => new Promise((resolve, reject) => {
      const s = document.createElement('script');
      s.src = src;
      s.onload = resolve;
      s.onerror = () => reject(new Error('No se pudo cargar la terminal.'));
      document.head.appendChild(s);
    });
    xtermReady = script('vendor/csp-style.js').then(() => script('vendor/xterm.js'))
      .then(() => Promise.all([script('vendor/addon-fit.js'), script('vendor/addon-webgl.js').catch(() => {})]));
  }
  return xtermReady;
}

/** Pide usuario y contraseña SSH. `creds`: usuarios guardados en la cuenta. */
function askLogin(name, creds, user, note) {
  const dlg = $('ssh-dialog');
  $('ssh-title').textContent = `SSH a ${name || 'el servidor'}`;
  $('ssh-note').textContent = note || '';
  $('ssh-note').hidden = !note;
  $('ssh-users').innerHTML = creds.map((c) => `<option value="${c.username.replace(/"/g, '')}"></option>`).join('');
  $('ssh-user').value = user || '';
  $('ssh-pass').value = '';
  const hint = () => {
    const c = creds.find((x) => x.username === $('ssh-user').value.trim());
    $('ssh-pass').placeholder = c && c.has_password ? 'Guardada en tu cuenta (dejala vacía)' : '';
  };
  $('ssh-user').oninput = hint;
  hint();
  dlg.showModal();
  (user ? $('ssh-pass') : $('ssh-user')).focus();
  return new Promise((resolve) => {
    dlg.onclose = () => {
      if (dlg.returnValue !== 'ok') return resolve(null);
      resolve({ user: $('ssh-user').value.trim(), password: $('ssh-pass').value, save: $('ssh-save').checked });
    };
  });
}

/**
 * Abre la terminal SSH contra un agente Linux. `ui`: { api, status, show, toast, askPassword, coreReady }.
 */
export async function openSsh(ui, deviceId, name) {
  const { api, status, show, toast } = ui;
  document.title = `SSH · ${name || 'Servidor'} · AgentDesk`;
  status(`SSH a ${name || 'el servidor'}`, 'Preparando la terminal…', { busy: true });
  let creds = [];
  try { creds = (await api(`devices/${deviceId}/ssh-credentials`)) || []; } catch { /* sin guardados */ }
  if (!Array.isArray(creds)) creds = [];
  let user = localStorage.getItem(LAST_USER + deviceId) || (creds[0] && creds[0].username) || '';
  let devicePw = null;
  let note = '';
  // Con un usuario y su contraseña guardados se entra directo, como en el escritorio.
  let quick = creds.find((c) => c.username === user && c.has_password);
  let again = null;

  for (;;) {
    let login;
    if (again) {
      login = again;
      again = null;
    } else if (quick) {
      login = { user: quick.username, password: '', save: false };
      quick = null;
    } else {
      login = await askLogin(name, creds, user, note);
      if (!login) return status('SSH cancelado', 'No se abrió la terminal.', { actions: true });
    }
    if (!/^[A-Za-z0-9._-]{1,32}$/.test(login.user)) { note = 'Usuario no válido.'; continue; }
    user = login.user;
    let password = login.password;
    if (!password) {
      try {
        password = (await api(`devices/${deviceId}/ssh-credentials/reveal`, { method: 'POST', body: { username: user } })).password;
      } catch { note = `No hay contraseña guardada para ${user}: escribila.`; continue; }
    }
    status(`SSH a ${name || 'el servidor'}`, 'Abriendo el túnel…', { busy: true });
    let t;
    try {
      t = await api(`devices/${deviceId}/ssh`, { method: 'POST', body: { device_password: devicePw } });
    } catch (e) {
      if (e.code === 'device_password_required') {
        const pw = await ui.askPassword(name, devicePw !== null);
        if (!pw) return status('Hace falta la contraseña', 'Este servidor tiene contraseña de acceso de AgentDesk.', { actions: true });
        devicePw = pw.password;
        again = login;
        continue;
      }
      return status('No se pudo abrir SSH', e.message || String(e), { actions: true });
    }
    const res = await runTerminal(ui, t, name, user, password, deviceId);
    if (res.ok) {
      localStorage.setItem(LAST_USER + deviceId, user);
      if (login.save && login.password) {
        api(`devices/${deviceId}/ssh-credentials`, { method: 'PUT', body: { username: user, password: login.password } })
          .then(() => toast(`Contraseña de ${user} guardada en tu cuenta.`))
          .catch((e) => toast(`No se guardó la contraseña: ${e.message}`, true));
      }
      return;
    }
    if (res.auth) { note = 'Usuario o contraseña incorrectos.'; continue; }
    if (res.hostkey) {
      status('¡La huella del servidor cambió!',
        `Esperada ${hostkeys()[deviceId]}, recibida ${res.hostkey}. Si reinstalaste el servidor, confiá en la nueva; si no, puede ser un ataque.`,
        { actions: true });
      $('btn-retry').lastChild.textContent = 'Confiar en la nueva huella';
      $('btn-retry').onclick = () => { setHostkey(deviceId, res.hostkey); openSsh(ui, deviceId, name); };
      return;
    }
    return status('No se pudo abrir SSH', res.error, { actions: true });
  }
}

let current = null;

async function runTerminal(ui, t, name, user, password, deviceId) {
  const { api, show, status } = ui;
  await ui.coreReady;
  await loadXterm();
  const url = new URL(t.relay_path, location.href);
  url.protocol = location.protocol === 'https:' ? 'wss:' : 'ws:';
  url.searchParams.set('role', 'viewer');
  url.searchParams.set('token', t.viewer_relay_token);
  const ws = new WebSocket(url);
  ws.binaryType = 'arraybuffer';
  const ssh = new WebSsh((bytes) => { if (ws.readyState === WebSocket.OPEN) ws.send(bytes); });
  ws.onmessage = (ev) => ssh.feed(new Uint8Array(ev.data));
  const terminate = () => api(`sessions/${t.session_id}/terminate`, { method: 'POST', body: {} }).catch(() => {});
  try {
    await new Promise((resolve, reject) => {
      ws.onopen = resolve;
      ws.onerror = () => reject(new Error('El servidor no abrió el túnel SSH (¿el agente está conectado?).'));
    });
  } catch (e) {
    terminate();
    return { error: e.message };
  }
  let closed = false;
  ws.onclose = () => ssh.eof();

  show('term');
  $('term-name').textContent = `${user}@${name || 'servidor'}`;
  $('term-box').textContent = '';
  const term = new window.Terminal({
    cursorBlink: true,
    fontFamily: 'ui-monospace, "Cascadia Mono", Consolas, Menlo, monospace',
    fontSize: 14,
    scrollback: 5000,
    theme: { background: '#0D0F14', foreground: '#E9ECF2', cursor: '#3B7BFF', selectionBackground: '#2C3241' },
  });
  const fit = new window.FitAddon.FitAddon();
  term.loadAddon(fit);
  term.open($('term-box'));
  window.agentdeskTerm = term; // para las pruebas automáticas (leer lo que muestra)
  // Dibujo por WebGL: más rápido y sin estilos en línea (los bloquea la política de seguridad).
  if (window.WebglAddon) {
    try {
      const gl = new window.WebglAddon.WebglAddon();
      gl.onContextLoss(() => gl.dispose());
      term.loadAddon(gl);
    } catch { /* sin WebGL: queda el dibujo normal */ }
  }
  fit.fit();
  term.write('\x1b[90mConectando por SSH…\x1b[0m\r\n');

  const end = (why) => {
    if (closed) return;
    closed = true;
    current = null;
    resize.disconnect();
    try { ws.close(); } catch { /* ya cerrado */ }
    terminate();
    term.write(`\r\n\x1b[90m${why}\x1b[0m\r\n`);
    $('term-state').textContent = why;
    $('term-dot').className = 'dot';
    $('term-reconnect').hidden = false;
  };
  const resize = new ResizeObserver(() => { try { fit.fit(); ssh.resize(term.cols, term.rows); } catch { /* aún no */ } });

  let fp;
  try {
    fp = await ssh.connect(user, password, hostkeys()[deviceId] || '', term.cols, term.rows,
      (d) => term.write(d), (why) => end(why));
  } catch (e) {
    closed = true;
    try { ws.close(); } catch { /* ya cerrado */ }
    terminate();
    term.dispose();
    const msg = String(e && e.message || e);
    if (msg.startsWith('auth:')) return { auth: true };
    if (msg.startsWith('hostkey:')) return { hostkey: msg.slice(8) };
    return { error: msg };
  }
  if (fp && !hostkeys()[deviceId]) setHostkey(deviceId, fp);
  term.reset();
  $('term-state').textContent = 'Conectado';
  $('term-dot').className = 'dot ok';
  $('term-reconnect').hidden = true;
  const enc = new TextEncoder();
  term.onData((s) => ssh.input(enc.encode(s)));
  term.onBinary((s) => ssh.input(Uint8Array.from(s, (c) => c.charCodeAt(0) & 255)));
  resize.observe($('term-box'));
  ssh.resize(term.cols, term.rows);
  term.focus();
  current = { close: () => { ssh.close(); end('Sesión cerrada.'); } };
  $('term-close').onclick = () => { if (current) current.close(); window.close(); };
  $('term-reconnect').onclick = () => openSsh(ui, deviceId, name);
  $('term-paste').onclick = async () => {
    try { const text = await navigator.clipboard.readText(); if (text) ssh.input(enc.encode(text)); } catch { ui.toast('El navegador no dio acceso al portapapeles.', true); }
    term.focus();
  };
  window.addEventListener('beforeunload', () => current && current.close(), { once: true });
  return { ok: true };
}
