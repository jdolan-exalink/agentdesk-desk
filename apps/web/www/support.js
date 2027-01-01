// Soporte: cola de tickets con su ficha, historial de sesiones y base de conocimiento.
import { $, svg, esc, when, ago, pill, empty, loading, isStaff, call, tabs, ask } from './pages.js';

const TABS = [['tickets', 'life-buoy', 'Tickets'], ['historial', 'clock', 'Sesiones'], ['conocimiento', 'book-open', 'Conocimiento']];
const PRIO = { urgent: 'Urgente', high: 'Alta', normal: 'Normal', low: 'Baja' };
const PRIO_CLS = { urgent: 'err', high: 'warn' };
const SLA = { ok: ['En plazo', 'ok'], warning: ['Por vencer', 'warn'], breached: ['Vencido', 'err'], met: ['Cumplido', 'ok'], missed: ['Fuera de plazo', 'err'] };
const STATUS = { queued: 'En cola', assigned: 'Asignado', closed: 'Cerrado', cancelled: 'Cancelado' };
const SESSION = { active: 'Activa', pending: 'Pendiente', ended: 'Terminada', terminated: 'Terminada', closed: 'Terminada', rejected: 'Rechazada', failed: 'Falló' };
const isOpen = (t) => t.status === 'queued' || t.status === 'assigned';
const hours = (m) => `${Math.floor((m || 0) / 60)}:${String((m || 0) % 60).padStart(2, '0')} h`;
const left = (m) => { const a = Math.abs(m); const t = a >= 1440 ? `${Math.round(a / 1440)} d` : a >= 60 ? `${Math.round(a / 60)} h` : `${a} min`; return m < 0 ? `hace ${t}` : `en ${t}`; };

function slaPill(t) {
  const [label, cls] = SLA[t.sla_state] || [];
  if (!label) return '';
  const live = ['ok', 'warning', 'breached'].includes(t.sla_state) && t.sla_minutes_left != null;
  return pill(label + (live ? ` · ${left(t.sla_minutes_left)}` : ''), cls);
}

export class Support {
  constructor(ctx) {
    Object.assign(this, ctx);
    this.tickets = [];
    this.filter = 'open';
    this.users = [];
    $('sup-q').oninput = () => this.search();
    $('sup-refresh').onclick = () => this.open(this.args);
    $('sup-new').onclick = () => this.editArticle(null);
    $('sup-filter').onclick = (e) => {
      const b = e.target.closest('[data-f]');
      if (!b) return;
      this.filter = b.dataset.f;
      this.renderTickets();
    };
  }

  async open(args = []) {
    this.args = args;
    const tab = TABS.some(([k]) => k === args[0]) ? args[0] : 'tickets';
    const id = args[1];
    const changed = tab !== this.tab;
    this.tab = tab;
    if (changed) $('sup-q').value = '';
    tabs($('sup-tabs'), TABS, tab, 'soporte');
    $('sup-filter').hidden = tab !== 'tickets';
    $('sup-new').hidden = tab !== 'conocimiento' || !isStaff(this.me);
    $('sup-q').placeholder = { tickets: 'Buscar ticket, persona o empresa', historial: 'Buscar equipo', conocimiento: 'Buscar: impresora, VPN…' }[tab];
    $('soporte').classList.toggle('has-detail', Boolean(id));
    if (changed) { $('sup-list').innerHTML = loading(); }
    if (!id) $('sup-detail').innerHTML = tab === 'historial' ? '' : empty(tab === 'tickets' ? 'Elegí un ticket para ver la ficha.' : 'Elegí un artículo para leerlo.', tab === 'tickets' ? 'life-buoy' : 'book-open');
    $('soporte').classList.toggle('single', tab === 'historial');
    try {
      if (tab === 'tickets') await Promise.all([this.loadTickets(), id ? this.ticket(id) : null]);
      else if (tab === 'historial') await this.loadSessions();
      else await Promise.all([this.loadKb(), id ? this.article(id) : null]);
    } catch (e) { $('sup-list').innerHTML = empty(e.message, 'alert'); }
  }

