// Filas de alertas de equipos: las usan IA y automatización (todas) e Informes (las del equipo).
import { esc, svg, ago, call } from './pages.js';
import { openMenu } from './menu.js';

const ICONS = { smart: 'disk', disk: 'disk', disk_errors: 'disk', crash: 'alert', unexpected_shutdown: 'alert', out_of_memory: 'chart' };

export const activeAlert = (a) => a.status === 'open' || a.status === 'acknowledged';

/** `title` arma el nombre del equipo; sin él, la fila no lo muestra. */
export function alertRow(a, title) {
  const off = !activeAlert(a);
  return `<div class="item alert-row" data-alert="${esc(a.id)}">
    <span class="lead ${off ? 'off' : a.severity === 'critical' ? 'err' : 'warn'}">${svg(off ? 'check' : ICONS[a.rule] || 'alert')}</span>
    <span class="body"><strong>${esc(a.summary)}</strong><small>${title ? `${esc(title(a))} · ` : ''}${esc(ago(a.last_seen_at))}${a.occurrence_count > 1 ? ` · ×${esc(a.occurrence_count)}` : ''}${a.status === 'acknowledged' ? ' · vista' : off ? ' · resuelta' : ''}</small></span>
    <span class="acts">${a.remediation_script_id && !off ? `<button class="btn sm" data-do="fix">${svg('wand')}Arreglar</button>` : ''}
      ${a.status === 'open' ? `<button class="icon" data-do="ack" title="Marcar como vista">${svg('check')}</button>` : ''}
      ${off ? '' : `<button class="icon" data-do="mute" title="Ignorar">${svg('bell-off')}</button>`}
      <button class="icon" data-do="del" title="Borrar">${svg('trash')}</button></span></div>`;
}

export function bindAlerts(root, { toast, reload, onRun }) {
  for (const row of root.querySelectorAll('[data-alert]')) {
    const id = row.dataset.alert;
    const act = async (fn, msg) => {
      try { const r = await fn(); if (msg) toast(msg); await reload(); return r; } catch (e) { toast(e.message, true); return null; }
    };
    for (const b of row.querySelectorAll('[data-do]')) {
      b.onclick = async (e) => {
        e.stopPropagation();
        if (b.dataset.do === 'ack') return act(() => call(`alerts/${id}/acknowledge`, { method: 'POST' }));
        if (b.dataset.do === 'del') return act(() => call('alerts/delete', { body: { ids: [id] } }), 'Alerta borrada.');
        if (b.dataset.do === 'fix') {
          b.disabled = true;
          const r = await act(() => call(`alerts/${id}/remediate`, { method: 'POST' }), 'Arreglo en marcha.');
          if (r && r.run_id && onRun) onRun(r.run_id);
          b.disabled = false;
          return undefined;
        }
        const box = b.getBoundingClientRect();
        return openMenu(box.left, box.bottom, [['day', 'Un día'], ['week', 'Una semana'], ['month', 'Un mes'], ['forever', 'Siempre']].map(([d, label]) => ({
          icon: 'bell-off', label: `Ignorar ${label.toLowerCase()}`, onClick: () => act(() => call(`alerts/${id}/ignore`, { body: { duration: d } }), 'No te avisamos más por esto.'),
        })));
      };
    }
  }
}
