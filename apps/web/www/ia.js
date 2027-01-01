// IA y automatización: asistente y resumen del día, tareas firmadas, políticas, ejecuciones y
// alertas. Crear y firmar tareas queda en la app de escritorio, donde vive la clave de firma:
// el servidor y el navegador nunca la tienen, y los equipos solo ejecutan tareas firmadas.
import { $, svg, esc, when, ago, pill, empty, loading, call, tabs, ask, targetOptions, targetBody } from './pages.js';
import { alertRow, bindAlerts, activeAlert } from './alerts.js';

const TABS = [['asistente', 'bot', 'Asistente'], ['tareas', 'package', 'Tareas'], ['politicas', 'workflow', 'Políticas'], ['ejecuciones', 'list', 'Ejecuciones'], ['alertas', 'bell', 'Alertas']];
const RUN = { running: ['En marcha', 'info'], awaiting_approval: ['Espera aprobación', 'warn'], stopped: ['Frenada', 'err'], cancelled: ['Cancelada', ''], done: ['Terminada', 'ok'] };
const RES = {
  pending: ['Pendiente', ''], waiting: ['Esperando', ''], queued: ['En cola', ''], running: ['En marcha', 'info'], ok: ['Bien', 'ok'], warning: ['Aviso', 'warn'], critical: ['Crítico', 'err'],
  failed: ['Falló', 'err'], offline: ['Apagado', ''], skipped: ['Omitido', ''], blocked: ['Bloqueada', 'warn'], expired: ['Venció', ''], cancelled: ['Cancelada', ''],
};
const LEVEL = { critical: ['err', 'alert'], warning: ['warn', 'alert'], ok: ['ok', 'check'], info: ['', 'info'] };
const every = (m) => (!m ? 'Una vez' : m % 10080 === 0 ? (m === 10080 ? 'Cada semana' : `Cada ${m / 10080} semanas`) : m % 1440 === 0 ? (m === 1440 ? 'Todos los días' : `Cada ${m / 1440} días`) : m % 60 === 0 ? (m === 60 ? 'Cada hora' : `Cada ${m / 60} horas`) : `Cada ${m} min`);
const SIGN = 'Falta firmarla. Se firma desde la app de escritorio, donde está tu clave.';

export class Automation {
  constructor(ctx) {
    Object.assign(this, ctx);
    this.chat = [];
    $('ia-refresh').onclick = () => { this.brief = null; this.open(this.args); };
  }

  async open(args = []) {
    this.args = args;
    const tab = TABS.some(([k]) => k === args[0]) ? args[0] : 'asistente';
    const changed = this.tab !== tab;
    this.tab = tab;
    clearTimeout(this.timer);
    tabs($('ia-tabs'), TABS, tab, 'ia');
    const split = tab === 'tareas' || tab === 'ejecuciones';
    $('ia').classList.toggle('single', !split);
    $('ia').classList.toggle('has-detail', split && Boolean(args[1]));
    const list = $('ia-list');
    if (changed) list.innerHTML = loading();
    if (split && !args[1]) $('ia-detail').innerHTML = empty(tab === 'tareas' ? 'Elegí una tarea para ver qué hace y ejecutarla.' : 'Elegí una ejecución para ver el resultado en cada equipo.', tab === 'tareas' ? 'package' : 'list');
    try {
      await { asistente: () => this.assistant(), tareas: () => this.tasks(args[1]), politicas: () => this.policies(), ejecuciones: () => this.runs(args[1]), alertas: () => this.alerts() }[tab]();
    } catch (e) { if (this.tab === tab) list.innerHTML = empty(e.message, 'alert'); }
  }

  close() { clearTimeout(this.timer); }

  act(fn, msg) {
    return fn().then((r) => { if (msg) this.toast(msg); return r; }).catch((e) => { this.toast(e.message, true); return null; });
  }

  // ------------------------------------------------------------------ asistente y resumen del día

  async assistant() {
    const box = $('ia-list');
    if (!box.querySelector('.assist')) {
      box.innerHTML = `<div class="assist"><section class="asst"><div class="talk" aria-live="polite"></div>
          <form class="askbar"><input aria-label="Pedido" maxlength="2000" placeholder="Instalá 7-Zip en todo el grupo ALBA" autocomplete="off"><button class="btn primary" title="Pedir">${svg('send')}</button></form></section>
        <section class="brief"></section></div>`;
      box.querySelector('.askbar').onsubmit = (e) => { e.preventDefault(); this.send(e.target.querySelector('input')); };
      this.paintChat();
    }
    if (!this.brief) {
      box.querySelector('.brief').innerHTML = loading();
      this.brief = await call('automation/brief').catch((e) => ({ error: e.message, items: [] }));
    }
    this.paintBrief();
  }