  search() {
    if (this.tab === 'tickets') return this.renderTickets();
    if (this.tab === 'historial') return this.renderSessions();
    clearTimeout(this.kbTimer);
    this.kbTimer = setTimeout(() => this.loadKb().catch((e) => this.toast(e.message, true)), 250);
    return undefined;
  }

  // ------------------------------------------------------------------ tickets

  async loadTickets() {
    this.tickets = await call('tickets');
    if (this.tab === 'tickets') this.renderTickets();
  }

  renderTickets() {
    const q = $('sup-q').value.trim().toLowerCase();
    const n = { open: 0, mine: 0, closed: 0 };
    const kind = (t, f) => (f === 'closed' ? !isOpen(t) : isOpen(t) && (f !== 'mine' || t.assigned_to === this.me.id));
    for (const t of this.tickets) for (const f of Object.keys(n)) if (kind(t, f)) n[f]++;
    $('sup-filter').innerHTML = [['open', 'Abiertos'], ['mine', 'Míos'], ['closed', 'Cerrados']]
      .map(([k, l]) => `<button type="button" class="fchip${k === this.filter ? ' on' : ''}" data-f="${k}" aria-pressed="${k === this.filter}">${l} <b>${n[k]}</b></button>`).join('');
    const rows = this.tickets.filter((t) => kind(t, this.filter)
      && (!q || [t.public_code, t.requester_name, t.company_name, t.description, t.category].some((v) => (v || '').toLowerCase().includes(q))));
    $('sup-list').innerHTML = rows.map((t) => `<a class="item${t.id === this.args[1] ? ' on' : ''}" href="#soporte/tickets/${esc(t.id)}">
      <span class="lead ${PRIO_CLS[t.priority] || (isOpen(t) ? '' : 'off')}">${svg(isOpen(t) ? 'life-buoy' : 'check')}</span>
      <span class="body"><strong>${esc(t.requester_name)}${t.company_name ? ` <em>· ${esc(t.company_name)}</em>` : ''}</strong>
        <small class="two">${esc(t.description)}</small>
        <span class="pills"><span class="mono">${esc(t.public_code)}</span>${PRIO_CLS[t.priority] ? pill(PRIO[t.priority], PRIO_CLS[t.priority]) : ''}${t.assigned_name ? pill(t.assigned_name) : pill(STATUS[t.status] || t.status)}${slaPill(t)}</span></span>
      <small class="when">${esc(ago(t.created_at))}</small></a>`).join('')
      || empty(q ? 'Nada coincide con la búsqueda.' : { open: 'No hay tickets abiertos.', mine: 'No tenés tickets asignados.', closed: 'Todavía no hay tickets cerrados.' }[this.filter], 'check');
  }

  async ticket(id) {
    const box = $('sup-detail');
    if (this.shown !== id) box.innerHTML = loading();
    this.shown = id;
    try {
      const staff = isStaff(this.me);
      const [d, users] = await Promise.all([call(`tickets/${id}/detail`), staff && !this.users.length ? call('users').catch(() => []) : this.users]);
      this.users = users.filter((u) => u.is_active && !['client', 'auditor'].includes(u.role));
      if (this.args[1] !== id) return;
      this.renderTicket(d, staff);
    } catch (e) { box.innerHTML = empty(e.message, 'alert'); }
  }

