// Informes: salud de cada equipo (en vivo y últimas 24 h, alertas y actividad), tickets y uso.
import { $, svg, esc, when, ago, pill, empty, loading, call, tabs, ask, area, ring, level } from './pages.js';
import { alertRow, bindAlerts, activeAlert } from './alerts.js';

const TABS = [['equipos', 'monitor', 'Equipos'], ['soporte', 'life-buoy', 'Soporte'], ['uso', 'chart', 'Uso']];
const pct = (v) => (v == null ? '—' : `${Math.round(v)} %`);
const hours = (m) => `${Math.floor((m || 0) / 60)}:${String(Math.round(m || 0) % 60).padStart(2, '0')} h`;
const mins = (m) => (m == null ? '—' : m < 60 ? `${Math.round(m)} min` : `${(m / 60).toFixed(1)} h`);
const rate = (bps) => (bps >= 1e6 ? `${(bps / 1e6).toFixed(1)} MB/s` : `${Math.round((bps || 0) / 1e3)} kB/s`);
const stat = (label, value) => `<div class="stat"><small>${esc(label)}</small><b>${esc(value)}</b></div>`;
const day = (d) => `${d.getFullYear()}-${String(d.getMonth() + 1).padStart(2, '0')}-${String(d.getDate()).padStart(2, '0')}`;

export class Reports {
  constructor(ctx) {
    Object.assign(this, ctx);
    this.tokens = new Map(); // permiso de 30 min de los equipos no administrados (solo en memoria)
    $('rep-refresh').onclick = () => this.open(this.args);
    $('rep-q').oninput = () => this.renderDevices();
  }

  async open(args = []) {
    this.close();
    this.args = args;
    const tab = TABS.some(([k]) => k === args[0]) ? args[0] : 'equipos';
    const id = tab === 'equipos' ? args[1] : undefined;
    if (this.tab !== tab) $('rep-list').innerHTML = loading();
    this.tab = tab;
    tabs($('rep-tabs'), TABS, tab, 'informes');
    $('rep-search').hidden = tab !== 'equipos';
    $('informes').classList.toggle('single', tab !== 'equipos');
    $('informes').classList.toggle('has-detail', Boolean(id));
    if (tab === 'equipos' && !id) $('rep-detail').innerHTML = empty('Elegí un equipo para ver su informe.', 'activity');
    try {
      if (tab === 'equipos') await Promise.all([this.loadDevices(), id ? this.device(id) : null]);
      else if (tab === 'soporte') await this.support();
      else await this.usage();
    } catch (e) { if (this.tab === tab) $('rep-list').innerHTML = empty(e.message, 'alert'); }
  }

  /** Al salir de la página o cambiar de equipo se corta la lectura en vivo. */
  close() { clearTimeout(this.timer); this.live = null; }

  // ------------------------------------------------------------------ equipos

  async loadDevices() {
    const feed = await call('alerts/feed?hours=24').catch(() => []);
    this.counts = new Map();
    for (const a of feed.filter(activeAlert)) {
      const c = this.counts.get(a.device_id) || { n: 0, cls: 'warn' };
      c.n++;
      if (a.severity === 'critical') c.cls = 'err';
      this.counts.set(a.device_id, c);
    }
    if (this.tab === 'equipos') this.renderDevices();
  }

  renderDevices() {
    const dv = this.devices();
    const q = $('rep-q').value.trim().toLowerCase();
    const row = (d) => {
      const c = this.counts && this.counts.get(d.id);
      const on = d.status === 'online';
      return `<a class="item slim${d.id === this.args[1] ? ' on' : ''}" href="#informes/equipos/${esc(d.id)}"><span class="lead">${svg(dv.icon(d))}</span><span class="body"><strong>${esc(dv.name(d))}</strong></span>${c ? pill(c.n, c.cls) : ''}<i class="state ${on ? 'ok' : ''}" title="${on ? 'En línea' : 'Apagado'}"></i></a>`;
    };
    $('rep-list').innerHTML = dv.folders().filter((f) => !f.virtual).map((f) => {
      const items = f.items.filter((d) => !q || [dv.name(d), d.hostname, d.public_code].some((v) => (v || '').toLowerCase().includes(q)));
      return items.length ? `<h3>${esc(f.name)}</h3>${items.map(row).join('')}` : '';
    }).join('') || empty(q ? 'Nada coincide con la búsqueda.' : 'Todavía no tenés equipos.', 'monitor');
  }