  paintChat() {
    const talk = $('ia-list').querySelector('.asst .talk');
    if (!talk) return;
    talk.innerHTML = `<article class="msg"><p>Decime qué necesitás y te propongo un plan. Nada se ejecuta sin tu aprobación.</p></article>${this.chat.map((t, i) => `<article class="msg mine"><p>${esc(t.q)}</p></article>
      <article class="msg"><p>${t.a == null ? '<span class="spinner"></span>' : esc(t.a)}</p>${t.plan ? this.plan(t, i) : ''}</article>`).join('')}`;
    talk.scrollTop = talk.scrollHeight;
    for (const b of talk.querySelectorAll('[data-plan]')) {
      b.onclick = () => { const t = this.chat[+b.dataset.plan]; if (b.dataset.do === 'yes') this.approve(t); else { t.outcome = 'Descartado.'; this.paintChat(); } };
    }
  }

  plan(t, i) {
    const p = t.plan;
    const sign = p.needs_signature || p.new_task;
    const line = (icon, text) => (text ? `<li>${svg(icon)}<span>${esc(text)}</span></li>` : '');
    const params = Object.entries((p.run && p.run.params) || {}).map(([k, v]) => `${k}: ${v}`).join(' · ');
    const can = p.run && p.total > 0 && !sign;
    return `<div class="plan"><strong>${esc(p.summary)}</strong><ul>${line('package', p.script_name)}${line('users', p.target_label && `${p.target_label} · ${p.total} ${p.total === 1 ? 'equipo' : 'equipos'} (${p.online} en línea)`)}${line('clock', p.schedule_label)}${line('pencil', params)}
      ${sign ? line('key', p.new_task ? 'Hay que crear y firmar esta tarea desde la app de escritorio.' : SIGN) : ''}${p.needs_second_admin ? line('hand', 'Después la tiene que aprobar otro administrador.') : ''}</ul>
      ${t.outcome ? `<p class="outcome">${esc(t.outcome)}</p>` : can ? `<div class="btns"><button class="btn primary sm" data-do="yes" data-plan="${i}">${svg('check')}Aprobar</button><button class="btn sm" data-do="no" data-plan="${i}">Descartar</button></div>` : ''}</div>`;
  }

  async send(input) {
    const q = input.value.trim();
    if (!q || this.busy) return;
    this.busy = true;
    input.value = '';
    const turn = { q, a: null };
    const history = this.chat.filter((t) => t.a && !t.failed).slice(-6).map((t) => [t.q, t.a]);
    this.chat.push(turn);
    this.paintChat();
    try {
      const r = await call('automation/assistant', { body: { message: q, history } });
      turn.a = r.reply || 'Listo.';
      turn.plan = r.plan;
    } catch (e) { turn.a = e.message; turn.failed = true; }
    this.busy = false;
    this.paintChat();
  }

  async approve(t) {
    t.outcome = 'Lanzando…';
    this.paintChat();
    try {
      const r = await call('scripts/run', { body: t.plan.run });
      t.outcome = r.scheduled ? 'Programada. La ves en Políticas.' : r.awaiting_approval ? 'Espera la aprobación de otro administrador.' : 'En marcha. La seguís en Ejecuciones.';
    } catch (e) { t.outcome = `No se pudo: ${e.message}`; }
    this.paintChat();
  }