  renderTicket(d, staff) {
    const t = d.ticket;
    const open = isOpen(t);
    const box = $('sup-detail');
    const sel = (opts, cur) => opts.map(([v, l]) => `<option value="${esc(v)}"${v === (cur || '') ? ' selected' : ''}>${esc(l)}</option>`).join('');
    box.innerHTML = `<header class="dt-head"><a class="icon back" href="#soporte/tickets" title="Volver">${svg('chevron-left')}</a>
        <div><h2>${esc(t.requester_name)}</h2><small class="mono">${esc(t.public_code)}</small></div></header>
      <div class="pills">${pill(STATUS[t.status] || t.status, t.status === 'queued' ? 'warn' : open ? 'ok' : '')}${slaPill(t)}${t.escalation_level > 0 ? pill(`Escalado nivel ${t.escalation_level}`, 'warn') : ''}</div>
      <p class="desc">${esc(t.description)}</p>
      ${open && staff ? `<div class="btns">${t.status === 'queued' ? `<button class="btn primary" data-do="claim">${svg('hand')}Reclamar</button>` : ''}
        ${t.device_id ? `<button class="btn${t.status === 'queued' ? '' : ' primary'}" data-do="connect">${svg('cable')}Conectar</button>` : ''}
        <button class="btn" data-do="resolve">${svg('check')}Resolver</button><button class="btn" data-do="escalate">${svg('arrow-up')}Escalar</button></div>
      <div class="two-col"><label>Prioridad<select data-set="priority">${sel(Object.entries(PRIO), t.priority)}</select></label>
        <label>Asignado<select data-set="assign">${sel([['', 'Sin asignar'], ...this.users.map((u) => [u.id, u.display_name])], t.assigned_to)}</select></label></div>` : ''}
      ${!open && staff ? `<div class="btns"><button class="btn" data-do="kb">${svg('book-open')}Guardar en la base de conocimiento</button></div>` : ''}
      <dl class="facts"><dt>Contacto</dt><dd>${esc(t.requester_contact)}</dd><dt>Empresa</dt><dd>${esc(t.company_name || '—')}</dd><dt>Categoría</dt><dd>${esc(t.category)}</dd>
        <dt>Entró</dt><dd>${esc(when(t.created_at))}</dd>
        <dt>Primera respuesta</dt><dd>${t.first_response_at ? esc(when(t.first_response_at)) : `pendiente, vence ${esc(when(t.first_response_due_at))}`}</dd>
        <dt>Resolución</dt><dd>${t.resolved_at ? esc(when(t.resolved_at)) : `pendiente, vence ${esc(when(t.resolve_due_at))}`}</dd></dl>
      ${d.kb_suggestions.length ? `<h3>Artículos que pueden servir</h3>${d.kb_suggestions.map((a) => `<a class="item" href="#soporte/conocimiento/${esc(a.id)}"><span class="lead">${svg('book-open')}</span><span class="body"><strong>${esc(a.title)}</strong><small>${esc(a.excerpt)}</small></span></a>`).join('')}` : ''}
      <h3>Conversación</h3>
      <div class="talk">${d.comments.map((c) => `<article class="msg${c.is_internal ? ' internal' : ''}"><small><b>${esc(c.author_name)}</b> · ${c.is_internal ? 'nota interna' : 'respuesta'} · ${esc(when(c.created_at))}</small><p>${esc(c.body)}</p></article>`).join('') || '<p class="faint">Sin mensajes todavía.</p>'}</div>
      ${staff ? `<form class="reply"><textarea rows="3" maxlength="4000" placeholder="Escribí una nota o una respuesta" aria-label="Mensaje" required></textarea>
        <div class="row"><label class="check grow"><input type="checkbox" name="public"> Enviar al cliente</label><button class="btn primary">${svg('send')}Agregar</button></div></form>` : ''}
      <h3>Tiempo <small>${esc(hours(t.billable_minutes))} facturable · ${esc(hours(t.total_minutes))} total</small></h3>
      ${d.time_entries.map((e) => `<div class="item"><span class="body"><strong>${esc(e.note || 'Sin nota')}</strong><small>${esc(e.user_name)} · ${esc(e.work_date)}${e.billable ? '' : ' · no facturable'}</small></span><span class="mono">${esc(hours(e.minutes))}</span>${e.user_id === this.me.id || this.isAdmin ? `<button class="icon" data-deltime="${esc(e.id)}" title="Borrar">${svg('trash')}</button>` : ''}</div>`).join('')}
      ${staff ? `<div class="btns"><button class="btn sm" data-do="time">${svg('plus')}Cargar tiempo</button>${d.sessions.some((s) => !s.logged && s.duration_seconds) ? `<button class="btn sm" data-do="fromsess">${svg('clock')}Cargar las sesiones</button>` : ''}</div>` : ''}
      ${d.sessions.length ? `<h3>Sesiones remotas</h3>${d.sessions.map((s) => `<div class="item"><span class="body"><strong>${esc(s.hostname)}</strong><small>${esc(s.technician_name)} · ${esc(when(s.started_at))}</small></span><span class="mono">${s.duration_seconds != null ? Math.ceil(s.duration_seconds / 60) + ' min' : ''}</span></div>`).join('')}` : ''}`;

    const path = `tickets/${t.id}`;
    const refresh = () => Promise.all([this.ticket(t.id), this.loadTickets()]);
    const act = async (fn, msg) => { try { await fn(); if (msg) this.toast(msg); await refresh(); } catch (e) { this.toast(e.message, true); } };
    const does = {
      claim: () => act(() => call(`${path}/claim`, { method: 'POST' }), 'Ticket asignado a vos.'),
      connect: () => this.connect(t.device_id, t.device_hostname || t.requester_name),
      fromsess: () => act(() => call(`${path}/time/from-sessions`, { body: { billable: true } }), 'Sesiones cargadas.'),
      kb: async () => { try { const a = await call(`${path}/kb`, { body: {} }); location.hash = `soporte/conocimiento/${a.id}`; } catch (e) { this.toast(e.message, true); } },
      escalate: () => ask({
        title: 'Escalar ticket', ok: 'Escalar',
        fields: [{ name: 'reason', label: 'Motivo', rows: 3, required: true }, { name: 'to', label: 'Pasarlo a', options: [['', 'No reasignar'], ...this.users.filter((u) => u.id !== t.assigned_to).map((u) => [u.id, u.display_name])] }],
        submit: (v) => call(`${path}/escalate`, { body: { reason: v.reason, to_user_id: v.to || null } }),
      }).then((v) => v && refresh()),
      resolve: () => ask({
        title: 'Resolver y cerrar', ok: 'Cerrar ticket',
        fields: [{ name: 'outcome', label: 'Resultado', options: [['resolved', 'Resuelto'], ['partial', 'Resolución parcial'], ['unresolved', 'Sin solución']] },
          { name: 'resolution_summary', label: 'Qué se hizo', rows: 5, required: true, max: 4000, placeholder: 'Qué se diagnosticó, qué se hizo y qué queda pendiente' }],
        extra: { label: 'Borrador con IA', run: async (i) => { i.resolution_summary.value = ((await call(`${path}/ai-resolution`, { method: 'POST' })).draft || '').slice(0, 4000); } },
        submit: (v) => call(`${path}/resolve`, { body: v }),
      }).then((v) => v && refresh()),
      time: () => ask({
        title: 'Cargar tiempo', ok: 'Cargar',
        fields: [{ name: 'minutes', label: 'Minutos', type: 'number', required: true }, { name: 'note', label: 'Qué se hizo', max: 500 }, { name: 'billable', label: 'Facturable', type: 'checkbox', value: true }],
        submit: (v) => call(`${path}/time`, { body: { minutes: parseInt(v.minutes, 10), note: v.note, billable: v.billable } }),
      }).then((v) => v && refresh()),
    };
    for (const b of box.querySelectorAll('[data-do]')) b.onclick = () => does[b.dataset.do]();
    for (const b of box.querySelectorAll('[data-deltime]')) b.onclick = () => act(() => call(`${path}/time/${b.dataset.deltime}`, { method: 'DELETE' }));
    for (const s of box.querySelectorAll('[data-set]')) {
      s.onchange = () => act(() => call(path, { method: 'PATCH', body: s.dataset.set === 'priority' ? { priority: s.value } : s.value ? { assign_to: s.value } : { unassign: true } }), 'Guardado.');
    }
    const form = box.querySelector('.reply');
    if (form) {
      form.onsubmit = (e) => {
        e.preventDefault();
        const text = form.querySelector('textarea').value.trim();
        if (text) act(() => call(`${path}/comments`, { body: { body: text, is_internal: !form.elements.public.checked } }));
      };
    }
  }