  headers(id) { const t = this.tokens.get(id); return t ? { 'x-device-access': t } : {}; }

  async device(id) {
    const box = $('rep-detail');
    box.innerHTML = loading();
    let r;
    try { r = await call(`devices/${id}/report`, { headers: this.headers(id) }); } catch (e) {
      if (this.args[1] !== id) return;
      if (e.code.startsWith('device_locked')) return void this.locked(id);
      box.innerHTML = `${this.head(id)}${empty(e.message, 'alert')}`;
      return;
    }
    if (this.args[1] === id) this.renderDevice(id, r);
  }

  head(id, d = {}) {
    const dv = this.devices();
    const dev = dv.byId(id);
    return `<header class="dt-head"><a class="icon back" href="#informes" title="Volver">${svg('chevron-left')}</a><div><h2>${esc(dev ? dv.name(dev) : d.hostname || 'Equipo')}</h2><small>${esc([d.public_code || dev?.public_code, d.os_name || dev?.os_name, d.agent_version && `agente ${d.agent_version}`].filter(Boolean).join(' · '))}</small></div>
      ${dev ? `<button class="btn sm primary" data-do="connect">${svg('cable')}Conectar</button>` : ''}</header>`;
  }

  bindHead(id) {
    const b = $('rep-detail').querySelector('[data-do=connect]');
    if (b) b.onclick = () => this.connect(id, this.devices().name(this.devices().byId(id)));
  }

  locked(id) {
    const box = $('rep-detail');
    box.innerHTML = `${this.head(id)}<form class="lock card"><span class="lead">${svg('lock')}</span><p>Este equipo no está administrado. Escribí su contraseña para ver el informe durante 30 minutos.</p>
      <input type="password" autocomplete="off" required aria-label="Contraseña del equipo" placeholder="Contraseña del equipo">${this.isAdmin ? '<label class="check"><input type="checkbox" name="manage"> Administrarlo y no volver a pedirla</label>' : ''}
      <p class="bad-note" role="alert" hidden></p><button class="btn primary">Ver informe</button></form>`;
    this.bindHead(id);
    const form = box.querySelector('form');
    form.onsubmit = async (e) => {
      e.preventDefault();
      const btn = form.querySelector('button');
      const body = { device_password: form.querySelector('[type=password]').value };
      btn.disabled = true;
      try {
        if (form.elements.manage?.checked) await call(`devices/${id}/manage`, { body });
        else this.tokens.set(id, (await call(`devices/${id}/unlock`, { body })).token);
        await this.device(id);
      } catch (ex) { const n = form.querySelector('.bad-note'); n.textContent = ex.message; n.hidden = false; btn.disabled = false; }
    };
  }