  paintBrief() {
    const el = $('ia-list').querySelector('.brief');
    if (!el) return;
    const b = this.brief;
    el.innerHTML = `<div class="sec-head"><h3>Resumen del día</h3><span class="grow"></span><button class="btn sm" data-do="sum">${svg('wand')}Resumir con IA</button></div>
      ${b.ai_summary ? `<p class="ai-note">${esc(b.ai_summary)}</p>` : ''}
      ${b.error ? empty(b.error, 'alert') : b.items.map((it, i) => { const [cls, icon] = LEVEL[it.level] || LEVEL.info; return `<div class="item"><span class="lead ${cls}">${svg(icon)}</span><span class="body"><strong>${esc(it.title)}</strong><small>${esc(it.detail)}</small></span>${it.fix_script_id ? `<button class="btn sm" data-fix="${i}">${esc(it.fix_label || 'Arreglar')}</button>` : it.run_id ? `<a class="icon" href="#ia/ejecuciones/${esc(it.run_id)}" title="Ver">${svg('chevron-right')}</a>` : ''}</div>`; }).join('') || empty('Todo tranquilo.', 'check')}`;
    const sum = el.querySelector('[data-do=sum]');
    sum.onclick = async () => {
      sum.disabled = true;
      const r = await this.act(() => call('automation/brief/summary', { method: 'POST' }));
      if (r) { this.brief = r; this.paintBrief(); } else sum.disabled = false;
    };
    for (const x of el.querySelectorAll('[data-fix]')) {
      x.onclick = async () => {
        const it = b.items[+x.dataset.fix];
        let run;
        await ask({ title: it.fix_label || 'Arreglar', text: `${it.title}. Se ejecuta en ${it.device_ids.length === 1 ? '1 equipo' : `${it.device_ids.length} equipos`}.`, ok: 'Ejecutar', submit: async () => { run = await call('scripts/run', { body: { script_id: it.fix_script_id, device_ids: it.device_ids } }); } });
        if (run && run.run_id) location.hash = `ia/ejecuciones/${run.run_id}`;
      };
    }
  }

  // ------------------------------------------------------------------ tareas

  async tasks(id) {
    this.scripts = await call('scripts');
    if (this.tab !== 'tareas') return;
    $('ia-list').innerHTML = this.scripts.map((s) => `<a class="item${s.id === id ? ' on' : ''}" href="#ia/tareas/${esc(s.id)}"><span class="lead ${s.kind === 'check' ? 'warn' : ''}">${svg(s.kind === 'check' ? 'gauge' : 'package')}</span>
      <span class="body"><strong>${esc(s.name)}</strong><small class="two">${esc(s.description || (s.kind === 'check' ? 'Chequeo' : 'Acción'))}</small></span>${s.signature ? '' : pill('Sin firmar', 'warn')}</a>`).join('')
      || empty('Todavía no hay tareas. Se crean y se firman desde la app de escritorio.', 'package');
    const s = this.scripts.find((x) => x.id === id);
    if (!id) return;
    const box = $('ia-detail');
    if (!s) { box.innerHTML = empty('Esta tarea ya no existe.', 'alert'); return; }
    box.innerHTML = `<header class="dt-head"><a class="icon back" href="#ia/tareas" title="Volver">${svg('chevron-left')}</a><div><h2>${esc(s.name)}</h2><small>${s.kind === 'check' ? 'Chequeo' : 'Acción'} · ${esc(s.shell)} · versión ${esc(s.version)}</small></div></header>
      <div class="pills">${s.signature ? pill(`Firmada${s.signer_name ? ` por ${s.signer_name}` : ''}`, 'ok') : pill('Sin firmar', 'warn')}${s.dangerous ? pill('Pide aprobación', 'warn') : ''}</div>
      ${s.description ? `<p class="desc">${esc(s.description)}</p>` : ''}
      ${s.signature ? '' : `<p class="note">${SIGN}</p>`}
      <div class="btns"><button class="btn primary" data-do="run"${s.signature ? '' : ' disabled'}>${svg('play')}Ejecutar</button><button class="btn" data-do="plan"${s.signature ? '' : ' disabled'}>${svg('clock')}Programar</button></div>
      <h3>Código</h3><pre class="code">${esc(s.body)}</pre>`;
    box.querySelector('[data-do=run]').onclick = () => this.run(s, false);
    box.querySelector('[data-do=plan]').onclick = () => this.run(s, true);
  }