  // ------------------------------------------------------------------ historial de sesiones

  async loadSessions() {
    this.sessions = await call('sessions');
    this.renderSessions();
  }

  renderSessions() {
    const q = $('sup-q').value.trim().toLowerCase();
    const dv = this.devices();
    const name = (s) => { const d = dv.byId(s.device_id); return d ? dv.name(d) : 'Equipo eliminado'; };
    const rows = this.sessions.map((s) => [s, name(s)]).filter(([, n]) => !q || n.toLowerCase().includes(q)).slice(0, 200);
    $('sup-list').innerHTML = rows.map(([s, n]) => {
      const on = s.status === 'active' || s.status === 'pending';
      return `<div class="item"><span class="lead ${on ? 'ok' : 'off'}">${svg('monitor')}</span><span class="body"><strong>${esc(n)}</strong><small>${esc(when(s.created_at))} · ${s.allow_control ? 'control' : 'solo ver'}</small></span>${pill(SESSION[s.status] || s.status, on ? 'ok' : '')}${dv.byId(s.device_id) ? `<button class="icon" data-connect="${esc(s.device_id)}" title="Conectar">${svg('cable')}</button>` : ''}</div>`;
    }).join('') || empty('No hay sesiones para mostrar.', 'clock');
    for (const b of $('sup-list').querySelectorAll('[data-connect]')) b.onclick = () => this.connect(b.dataset.connect, dv.name(dv.byId(b.dataset.connect)));
  }