  renderDevice(id, r) {
    const box = $('rep-detail');
    const d = r.device;
    const st = r.stats_24h;
    const col = (k) => r.series_24h.map((x) => x[k]);
    const chart = (title, info, values, cls) => `<div class="cell"><div class="cell-head"><span>${title}</span><b>${esc(info)}</b></div>${area(values, cls)}</div>`;
    const alerts = r.alerts.filter(activeAlert);
    const acts = [
      ...r.sessions.map((s) => ({ t: s.created_at, icon: 'monitor', text: `Sesión de ${s.technician || 'un técnico'}`, sub: s.ended_at && s.started_at ? mins((Date.parse(s.ended_at) - Date.parse(s.started_at)) / 60000) : '' })),
      ...r.tasks.map((t) => ({ t: t.created_at, icon: 'package', text: t.name, sub: t.status === 'ok' ? 'bien' : t.status === 'failed' ? 'falló' : '' })),
      ...r.commands.map((c) => ({ t: c.created_at, icon: 'terminal', text: c.command, sub: c.by || '', mono: true })),
    ].sort((a, b) => Date.parse(b.t) - Date.parse(a.t)).slice(0, 40);
    box.innerHTML = `${this.head(id, d)}
      <div class="sec-head"><h3>Salud en vivo</h3><span class="grow"></span><small class="live-state faint"></small></div>
      <div class="live">${d.online ? loading() : empty(`Apagado. Última conexión: ${ago(d.last_heartbeat_at) || 'sin datos'}.`, 'info')}</div>
      <div class="sec-head"><h3>Últimas 24 h</h3></div>
      <div class="cells">${chart('CPU', `media ${pct(st.cpu_avg)} · máx ${pct(st.cpu_max)}`, col('cpu'), 'c1')}${chart('RAM', `media ${pct(st.ram_avg)} · máx ${pct(st.ram_max)}`, col('ram'), 'c2')}
        ${chart('Disco usado', `libre mín ${pct(st.disk_min_free)}`, col('disk').map((v) => (v == null ? null : 100 - v)), 'c3')}${st.gpu_max != null ? chart('GPU', `media ${pct(st.gpu_avg)} · máx ${pct(st.gpu_max)}`, col('gpu'), 'c4') : ''}</div>
      <div class="sec-head"><h3>Alertas${alerts.length ? ` · ${alerts.length}` : ''}</h3><span class="grow"></span>${r.ignores.length ? `<button class="btn sm" data-do="unmute">${svg('bell')}Volver a avisar (${r.ignores.length})</button>` : ''}</div>
      <div class="alerts">${alerts.map((a) => alertRow(a)).join('') || empty('Sin alertas activas.', 'check')}</div>
      <h3>Actividad</h3>${acts.map((a) => `<div class="item slim"><span class="lead off">${svg(a.icon)}</span><span class="body"><strong${a.mono ? ' class="mono"' : ''}>${esc(a.text)}</strong><small>${esc([when(a.t), a.sub].filter(Boolean).join(' · '))}</small></span></div>`).join('') || empty('Sin actividad.', 'clock')}`;
    this.bindHead(id);
    bindAlerts(box.querySelector('.alerts'), { toast: this.toast, reload: () => this.open(this.args), onRun: (run) => { location.hash = `ia/ejecuciones/${run}`; } });
    const un = box.querySelector('[data-do=unmute]');
    if (un) {
      un.onclick = () => ask({ title: '¿Volver a avisar todo en este equipo?', text: r.ignores.map((i) => i.summary).join(' · '), ok: 'Volver a avisar', submit: () => call(`devices/${id}/alert-ignores`, { method: 'DELETE' }) }).then((v) => v && this.open(this.args));
    }
    if (d.online) { this.live = { id, hist: [] }; this.tick(this.live); }
  }

  async tick(live) {
    if (this.live !== live) return;
    let wait = 2000;
    if (!document.hidden) {
      const box = $('rep-detail').querySelector('.live');
      try {
        const l = await call(`devices/${live.id}/live`, { headers: this.headers(live.id) });
        if (this.live !== live || !box.isConnected) return;
        live.errors = 0;
        live.hist.push(l);
        if (live.hist.length > 60) live.hist.shift();
        this.renderLive(box, l, live.hist);
      } catch (e) {
        if (this.live !== live || !box.isConnected) return;
        live.errors = (live.errors || 0) + 1;
        $('rep-detail').querySelector('.live-state').textContent = '';
        // Un agente que no contesta puede volver: se reintenta cada vez más espaciado y se corta.
        if (!live.hist.length || live.errors > 3) { box.innerHTML = empty(e.message, 'alert'); if (live.errors > 3 || e.status === 409 && /agente/.test(e.message)) { this.live = null; return; } }
        wait = 4000 * live.errors;
      }
    }
    this.timer = setTimeout(() => this.tick(live), wait);
  }