  async run(s, later) {
    const dv = this.devices();
    const pad = (n) => String(n).padStart(2, '0');
    const t = new Date(Date.now() + 3600e3);
    const fields = [{ name: '_target', label: 'Dónde', options: [['', 'Elegí dónde…'], ...targetOptions(dv)], required: true }];
    for (const p of s.params || []) {
      fields.push({ name: 'p.' + p.name, label: p.label || p.name, value: p.default, required: p.required, hint: p.help, options: p.choices && p.choices.length ? p.choices.map((c) => [c, c]) : undefined, type: p.kind === 'number' ? 'number' : 'text' });
    }
    if (later) {
      fields.push({ name: '_at', label: 'Primera vez', type: 'datetime-local', required: true, value: `${t.getFullYear()}-${pad(t.getMonth() + 1)}-${pad(t.getDate())}T${pad(t.getHours())}:00` },
        { name: '_every', label: 'Repetir', options: [['0', 'Una vez'], ['60', 'Cada hora'], ['1440', 'Todos los días'], ['10080', 'Cada semana']] });
    }
    let r;
    await ask({
      title: later ? `Programar «${s.name}»` : `Ejecutar «${s.name}»`, text: s.dangerous ? 'Antes de correr la tiene que aprobar un administrador.' : '', ok: later ? 'Programar' : 'Ejecutar', fields,
      submit: async (v) => {
        const params = Object.fromEntries(Object.entries(v).filter(([k, x]) => k.startsWith('p.') && x !== '').map(([k, x]) => [k.slice(2), x]));
        r = await call('scripts/run', { body: { script_id: s.id, params, ...targetBody(v._target), ...(later ? { schedule_at: new Date(v._at).toISOString(), every_minutes: +v._every } : {}) } });
      },
    });
    if (!r) return;
    this.toast(r.scheduled ? 'Programada.' : r.awaiting_approval ? 'Espera la aprobación de un administrador.' : 'En marcha.');
    location.hash = r.scheduled ? 'ia/politicas' : `ia/ejecuciones/${r.run_id}`;
  }

  // ------------------------------------------------------------------ políticas

  async policies() {
    const list = await call('script-schedules');
    if (this.tab !== 'politicas') return;
    const box = $('ia-list');
    box.innerHTML = list.map((p) => `<div class="item"><span class="lead ${p.enabled ? 'ok' : 'off'}">${svg(p.kind === 'check' ? 'gauge' : 'workflow')}</span>
      <span class="body"><strong>${esc(p.script_name)}</strong><small>${esc(p.target_label)} · ${esc(every(p.every_minutes))} · ${p.enabled ? `próxima ${esc(when(p.next_run_at))}` : 'en pausa'}</small>
        <span class="pills">${Object.entries(p.counts || {}).filter(([, n]) => n).map(([k, n]) => pill(`${n} ${(RES[k] || [k])[0].toLowerCase()}`, (RES[k] || [])[1])).join('')}${p.remediation_name ? pill(`${p.auto_remediate ? 'Arregla solo' : 'Arreglo'}: ${p.remediation_name}`) : ''}</span></span>
      <span class="acts">${p.last_run_id ? `<a class="icon" href="#ia/ejecuciones/${esc(p.last_run_id)}" title="Última ejecución">${svg('list')}</a>` : ''}<button class="icon" data-toggle="${esc(p.id)}" title="${p.enabled ? 'Pausar' : 'Reanudar'}">${svg(p.enabled ? 'pause' : 'play')}</button><button class="icon" data-del="${esc(p.id)}" title="Eliminar">${svg('trash')}</button></span></div>`).join('')
      || empty('No hay políticas. Creá una con «Programar» en una tarea.', 'workflow');
    for (const b of box.querySelectorAll('[data-toggle]')) {
      b.onclick = () => this.act(() => call(`script-schedules/${b.dataset.toggle}`, { method: 'PATCH', body: { enabled: !list.find((p) => p.id === b.dataset.toggle).enabled } })).then(() => this.open(this.args));
    }
    for (const b of box.querySelectorAll('[data-del]')) {
      const p = list.find((x) => x.id === b.dataset.del);
      b.onclick = () => ask({ title: '¿Eliminar esta política?', text: `«${p.script_name}» en ${p.target_label}.`, ok: 'Eliminar', danger: true, submit: () => call(`script-schedules/${p.id}`, { method: 'DELETE' }) }).then((v) => v && this.open(this.args));
    }
  }

  // ------------------------------------------------------------------ ejecuciones