  // ------------------------------------------------------------------ base de conocimiento

  async loadKb() {
    const q = $('sup-q').value.trim();
    const list = await call('kb' + (q ? `?q=${encodeURIComponent(q)}` : ''));
    if (this.tab !== 'conocimiento') return;
    $('sup-list').innerHTML = list.map((a) => `<a class="item${a.id === this.args[1] ? ' on' : ''}" href="#soporte/conocimiento/${esc(a.id)}"><span class="lead">${svg('book-open')}</span>
      <span class="body"><strong>${esc(a.title)}</strong><small class="two">${esc(a.excerpt)}</small><span class="pills">${pill(a.visibility === 'public' ? 'Pública' : 'Interna', a.visibility === 'public' ? 'ok' : '')}${a.tags.map((t) => pill(t)).join('')}</span></span></a>`).join('')
      || empty(q ? 'Nada coincide con la búsqueda.' : 'Todavía no hay artículos. También se crean desde un ticket cerrado.', 'book-open');
  }

  async article(id) {
    const box = $('sup-detail');
    this.shown = id;
    box.innerHTML = loading();
    try {
      const a = await call(`kb/${id}`);
      if (this.args[1] !== id) return;
      box.innerHTML = `<header class="dt-head"><a class="icon back" href="#soporte/conocimiento" title="Volver">${svg('chevron-left')}</a><div><h2>${esc(a.title)}</h2><small>${esc(a.updated_by_name || a.created_by_name)} · ${esc(when(a.updated_at))}</small></div>
        ${isStaff(this.me) ? `<button class="icon" data-do="edit" title="Editar">${svg('pencil')}</button><button class="icon" data-do="del" title="Borrar">${svg('trash')}</button>` : ''}</header><div class="desc article">${esc(a.body)}</div>`;
      const on = (k, fn) => { const b = box.querySelector(`[data-do=${k}]`); if (b) b.onclick = fn; };
      on('edit', () => this.editArticle(a));
      on('del', () => ask({ title: '¿Borrar este artículo?', text: a.title, ok: 'Borrar', danger: true, submit: () => call(`kb/${id}`, { method: 'DELETE' }) }).then((v) => { if (v) location.hash = 'soporte/conocimiento'; }));
    } catch (e) { box.innerHTML = empty(e.message, 'alert'); }
  }

  async editArticle(a) {
    let saved;
    await ask({
      title: a ? 'Editar artículo' : 'Nuevo artículo',
      fields: [{ name: 'title', label: 'Título', value: a?.title, required: true, max: 200 }, { name: 'body', label: 'Contenido', value: a?.body, rows: 10, required: true, max: 20000 },
        { name: 'tags', label: 'Etiquetas', value: (a?.tags || []).join(', '), hint: 'Separadas por coma' },
        { name: 'visibility', label: 'Visible para', value: a?.visibility || 'internal', options: [['internal', 'Solo técnicos'], ['public', 'También clientes (portal)']] }],
      submit: async (v) => {
        saved = await call(a ? `kb/${a.id}` : 'kb', { method: a ? 'PUT' : 'POST', body: { ...v, tags: v.tags.split(',').map((t) => t.trim()).filter(Boolean) } });
      },
    });
    if (!saved) return;
    if (this.args[1] === saved.id) this.open(this.args); else location.hash = `soporte/conocimiento/${saved.id}`;
  }
}