  renderLive(box, l, hist) {
    const used = (d) => d.used_pct ?? (d.free_pct != null ? 100 - d.free_pct : d.total_gb ? 100 - (d.free_gb / d.total_gb) * 100 : null);
    const disks = (l.disks || []).map((d) => ({ name: d.mount || d.name || d.drive || '', free: d.free_gb, total: d.total_gb, used: used(d) }));
    const full = disks.reduce((a, b) => (!a || b.used > a.used ? b : a), null);
    const cell = (title, v, sub, key) => `<div class="cell gauge"><div class="cell-head"><span>${title}</span></div><div class="row">${ring(v, title)}<small>${esc(sub)}</small></div>${area(hist.map((h) => h[key]), level(l[key]))}</div>`;
    box.innerHTML = `<div class="cells">${cell('CPU', l.cpu_pct, l.cores ? `${l.cores} núcleos` : '', 'cpu_pct')}${cell('RAM', l.ram_pct, l.ram_total_mb ? `${(l.ram_used_mb / 1024).toFixed(1)} de ${(l.ram_total_mb / 1024).toFixed(1)} GB` : '', 'ram_pct')}
        ${cell('Disco', full ? full.used : null, full ? `${full.name} · ${Math.round(full.free)} GB libres${l.disk_active_pct != null ? ` · actividad ${pct(l.disk_active_pct)}` : ''}` : '', 'disk_active_pct')}${l.gpu_pct != null ? cell('GPU', l.gpu_pct, '', 'gpu_pct') : ''}</div>
      <div class="pills">${pill(`↓ ${rate(l.net_rx_bps)}`)}${pill(`↑ ${rate(l.net_tx_bps)}`)}${pill(`Encendido hace ${l.uptime_hours >= 48 ? `${Math.round(l.uptime_hours / 24)} días` : `${Math.round(l.uptime_hours)} h`}`)}</div>
      ${disks.length > 1 ? disks.map((d) => `<div class="diskrow"><span class="mono">${esc(d.name)}</span><svg class="bar ${level(d.used)}" viewBox="0 0 100 4" preserveAspectRatio="none" aria-hidden="true"><rect class="track" width="100" height="4"/><rect class="val" width="${Math.min(100, d.used || 0)}" height="4"/></svg><small>${esc(`${Math.round(d.free)} de ${Math.round(d.total)} GB libres`)}</small></div>`).join('') : ''}`;
    $('rep-detail').querySelector('.live-state').textContent = 'cada 2 s';
  }

  // ------------------------------------------------------------------ tickets