  async runs(id) {
    const list = await call('script-runs');
    if (this.tab !== 'ejecuciones' || this.args[1] !== id) return;
    $('ia-list').innerHTML = list.map((r) => {
      const [label, cls] = RUN[r.status] || [r.status, ''];
      return `<a class="item${r.id === id ? ' on' : ''}" href="#ia/ejecuciones/${esc(r.id)}"><span class="lead ${r.failed ? 'err' : cls}">${svg(r.kind === 'check' ? 'gauge' : 'package')}</span><span class="body"><strong>${esc(r.script_name)}</strong><small>${esc(r.target_label)} · ${esc(ago(r.created_at))}</small>
        <span class="pills">${pill(label, cls)}${pill(`${r.ok} de ${r.total} bien`)}${r.failed ? pill(`${r.failed} con falla`, 'err') : ''}</span></span></a>`;
    }).join('') || empty('Todavía no se ejecutó nada.', 'list');
    let busy = list.some((r) => r.status === 'running');
    if (id) busy = (await this.runDetail(id)) || busy;
    clearTimeout(this.timer);
    // Mientras haya algo en marcha, se actualiza solo.
    if (busy && this.tab === 'ejecuciones' && !$('ia').hidden) this.timer = setTimeout(() => { if (!document.hidden) this.runs(this.args[1]).catch(() => {}); }, 4000);
  }

  async runDetail(id) {
    const box = $('ia-detail');
    if (this.shownRun !== id) box.innerHTML = loading();
    this.shownRun = id;
    let r;
    try { r = await call(`script-runs/${id}`); } catch (e) { box.innerHTML = empty(e.message, 'alert'); return false; }
    if (this.args[1] !== id) return false;
    const openRows = new Set([...box.querySelectorAll('details[open]')].map((d) => d.dataset.id));
    const [label, cls] = RUN[r.status] || [r.status, ''];
    box.innerHTML = `<header class="dt-head"><a class="icon back" href="#ia/ejecuciones" title="Volver">${svg('chevron-left')}</a><div><h2>${esc(r.script_name)}</h2><small>${esc(r.target_label)} · ${esc(when(r.created_at))}${r.created_by_name ? ` · ${esc(r.created_by_name)}` : ''}</small></div></header>
      <div class="pills">${pill(label, cls)}${pill(`${r.ok} de ${r.total} bien`)}${r.warning ? pill(`${r.warning} con aviso`, 'warn') : ''}${r.failed ? pill(`${r.failed} con falla`, 'err') : ''}${r.queued ? pill(`${r.queued} en cola`) : ''}</div>
      ${r.stop_reason ? `<p class="note">${esc(r.stop_reason)}</p>` : ''}
      <div class="btns">${r.status === 'awaiting_approval' && this.isAdmin ? `<button class="btn primary" data-do="approve">${svg('check')}Aprobar</button>` : ''}
        ${['running', 'awaiting_approval'].includes(r.status) ? `<button class="btn" data-do="cancel">${svg('x')}Cancelar</button>` : ''}
        ${r.failed && r.finished_at ? `<button class="btn" data-do="retry">${svg('refresh')}Reintentar las fallas</button>` : ''}</div>
      <h3>Equipos</h3>${r.results.map((x) => { const [l, c] = RES[x.status] || [x.status, '']; const out = [x.stdout, x.stderr].filter((o) => (o || '').trim()).join('\n');
        return `<details class="res" data-id="${esc(x.device_id)}"${openRows.has(x.device_id) ? ' open' : ''}><summary><span class="body"><strong>${esc(x.hostname)}</strong>${x.summary ? `<small>${esc(x.summary)}</small>` : ''}</span>${pill(l, c)}</summary><pre class="code">${esc(out || 'Sin salida.')}</pre></details>`; }).join('') || '<p class="faint">Sin equipos.</p>'}`;
    for (const b of box.querySelectorAll('[data-do]')) {
      b.onclick = async () => {
        b.disabled = true;
        const res = await this.act(() => call(`script-runs/${id}/${b.dataset.do}`, { method: 'POST' }));
        if (res && res.run_id && res.run_id !== id) location.hash = `ia/ejecuciones/${res.run_id}`; else this.open(this.args);
      };
    }
    return r.status === 'running';
  }

  // ------------------------------------------------------------------ alertas

  async alerts() {
    const list = await call('alerts/feed?hours=168');
    if (this.tab !== 'alertas') return;
    const on = list.filter(activeAlert);
    const off = list.filter((a) => !activeAlert(a));
    const title = (a) => a.alias || a.hostname;
    const box = $('ia-list');
    box.innerHTML = `${on.map((a) => alertRow(a, title)).join('') || empty('No hay alertas activas.', 'check')}${off.length ? `<h3>Resueltas esta semana</h3>${off.map((a) => alertRow(a, title)).join('')}` : ''}`;
    bindAlerts(box, { toast: this.toast, reload: () => this.alerts(), onRun: (id) => { location.hash = `ia/ejecuciones/${id}`; } });
  }
}
