// Lo común de las páginas Soporte, IA y automatización e Informes: pedidos al servidor,
// formularios en ventana, pestañas y textos.

export const $ = (id) => document.getElementById(id);
export const svg = (id) => `<svg aria-hidden="true"><use href="#i-${id}"/></svg>`;
export const esc = (s) => String(s ?? '').replace(/[&<>"']/g, (c) => ({ '&': '&amp;', '<': '&lt;', '>': '&gt;', '"': '&quot;', "'": '&#39;' }[c]));
export const when = (iso) => (iso ? new Date(iso).toLocaleString('es-AR', { day: '2-digit', month: '2-digit', year: '2-digit', hour: '2-digit', minute: '2-digit' }) : '—');
export const empty = (text, icon = 'info') => `<div class="pg-empty">${svg(icon)}<span>${esc(text)}</span></div>`;
export const loading = () => '<div class="pg-empty"><span class="spinner"></span></div>';
export const pill = (text, cls = '') => `<span class="pill ${cls}">${esc(text)}</span>`;

export function ago(iso) {
  const t = Date.parse(iso || '');
  if (!t) return '';
  const min = Math.round((Date.now() - t) / 60000);
  const a = Math.abs(min);
  if (a < 1) return 'recién';
  const txt = a < 60 ? `${a} min` : a < 2880 ? `${Math.round(a / 60)} h` : `${Math.round(a / 1440)} días`;
  return min < 0 ? `en ${txt}` : `hace ${txt}`;
}

export const isStaff = (me) => !['client', 'auditor'].includes(me.role);

/** Pedido a /api/v1. Muestra el motivo que da el servidor; sin sesión, vuelve a entrar. */
export async function call(path, { method, body, headers = {} } = {}) {
  const res = await fetch('/api/v1/' + path, {
    method: method || (body ? 'POST' : 'GET'),
    credentials: 'same-origin',
    headers: body ? { 'content-type': 'application/json', ...headers } : headers,
    body: body ? JSON.stringify(body) : undefined,
  });
  // Un 401 también puede ser la contraseña de un equipo: solo sin sesión se vuelve a entrar.
  if (res.status === 401 && !(await fetch('/api/v1/auth/me', { credentials: 'same-origin' })).ok) {
    location.href = '/login?next=/app/cliente/';
    throw new Error('Iniciá sesión de nuevo.');
  }
  const data = await res.json().catch(() => ({}));
  if (!res.ok) {
    const err = new Error(data.error && !/^[a-z_]+$/.test(data.error) ? data.error : res.status === 403 ? 'Tu usuario no tiene permiso para esto.' : `Error del servidor (${res.status}).`);
    err.status = res.status;
    err.code = data.error || '';
    throw err;
  }
  return data;
}

/** Pestañas de una página: [clave, ícono, texto]. */
export function tabs(el, items, current, base) {
  el.innerHTML = items.map(([k, icon, label]) => `<a href="#${base}/${k}" class="tab${k === current ? ' on' : ''}"${k === current ? ' aria-current="page"' : ''}>${svg(icon)}<span>${esc(label)}</span></a>`).join('');
  el.querySelector('.on')?.scrollIntoView({ block: 'nearest', inline: 'nearest' });
}

/**
 * Formulario en una ventana. fields: { name, label, type, value, options, required, rows, hint }.
 * Devuelve los valores, o null si se cancela. `submit` puede lanzar: el motivo queda a la vista.
 */
export function ask({ title, text, fields = [], ok = 'Guardar', danger = false, extra, submit }) {
  return new Promise((resolve) => {
    const dlg = document.createElement('dialog');
    dlg.className = 'pg-dialog';
    dlg.innerHTML = `<form class="card" novalidate><h2></h2><p class="muted"></p><div class="fields"></div><p class="bad-note" role="alert" hidden></p>
      <div class="row end"><span class="extra grow"></span><button type="button" class="btn cancel">Cancelar</button><button class="btn ${danger ? 'danger' : 'primary'}"></button></div></form>`;
    const form = dlg.querySelector('form');
    form.querySelector('h2').textContent = title;
    const p = form.querySelector('p.muted');
    p.textContent = text || '';
    p.hidden = !text;
    const box = form.querySelector('.fields');
    box.hidden = !fields.length;
    const inputs = {};
    for (const f of fields) {
      const label = document.createElement('label');
      const check = f.type === 'checkbox';
      if (check) label.className = 'check';
      const el = document.createElement(f.options ? 'select' : f.rows ? 'textarea' : 'input');
      if (f.options) {
        for (const o of f.options) {
          if (o.group) {
            const g = Object.assign(document.createElement('optgroup'), { label: o.group });
            g.append(...o.items.map(([v, t]) => new Option(t, v)));
            el.append(g);
          } else el.append(new Option(o[1], o[0]));
        }
      } else if (f.rows) el.rows = f.rows; else el.type = f.type || 'text';
      el.name = f.name;
      if (check) el.checked = Boolean(f.value); else if (f.value != null) el.value = f.value;
      if (f.placeholder) el.placeholder = f.placeholder;
      if (f.max) el.maxLength = f.max;
      if (f.required) el.required = true;
      if (f.type === 'password') el.autocomplete = 'off';
      if (check) label.append(el, ` ${f.label}`); else label.append(f.label, el);
      if (f.hint) label.append(Object.assign(document.createElement('small'), { className: 'faint', textContent: f.hint }));
      box.append(label);
      inputs[f.name] = el;
    }
    const err = form.querySelector('.bad-note');
    const fail = (m) => { err.textContent = m; err.hidden = !m; };
    const go = form.querySelector('.row .btn:last-child');
    go.textContent = ok;
    if (extra) {
      const b = Object.assign(document.createElement('button'), { type: 'button', className: 'btn', textContent: extra.label });
      b.onclick = async () => { b.disabled = true; fail(''); try { await extra.run(inputs); } catch (e) { fail(e.message); } finally { b.disabled = false; } };
      form.querySelector('.extra').append(b);
    }
    let result = null;
    form.onsubmit = async (e) => {
      e.preventDefault();
      const bad = Object.values(inputs).find((i) => !i.checkValidity());
      if (bad) { bad.focus(); return fail('Completá los campos obligatorios.'); }
      const values = Object.fromEntries(Object.entries(inputs).map(([k, i]) => [k, i.type === 'checkbox' ? i.checked : i.value.trim()]));
      go.disabled = true;
      fail('');
      try {
        if (submit) await submit(values);
        result = values;
        dlg.close();
      } catch (ex) { fail(ex.message || String(ex)); } finally { go.disabled = false; }
    };
    form.querySelector('.cancel').onclick = () => dlg.close();
    dlg.addEventListener('close', () => { dlg.remove(); resolve(result); });
    document.body.append(dlg);
    dlg.showModal();
  });
}

/** Opciones de destino: todos, un grupo o un equipo. */
export function targetOptions(dv) {
  const out = [['all', 'Todos los equipos']];
  if (dv.groups.length) out.push({ group: 'Grupos', items: dv.groups.map((g) => ['g:' + g.id, g.name]) });
  const list = [...dv.devices].sort((a, b) => dv.name(a).localeCompare(dv.name(b)));
  if (list.length) out.push({ group: 'Equipos', items: list.map((d) => ['d:' + d.id, `${dv.name(d)}${d.status === 'online' ? '' : ' (apagado)'}`]) });
  return out;
}

export function targetBody(v) {
  if (v === 'all') return { all_devices: true };
  return v.startsWith('g:') ? { group_id: v.slice(2) } : { device_ids: [v.slice(2)] };
}

/** Curva de área con valores 0–100 (sin estilos en línea: la CSP no los permite). */
export function area(values, cls) {
  const v = values.filter((x) => x != null);
  if (v.length < 2) return '<div class="chart-none faint">Juntando muestras…</div>';
  const pts = v.map((y, i) => `${((i / (v.length - 1)) * 100).toFixed(2)},${(30 - Math.min(100, Math.max(0, y)) * 0.28).toFixed(2)}`).join(' ');
  return `<svg class="chart ${cls}" viewBox="0 0 100 31" preserveAspectRatio="none" aria-hidden="true"><polygon points="0,31 ${pts} 100,31"/><polyline points="${pts}"/></svg>`;
}

export const level = (v) => (v == null ? 'off' : v >= 90 ? 'err' : v >= 70 ? 'warn' : 'ok');

export function ring(v, label) {
  const val = v == null ? 0 : Math.min(100, Math.max(0, v));
  return `<svg class="ring ${level(v)}" viewBox="0 0 40 40" role="img" aria-label="${esc(label)}: ${v == null ? 'sin datos' : Math.round(v) + ' %'}"><circle class="track" cx="20" cy="20" r="16"/><circle class="val" cx="20" cy="20" r="16" pathLength="100" stroke-dasharray="${val} 100" transform="rotate(-90 20 20)"/><text x="20" y="20">${v == null ? '—' : Math.round(v) + '%'}</text></svg>`;
}