  async support() {
    const box = $('rep-list');
    const now = new Date();
    this.range ||= { from: day(new Date(now - 29 * 864e5)), to: day(now), company: '' };
    const v = this.range;
    const q = new URLSearchParams({ from: v.from, to: v.to, ...(v.company ? { company: v.company } : {}) });
    const r = await call(`reports/tickets?${q}`);
    if (this.tab !== 'soporte') return;
    const people = (title, rows, key) => `<h3>${title}</h3>${rows.map((p) => `<div class="item slim"><span class="body"><strong>${esc(p[key] || '—')}</strong><small>${esc(p.tickets)} ${p.tickets === 1 ? 'ticket' : 'tickets'} · ${esc(hours(p.non_billable_minutes))} no facturable</small></span><b class="mono">${esc(hours(p.billable_minutes))}</b></div>`).join('') || '<p class="faint">Sin tiempo cargado.</p>'}`;
    box.innerHTML = `<form class="range"><label>Desde<input type="date" name="from" value="${esc(v.from)}" required></label><label>Hasta<input type="date" name="to" value="${esc(v.to)}" required></label><label class="wide">Empresa<input name="company" value="${esc(v.company)}" placeholder="Todas"></label><button class="btn primary">Ver</button></form>
      <div class="stats">${stat('Tickets nuevos', r.created)}${stat('Cerrados', r.closed)}${stat('Abiertos', r.open)}${stat('SLA cumplido', r.sla_compliance_pct == null ? '—' : pct(r.sla_compliance_pct))}${stat('Primera respuesta', mins(r.avg_first_response_minutes))}${stat('Facturable', hours(r.billable_minutes))}</div>
      <div class="btns"><a class="btn sm" href="/api/v1/reports/tickets.pdf?${esc(q)}" target="_blank" rel="noopener">${svg('download')}PDF</a><a class="btn sm" href="/api/v1/reports/tickets.csv?${esc(q)}" target="_blank" rel="noopener">${svg('download')}Tickets CSV</a><a class="btn sm" href="/api/v1/reports/billing.csv?${esc(q)}" target="_blank" rel="noopener">${svg('download')}Facturación CSV</a></div>
      ${people('Por técnico', r.by_technician, 'name')}${people('Por empresa', r.by_company, 'company')}`;
    const form = box.querySelector('form');
    form.onsubmit = (e) => { e.preventDefault(); this.range = { from: form.elements.from.value, to: form.elements.to.value, company: form.elements.company.value.trim() }; this.support().catch((x) => this.toast(x.message, true)); };
  }

  // ------------------------------------------------------------------ uso

  async usage(days = this.days || 30) {
    this.days = days;
    const r = await call(`ai/insights?days=${days}`);
    if (this.tab !== 'uso') return;
    const box = $('rep-list');
    const bars = (rows, name, val, sub) => { const max = Math.max(1, ...rows.map(val)); return rows.map((x) => `<div class="barrow"><div><strong>${esc(name(x))}</strong><small>${esc(sub(x))}</small></div><svg class="bar" viewBox="0 0 100 4" preserveAspectRatio="none" aria-hidden="true"><rect class="track" width="100" height="4"/><rect class="val" width="${(val(x) / max) * 100}" height="4"/></svg></div>`).join('') || '<p class="faint">Sin datos en este período.</p>'; };
    box.innerHTML = `<div class="fchips">${[7, 30, 90].map((n) => `<button type="button" class="fchip${n === days ? ' on' : ''}" data-days="${n}" aria-pressed="${n === days}">${n} días</button>`).join('')}</div>
      <div class="stats">${stat('Sesiones', r.sessions)}${stat('Tiempo en sesión', hours(r.session_minutes))}${stat('Equipos atendidos', r.devices_attended)}${stat('Consultas a la IA', r.ai_queries)}${stat('Tareas ejecutadas', r.script_runs)}${stat('Tareas con falla', r.script_failed)}</div>
      <div class="sec-head"><h3>Resumen</h3><span class="grow"></span><button class="btn sm" data-do="sum">${svg('wand')}Resumir con IA</button></div><p class="ai-note" hidden></p>
      <div class="cols"><section><h3>Equipos con más sesiones</h3>${bars(r.top_devices, (x) => x.hostname, (x) => x.sessions, (x) => `${x.sessions} ${x.sessions === 1 ? 'sesión' : 'sesiones'} · ${hours(x.minutes)}`)}</section>
      <section><h3>Tipos de problema</h3>${bars(r.problem_types, (x) => x.category, (x) => x.count, (x) => String(x.count))}</section></div>`;
    for (const b of box.querySelectorAll('[data-days]')) b.onclick = () => this.usage(+b.dataset.days).catch((e) => this.toast(e.message, true));
    const sum = box.querySelector('[data-do=sum]');
    sum.onclick = async () => {
      sum.disabled = true;
      try { const s = await call('ai/insights/summary', { body: { days } }); const n = box.querySelector('.ai-note'); n.textContent = s.summary || s.reply || ''; n.hidden = false; } catch (e) { this.toast(e.message, true); }
      sum.disabled = false;
    };
  }
}
