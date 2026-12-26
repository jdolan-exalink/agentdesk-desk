// Herramientas del visor web que tiene la app de escritorio: menú de acciones del equipo
// (Ctrl+Alt+Supr, bloquear, cerrar sesión / cambiar usuario, reiniciar y volver a conectar),
// información del equipo (CPU, RAM, discos, sesiones de Windows) y chat con la persona.

import { openMenu } from './menu.js';
import { TOUCH } from './touch.js';
import { isLockNotice } from './black.js';

const $ = (id) => document.getElementById(id);
const esc = (s) => String(s ?? '').replace(/[&<>"']/g, (c) => ({ '&': '&amp;', '<': '&lt;', '>': '&gt;', '"': '&quot;', "'": '&#39;' }[c]));
const svg = (id) => `<svg><use href="#i-${id}"/></svg>`;
const TIME = new Intl.DateTimeFormat('es-AR', { timeStyle: 'short' });

export class Extras {
  /** `session`: Session del visor. `ui`: { toast, api, onReboot }. */
  constructor(session, ui) {
    this.s = session;
    this.ui = ui;
    this.unread = 0;
    this.hw = null;
    this.me = 'Técnico';
    ui.api('auth/me').then((m) => { if (m) this.me = m.display_name || m.email || this.me; }).catch(() => {});
    $('chat-log').innerHTML = '';
    $('btn-more').onclick = (e) => this.menu(e.currentTarget);
    $('btn-chat').onclick = () => this.toggleChat();
    $('chat-close').onclick = () => this.toggleChat(false);
    $('chat-form').onsubmit = (e) => { e.preventDefault(); this.sendChat(); };
    $('info-refresh').onclick = () => this.requestInfo();
    $('btn-more').disabled = !session.control && !TOUCH;
    $('btn-chat').disabled = false;
    this.badge();
  }

  send(msg) { this.s.send(this.s.core.control(JSON.stringify(msg))); }

  action(action, extra = {}) {
    this.send({ SessionAction: { action, target_user: extra.user ?? null, delay_secs: extra.delay ?? null } });
  }

  onMessage(m) {
    const [kind, v] = typeof m === 'string' ? [m, null] : Object.entries(m)[0];
    if (kind === 'Chat' && isLockNotice(v.sender, v.text)) this.s.black.lockNotice();
    else if (kind === 'SessionAction') this.s.logon.onMessage(v.action, v.target_user);
    else if (kind === 'Chat') this.addChat(v.sender || 'Equipo', v.text, false);
    else if (kind === 'HardwareResourcesSnapshot') {
      try { this.hw = JSON.parse(v.resources_json); } catch { this.hw = null; }
      this.renderInfo();
    } else if (kind === 'RebootPending') {
      this.ui.toast(`El equipo se reinicia en ${v.delay_secs} s: ${v.reason}`);
    }
  }

  // -------------------------------------------------------------- acciones

  menu(anchor) {
    const r = anchor.getBoundingClientRect();
    const windows = !this.hw || /windows/i.test(this.hw.os_caption || 'windows');
    const actions = [
      { icon: 'keys', label: 'Ctrl+Alt+Supr', onClick: () => this.s.send(this.s.core.special_key('Ctrl+Alt+Del')) },
      { icon: 'info', label: 'Información del equipo', onClick: () => this.openInfo() },
      this.s.logon.available && windows && { icon: 'key', label: 'Usuario de Windows guardado…', onClick: () => this.s.logon.edit() },
      { sep: true },
      { icon: 'lock', label: 'Bloquear equipo remoto', onClick: () => { this.action('lock'); this.ui.toast('Equipo bloqueado.'); } },
      { icon: 'logout', label: windows ? 'Cerrar sesión de Windows' : 'Cerrar sesión', onClick: () => this.confirm('Cerrar sesión', 'Se cierra la sesión del usuario en el equipo remoto. Lo que no esté guardado se pierde.', 'Cerrar sesión', () => this.action('signout')) },
      { icon: 'user', label: 'Cambiar de usuario', onClick: () => this.action('switch_user') },
      { sep: true },
      { icon: 'refresh', label: 'Reiniciar y volver a conectar', danger: true, onClick: () => this.confirm('Reiniciar el equipo', 'El equipo se reinicia en 5 segundos. Cuando vuelva, esta ventana se conecta sola.', 'Reiniciar', () => { this.action('reboot', { delay: 5 }); this.ui.onReboot(); }) },
    ];
    if (!TOUCH) return openMenu(r.left, r.bottom + 6, actions);
    openMenu(r.right, r.top, [...this.touchItems(r), ...(this.s.control ? [{ sep: true }, ...actions] : [])]);
  }

  /** En el celular, lo que en la PC son botones de la barra. */
  touchItems(r) {
    const tap = (id) => () => $(id).click();
    const quality = $('quality');
    const names = this.s.monitorNames || [];
    return [
      ...(names.length > 1 ? names.map((n, i) => ({
        icon: 'monitor', label: n, check: i === this.s.activeMonitor,
        onClick: () => { this.s.activeMonitor = i; this.s.send(this.s.core.select_monitor(i)); },
      })) : []),
      names.length > 1 && { sep: true },
      { icon: 'message', label: this.unread ? `Chat (${this.unread})` : 'Chat', onClick: tap('btn-chat') },
      { icon: 'folder', label: 'Archivos del equipo', onClick: tap('btn-files') },
      this.s.control && { icon: 'clip', label: 'Escribir el portapapeles', onClick: tap('btn-type') },
      this.s.control && { icon: 'pencil', label: 'Pizarra', onClick: tap('btn-board') },
      { icon: this.s.audio.muted ? 'volume-x' : 'volume', label: this.s.audio.muted ? 'Activar el sonido' : 'Silenciar', onClick: tap('btn-audio') },
      {
        icon: 'gauge', label: `Calidad: ${quality.selectedOptions[0].text}`,
        onClick: () => openMenu(r.right, r.top, [...quality.options].map((o) => ({
          icon: 'gauge', label: o.text, check: o.selected,
          onClick: () => { quality.value = o.value; quality.dispatchEvent(new Event('change')); },
        }))),
      },
      { icon: 'full', label: 'Pantalla completa', onClick: tap('btn-full') },
    ];
  }

  confirm(title, text, ok, fn) {
    const dlg = $('confirm-dialog');
    $('confirm-title').textContent = title;
    $('confirm-text').textContent = text;
    $('confirm-ok').textContent = ok;
    $('confirm-ok').className = 'btn danger';
    dlg.showModal();
    dlg.onclose = () => { if (dlg.returnValue === 'ok') fn(); this.s.focusInput(); };
  }

  // -------------------------------------------------------------- información

  openInfo() {
    $('info-dialog').showModal();
    this.renderInfo();
    this.requestInfo();
  }

  requestInfo() {
    $('info-state').textContent = 'Consultando al equipo…';
    this.send('RequestHardwareResources');
  }

  renderInfo() {
    if (!$('info-dialog').open) return;
    const hw = this.hw;
    if (!hw) { $('info-body').innerHTML = '<p class="faint">Esperando datos del equipo…</p>'; return; }
    $('info-state').textContent = hw.collected_at ? `Actualizado ${TIME.format(new Date(hw.collected_at))}` : '';
    const bar = (pct) => { const p = Math.max(0, Math.min(100, Number(pct) || 0)); return `<span class="meter ${p >= 92 ? 'bad' : p >= 80 ? 'warn' : ''}"><i data-w="${p}"></i></span><b>${p.toFixed(0)} %</b>`; };
    const cpu = hw.cpu || {}, ram = hw.ram || {};
    const rows = [
      ['Equipo', esc(hw.hostname)],
      ['Sistema', esc(hw.os_caption)],
      hw.uptime_hours != null ? ['Encendido hace', esc(hw.uptime_hours >= 48 ? `${(hw.uptime_hours / 24).toFixed(1)} días` : `${hw.uptime_hours} h`)] : null,
      ['CPU', `<div class="info-meter">${bar(cpu.load_pct)}</div><div class="faint">${esc(cpu.name)}${cpu.cores ? ` · ${esc(cpu.cores)} núcleos` : ''}</div>`],
      ['RAM', `<div class="info-meter">${bar(ram.load_pct)}</div><div class="faint">${esc(ram.used_gb)} de ${esc(ram.total_gb)} GB</div>`],
      ...(hw.disks || []).map((d) => [`Disco ${esc(d.drive)}`, `<div class="info-meter">${bar(d.used_pct)}</div><div class="faint">${esc(d.free_gb)} GB libres de ${esc(d.total_gb)} GB${d.label ? ' · ' + esc(d.label) : ''}</div>`]),
      ...(hw.gpus || []).map((g) => ['GPU', `${esc(g.name)}${g.vram_gb ? ` · ${esc(g.vram_gb)} GB` : ''}`]),
    ].filter(Boolean);
    let html = `<dl class="info-grid">${rows.map(([k, v]) => `<dt>${k}</dt><dd>${v}</dd>`).join('')}</dl>`;
    const sessions = hw.windows_sessions || [];
    if (sessions.length) {
      html += `<h3>Sesiones de Windows</h3><div class="info-sessions">${sessions.map((x) => `<div class="info-session">${svg('user')}<span><b>${esc(x.username)}</b> <span class="faint">#${esc(x.id)} · ${esc(x.state)}${x.session_name ? ' · ' + esc(x.session_name) : ''}</span></span><button class="chip" type="button" data-signout="${esc(x.id)}">${svg('logout')}<span>Cerrar sesión</span></button></div>`).join('')}</div>`;
    }
    if (/windows/i.test(hw.os_caption || '')) {
      const lim = hw.rdp_disconnect_limit_min;
      html += `<div class="info-rdp"><span class="faint">${lim ? `Las sesiones RDP desconectadas se cierran solas a los ${esc(lim)} min.` : 'Las sesiones RDP desconectadas quedan abiertas hasta que alguien las cierre.'}</span><button class="chip" type="button" data-rdp="${lim ? 0 : 30}">${lim ? 'Desactivar' : 'Cerrar solas a los 30 min'}</button></div>`;
    }
    $('info-body').innerHTML = html;
    for (const i of $('info-body').querySelectorAll('.meter i')) i.style.setProperty('--w', i.dataset.w + '%');
    for (const b of $('info-body').querySelectorAll('[data-signout]')) {
      b.onclick = () => { this.action('signout', { user: b.dataset.signout }); setTimeout(() => this.requestInfo(), 2500); };
    }
    for (const b of $('info-body').querySelectorAll('[data-rdp]')) {
      b.onclick = () => { this.action('rdp_cleanup', { delay: Number(b.dataset.rdp) }); setTimeout(() => this.requestInfo(), 2500); };
    }
  }

  // -------------------------------------------------------------- chat

  toggleChat(open = $('chat').hidden) {
    if (open && !$('files').hidden) $('fs-close').click();
    $('chat').hidden = !open;
    $('viewer').classList.toggle('with-chat', open);
    $('btn-chat').classList.toggle('on', open);
    if (open) { this.unread = 0; this.badge(); $('chat-input').focus(); } else this.s.focusInput();
  }

  sendChat() {
    const text = $('chat-input').value.trim();
    if (!text) return;
    this.send({ Chat: { sender: this.me, text: text.slice(0, 4000) } });
    $('chat-input').value = '';
    this.addChat(this.me, text, true);
  }

  addChat(sender, text, mine) {
    const div = document.createElement('div');
    div.className = 'chat-msg' + (mine ? ' mine' : '');
    div.innerHTML = `<div class="chat-who"><b></b> <span class="faint">${TIME.format(new Date())}</span></div><div class="chat-text"></div>`;
    div.querySelector('b').textContent = sender;
    div.querySelector('.chat-text').textContent = text;
    $('chat-log').appendChild(div);
    $('chat-log').scrollTop = $('chat-log').scrollHeight;
    if (!mine && $('chat').hidden) { this.unread++; this.badge(); this.ui.toast(`💬 ${sender}: ${text.slice(0, 80)}`); }
  }

  badge() {
    const b = $('chat-badge');
    b.hidden = !this.unread;
    b.textContent = this.unread > 9 ? '9+' : String(this.unread);
    $('btn-more').classList.toggle('unread', this.unread > 0);
  }

  close() {
    $('chat').hidden = true;
    $('viewer').classList.remove('with-chat');
    $('btn-chat').classList.remove('on');
    if ($('info-dialog').open) $('info-dialog').close();
  }
}
