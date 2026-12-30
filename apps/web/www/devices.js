// Dispositivos: el mismo árbol del cliente de escritorio (carpetas con color, íconos por
// sistema, tipo de cliente, estado, versión), con clic derecho, edición y arrastrar a carpetas.
//
// Datos del servidor: /devices (equipos que puede ver la cuenta), /groups (carpetas) y
// /address-book (alias, empresa, favoritos). Igual que en el escritorio, el color de las
// carpetas, cuáles están abiertas y los recientes se guardan solo en este navegador.

import { openMenu, closeMenu } from './menu.js';

const $ = (id) => document.getElementById(id);
const svg = (id) => `<svg><use href="#i-${id}"/></svg>`;
const esc = (s) => String(s ?? '').replace(/[&<>"']/g, (c) => ({ '&': '&amp;', '<': '&lt;', '>': '&gt;', '"': '&quot;', "'": '&#39;' }[c]));

/** Colores de equipo del escritorio (`DEVICE_COLORS`, "" = automático). */
export const DEVICE_COLORS = ['', '#3B82F6', '#10B981', '#8B5CF6', '#F59E0B', '#EF4444', '#06B6D4', '#EC4899', '#64748B'];
/** Colores de carpeta del escritorio (`FOLDER_COLORS`). */
export const FOLDER_COLORS = ['#8C95A8', '#3B7BFF', '#2BC46A', '#F5A524', '#F05252', '#A855F7', '#14B8A6', '#EC4899', '#F97316'];
const MY_DEVICES_COLOR = '#14B8A6';
/** Permisos de un grupo compartido, con los nombres del escritorio. */
export const PERMS = [['read_only', 'Solo lectura'], ['read_write', 'Lectura y escritura'], ['full_control', 'Control total']];
const PERM_HELP = { read_only: 'Ve la pantalla de los equipos del grupo, sin controlar.', read_write: 'Controla, mueve y edita los equipos del grupo.', full_control: 'Además puede compartir y borrar el grupo.' };
const permSelect = (value) => `<select>${PERMS.map(([v, l]) => `<option value="${v}"${v === value ? ' selected' : ''}>${l}</option>`).join('')}</select>`;
/** Íconos que acepta el servidor (`normalize_icon_kind`), en el orden del escritorio. */
export const ICON_KINDS = [
  ['desktop', 'monitor', 'Escritorio'], ['laptop', 'laptop', 'Portátil'], ['server', 'server', 'Servidor'],
  ['database', 'database', 'Base de datos'], ['network', 'network', 'Red'], ['cloud', 'globe', 'Nube'], ['camera', 'camera', 'Cámara'],
];
const TYPES = {
  agentdesk: { label: 'AgentDesk', icon: 'monitor-check', color: '#3B7BFF', hint: 'Cliente AgentDesk instalado: control remoto, archivos, terminal y monitoreo' },
  quicksupport: { label: 'QuickSupport', icon: 'life-buoy', color: '#F59E0B', hint: 'QuickSupport: soporte puntual, sin instalar' },
  linux: { label: 'Agente Linux', icon: 'server', color: '#14B8A6', hint: 'Servidor Linux con el agente de AgentDesk' },
};
const LINUX_WORDS = ['linux', 'ubuntu', 'debian', 'centos', 'fedora', 'rhel', 'red hat', 'alpine', 'suse', 'rocky', 'alma', 'pop!_os', 'zorin',
  'elementary', 'cachyos', 'manjaro', 'arch', 'mint', 'kali', 'nixos', 'gentoo', 'endeavouros'];

const store = {
  get(k, def) { try { return JSON.parse(localStorage.getItem('agentdesk.web.' + k)) ?? def; } catch { return def; } },
  set(k, v) { try { localStorage.setItem('agentdesk.web.' + k, JSON.stringify(v)); } catch { /* sin almacenamiento */ } },
};

function osFamily(os) {
  const o = (os || '').toLowerCase();
  if (o.includes('mac') || o.includes('darwin') || o.includes('os x')) return 'macos';
  if (LINUX_WORDS.some((w) => o.includes(w))) return 'linux';
  return 'windows';
}

/** Ícono del equipo: uno elegido a mano se respeta; si no, por sistema (como `device_os_icon`). */
function deviceIcon(d) {
  const kind = (d.icon_kind || '').toLowerCase();
  const manual = { laptop: 'laptop', notebook: 'laptop', network: 'network', cloud: 'globe', camera: 'camera', database: 'database' }[kind];
  if (manual) return manual;
  const fam = osFamily(d.os_name);
  if (d.kind === 'server' || kind === 'server' || (d.os_name || '').toLowerCase().includes('server')) {
    return fam === 'windows' ? 'server' : 'terminal';
  }
  return 'os-' + fam;
}

function typeOf(d) {
  if ((d.client_kind || '').toLowerCase() === 'quicksupport' || d.kind === 'quicksupport') return 'quicksupport';
  if (d.kind === 'server') return 'linux';
  return 'agentdesk';
}

function ago(iso) {
  const t = Date.parse(iso || '');
  if (!t) return '';
  const min = Math.max(0, Math.round((Date.now() - t) / 60000));
  if (min < 2) return 'Recién';
  if (min < 60) return `Hace ${min} min`;
  const h = Math.round(min / 60);
  if (h < 48) return `Hace ${h} h`;
  return `Hace ${Math.round(h / 24)} días`;
}

function statusOf(d) {
  if (d.status === 'online') {
    if ((d.idle_secs || 0) >= 300) return { cls: 'warn', text: `Inactivo · ${Math.round(d.idle_secs / 60)} min` };
    return { cls: 'ok', text: 'En línea' };
  }
  return { cls: 'off', text: ago(d.last_heartbeat_at) || 'Desconectado' };
}

function older(a, b) {
  const pa = String(a || '').split('.').map(Number), pb = String(b || '').split('.').map(Number);
  for (let i = 0; i < 3; i++) if ((pa[i] || 0) !== (pb[i] || 0)) return (pa[i] || 0) < (pb[i] || 0);
  return false;
}

/** Ayuda del campo de contraseña al agregar o editar un equipo. */
const PW_HELP = 'La contraseña queda en tu cuenta y Conectar la usa sin preguntar. Si el equipo solo tiene la aleatoria, escribila y le ponemos una fija.';

export class Devices {
  constructor({ api, me, appVersion, toast, connect, connectById, onChange }) {
    Object.assign(this, { api, me, appVersion, toast, connect, connectById, onChange });
    // Los servidores Linux con el agente no tienen escritorio: rechazan la pantalla y se entra por
    // SSH (terminal en el navegador, ssh.js).
    this.connect = (id, name, opts) => {
      const d = this.byId(id);
      if (d && typeOf(d) === 'linux') return connect(id, name, { ...opts, ssh: true });
      return connect(id, name, opts);
    };
    this.devices = [];
    this.groups = [];
    this.agenda = new Map();
    this.collapsed = new Set(store.get('collapsed', []));
    this.folderColors = store.get('groupColors', {});
    this.selected = null;
    this.isAdmin = isAdminRole(me.role);
    this.bind();
  }

  // ------------------------------------------------------------------ datos

  async load() {
    const [devices, groups, book] = await Promise.all([
      this.api('devices').catch(() => []),
      this.api('groups').catch(() => []),
      this.api('address-book').catch(() => []),
    ]);
    this.devices = devices;
    this.groups = groups;
    this.agenda = new Map(book.filter((a) => a.device_id).map((a) => [a.device_id, a]));
    // Equipos de la libreta que la cuenta no ve en /devices (compartidos sin permiso de lista).
    for (const a of this.agenda.values()) {
      if (!this.devices.some((d) => d.id === a.device_id)) {
        this.devices.push({
          id: a.device_id, hostname: a.device_hostname || a.alias, public_code: a.device_public_code || '', status: a.device_status || 'offline',
          os_name: a.device_os || '', last_heartbeat_at: a.device_last_heartbeat, icon_kind: a.icon_kind, accent_color: a.accent_color,
          group_id: a.group_id, kind: 'desktop', agent_version: '', fromAgenda: true,
        });
      }
    }
    this.render();
  }

  name(d) { return (this.agenda.get(d.id) || {}).alias || d.hostname || d.public_code; }
  isFav(d) { return Boolean((this.agenda.get(d.id) || {}).is_favorite); }
  groupMine(g) { return !g.owner_user_id || g.owner_user_id === this.me.id; }
  canWrite(g) { return g.my_permission !== 'read_only'; }

  folders() {
    const visible = new Set(this.groups.map((g) => g.id));
    const recentIds = store.get('recent', []).filter((id) => this.devices.some((d) => d.id === id)).slice(0, 5);
    const out = [];
    if (recentIds.length) out.push({ key: 'recent', name: 'Recientes', icon: 'clock', color: '#8C95A8', items: recentIds.map((id) => this.devices.find((d) => d.id === id)), virtual: true });
    out.push({ key: 'mine', name: 'Mis Dispositivos', icon: 'home', color: MY_DEVICES_COLOR, gid: null, items: this.devices.filter((d) => !d.group_id || !visible.has(d.group_id)), drop: true });
    const order = store.get('groupOrder', []);
    const sorted = [...this.groups].sort((a, b) => {
      const ma = this.groupMine(a), mb = this.groupMine(b);
      if (ma !== mb) return ma ? -1 : 1;
      const ia = order.indexOf(a.id), ib = order.indexOf(b.id);
      if (ia !== ib) return (ia < 0 ? 1e9 : ia) - (ib < 0 ? 1e9 : ib);
      return a.name.localeCompare(b.name);
    });
    for (const g of sorted) {
      out.push({
        key: g.id, gid: g.id, group: g, name: g.name, icon: 'folder', shared: !this.groupMine(g),
        color: this.folderColors[g.id] || FOLDER_COLORS[1], items: this.devices.filter((d) => d.group_id === g.id), drop: this.canWrite(g),
      });
    }
    for (const f of out) {
      f.items.sort((a, b) => (this.isFav(b) - this.isFav(a)) || ((b.status === 'online') - (a.status === 'online')) || this.name(a).localeCompare(this.name(b)));
    }
    return out;
  }

  // ------------------------------------------------------------------ vista

  render() {
    const q = $('device-filter').value.trim().toLowerCase();
    const match = (d) => !q || [this.name(d), d.hostname, d.public_code, (d.public_code || '').replace(/\s/g, ''), (this.agenda.get(d.id) || {}).client_company, d.os_name]
      .some((v) => (v || '').toLowerCase().includes(q));
    const folders = this.folders();
    const online = this.devices.filter((d) => d.status === 'online').length;
    $('dv-count').textContent = `${this.groups.length} grupos · ${this.devices.length} equipos`;
    const rootOpen = !this.collapsed.has('root');
    let html = `<div class="trow folder root" data-folder="root">
      <span class="name">${svg(rootOpen ? 'chevron-down' : 'chevron-right')}<span class="ficon" data-color="#F5A524">${svg('folders')}</span><strong>Todos los grupos</strong>
      <button class="add" data-add-group title="Nuevo grupo">${svg('plus')}</button></span><span class="count">${online}/${this.devices.length}</span></div>`;
    if (rootOpen) {
      for (const f of folders) {
        const items = f.items.filter(match);
        if (q && !items.length && !f.name.toLowerCase().includes(q)) continue;
        const open = q ? true : !this.collapsed.has(f.key);
        const on = f.items.filter((d) => d.status === 'online').length;
        const icon = f.icon === 'folder' ? (open ? 'folder-open' : 'folder') : f.icon;
        html += `<div class="trow folder${f.key === 'mine' ? ' mine' : ''}" data-folder="${esc(f.key)}" ${f.drop ? 'data-drop' : ''} ${f.gid ? `data-gid="${esc(f.gid)}"` : ''}>
          <span class="name">${svg(open ? 'chevron-down' : 'chevron-right')}<span class="ficon" data-color="${esc(f.color)}">${svg(icon)}</span>
          <strong>${esc(f.name)}</strong>${f.shared ? `<span class="cloud" title="Compartido por ${esc(f.group.owner_email)}">${svg('cloud')}</span>` : ''}
          ${f.drop && !f.virtual ? `<button class="add" data-add-in="${esc(f.gid || '')}" title="Agregar equipo">${svg('plus')}</button>` : ''}</span>
          <span class="count">${on}/${f.items.length}</span></div>`;
        if (!open) continue;
        for (const d of items) html += this.row(d, f);
      }
    }
    $('tree-rows').innerHTML = html;
    // Colores por CSSOM (la CSP no deja estilos en línea).
    for (const el of $('tree-rows').querySelectorAll('[data-color]')) el.style.setProperty('--c', el.dataset.color);
    for (const el of $('tree-rows').querySelectorAll('.root .ficon')) el.style.setProperty('--c', '#F5A524');
    if (this.selected) this.showDetails(this.selected, false);
    if (this.onChange) this.onChange(this);
  }

  /** Inicio: los últimos equipos abiertos, con su estado y un botón para conectar. */
  renderRecent(list) {
    const recent = store.get('recent', []).map((id) => this.byId(id)).filter(Boolean);
    list.innerHTML = recent.map((d) => {
      const st = statusOf(d);
      return `<li data-id="${esc(d.id)}"><span class="dot ${st.cls}"></span><span class="os" data-color="${esc(d.accent_color || '')}">${svg(deviceIcon(d))}</span>
        <span class="who"><strong>${esc(this.name(d))}</strong><small>${esc(d.public_code)}</small></span>
        <span class="badge ${st.cls}">${esc(st.text)}</span>
        ${d.status === 'online' ? `<button class="go" title="Conectar">${svg('cable')}</button>` : ''}</li>`;
    }).join('');
    for (const el of list.querySelectorAll('[data-color]')) el.style.setProperty('--c', el.dataset.color);
    list.onclick = (e) => {
      const li = e.target.closest('li');
      if (li && e.target.closest('.go')) { const d = this.byId(li.dataset.id); this.connect(d.id, this.name(d)); }
    };
    return recent.length;
  }

  row(d, f) {
    const st = statusOf(d);
    const t = TYPES[typeOf(d)];
    const sel = this.selected === d.id ? ' sel' : '';
    const ver = d.agent_version ? `<span class="ver${older(d.agent_version, this.appVersion) ? ' old' : ''}" title="Versión del cliente">${esc(d.agent_version)}</span>` : '<span></span>';
    return `<div class="trow dev${sel}${d.status === 'online' ? '' : ' offline'}" data-id="${esc(d.id)}" data-folder="${esc(f.key)}" draggable="true" tabindex="-1">
      <span class="name"><span class="dot ${st.cls}"></span><span class="os" data-color="${esc(d.accent_color || '')}">${svg(deviceIcon(d))}</span>
        <span class="label">${this.isFav(d) ? `<span class="fav">${svg('star')}</span>` : ''}${esc(this.name(d))}</span></span>
      <span class="id">${esc(d.public_code)}<button class="copy" data-copy="${esc(d.public_code)}" title="Copiar ID">${svg('copy')}</button></span>
      <span class="type"><span class="tchip" data-color="${t.color}" title="${esc(t.hint)}">${svg(t.icon)}${t.label}</span></span>
      <span class="state"><span class="badge ${st.cls}">${d.status === 'online' ? '<i></i>' : ''}${esc(st.text)}</span></span>
      ${ver}
      <span class="acts"><button class="go" data-connect title="Conectar">${svg('cable')}</button></span>
    </div>`;
  }

  // ------------------------------------------------------------------ eventos

  bind() {
    const rows = $('tree-rows');
    $('device-filter').addEventListener('input', () => this.render());
    rows.addEventListener('click', (e) => {
      const copy = e.target.closest('[data-copy]');
      if (copy) { e.stopPropagation(); return this.copyId(copy.dataset.copy); }
      if (e.target.closest('[data-add-group]')) return this.newGroup();
      const addIn = e.target.closest('[data-add-in]');
      if (addIn) return this.assign(addIn.dataset.addIn || null);
      const row = e.target.closest('.trow');
      if (!row) return;
      if (row.classList.contains('folder')) return this.toggle(row.dataset.folder);
      const d = this.byId(row.dataset.id);
      if (e.target.closest('[data-connect]')) return this.connect(d.id, this.name(d));
      this.select(d.id);
    });
    rows.addEventListener('dblclick', (e) => {
      const row = e.target.closest('.trow.dev');
      if (row && !e.target.closest('button')) { const d = this.byId(row.dataset.id); this.connect(d.id, this.name(d)); }
    });
    rows.addEventListener('contextmenu', (e) => {
      const row = e.target.closest('.trow');
      if (!row) return;
      e.preventDefault();
      if (row.classList.contains('dev')) { this.select(row.dataset.id); this.deviceMenu(this.byId(row.dataset.id), e.clientX, e.clientY); }
      else this.folderMenu(row.dataset.folder, e.clientX, e.clientY);
    });
    rows.addEventListener('keydown', (e) => {
      const d = this.selected && this.byId(this.selected);
      if (!d) return;
      if (e.key === 'Enter') this.connect(d.id, this.name(d));
      else if (e.key === 'F2') this.edit(d);
      else if (e.key === 'Delete') this.remove(d);
      else if (e.key === 'ContextMenu' || (e.shiftKey && e.key === 'F10')) {
        const r = rows.querySelector(`.trow.dev[data-id="${CSS.escape(d.id)}"]`).getBoundingClientRect();
        this.deviceMenu(d, r.left + 40, r.bottom);
      } else return;
      e.preventDefault();
    });
    // Arrastrar equipos a carpetas (como en el escritorio).
    rows.addEventListener('dragstart', (e) => {
      const row = e.target.closest('.trow.dev');
      if (!row) return;
      e.dataTransfer.setData('application/x-agentdesk-device', row.dataset.id);
      e.dataTransfer.effectAllowed = 'move';
    });
    rows.addEventListener('dragover', (e) => {
      const f = e.target.closest('.trow.folder[data-drop]');
      if (!f || !e.dataTransfer.types.includes('application/x-agentdesk-device')) return;
      e.preventDefault();
      for (const x of rows.querySelectorAll('.drop-on')) if (x !== f) x.classList.remove('drop-on');
      f.classList.add('drop-on');
    });
    rows.addEventListener('dragleave', (e) => { const f = e.target.closest('.trow.folder'); if (f && !f.contains(e.relatedTarget)) f.classList.remove('drop-on'); });
    rows.addEventListener('drop', (e) => {
      const f = e.target.closest('.trow.folder[data-drop]');
      const id = e.dataTransfer.getData('application/x-agentdesk-device');
      for (const x of rows.querySelectorAll('.drop-on')) x.classList.remove('drop-on');
      if (!f || !id) return;
      e.preventDefault();
      this.move(this.byId(id), f.dataset.gid || null);
    });
    $('dv-new-group').onclick = () => this.newGroup();
    $('dv-assign').onclick = () => this.assign(null);
    $('dv-connect-id').onclick = () => this.connectById();
    $('dv-expand').onclick = () => { this.collapsed.clear(); this.saveCollapsed(); this.render(); };
    $('dv-collapse').onclick = () => { this.collapsed = new Set(this.folders().map((f) => f.key)); this.saveCollapsed(); this.render(); };
    $('dv-refresh').onclick = () => this.load().then(() => this.toast('Lista actualizada.'));
    $('dv-add').onclick = (e) => {
      const r = e.currentTarget.getBoundingClientRect();
      openMenu(r.left, r.bottom + 6, [
        { icon: 'cable', label: 'Conectar por ID', onClick: () => this.connectById() },
        { icon: 'monitor', label: 'Agregar equipo', onClick: () => this.assign(null) },
        { icon: 'folder-plus', label: 'Nuevo grupo', onClick: () => this.newGroup() },
      ]);
    };
    $('drawer-close').onclick = () => { this.selected = null; $('drawer').hidden = true; this.render(); };
    // Se refresca solo cada 30 s mientras la pestaña está visible (estado y versión).
    setInterval(() => { if (!document.hidden && !document.querySelector('dialog[open]') && !document.querySelector('.menu-layer')) this.load(); }, 30000);
  }

  byId(id) { return this.devices.find((d) => d.id === id); }
  saveCollapsed() { store.set('collapsed', [...this.collapsed]); }
  toggle(key) { this.collapsed.has(key) ? this.collapsed.delete(key) : this.collapsed.add(key); this.saveCollapsed(); this.render(); }

  select(id) {
    this.selected = id;
    for (const r of $('tree-rows').querySelectorAll('.trow.dev')) r.classList.toggle('sel', r.dataset.id === id);
    const row = $('tree-rows').querySelector(`.trow.dev[data-id="${CSS.escape(id)}"]`);
    if (row) row.focus({ preventScroll: true });
    if (!$('drawer').hidden) this.showDetails(id, false);
  }

  copyId(code) {
    navigator.clipboard.writeText((code || '').replace(/\s/g, '')).then(() => this.toast('ID copiado al portapapeles.'), () => this.toast('No se pudo copiar.', true));
  }

  // ------------------------------------------------------------------ menús

  deviceMenu(d, x, y) {
    const head = document.createElement('div');
    const st = statusOf(d);
    const t = TYPES[typeOf(d)];
    head.innerHTML = `<span class="dot ${st.cls}"></span><span><strong></strong><small></small></span><span class="tchip mini" title="${esc(t.label)}">${svg(t.icon)}</span>`;
    head.querySelector('strong').textContent = this.name(d);
    head.querySelector('small').textContent = d.public_code;
    head.querySelector('.tchip').style.setProperty('--c', t.color);
    const desktopOnly = 'Disponible en la app de escritorio';
    const online = d.status === 'online';
    openMenu(x, y, [
      { header: head },
      typeOf(d) === 'linux'
        ? { icon: 'terminal', label: 'Terminal SSH', disabled: !online, onClick: () => this.connect(d.id, this.name(d)) }
        : { icon: 'cable', label: 'Conectar', sub: [
        { icon: 'key', label: 'Contraseña de AgentDesk', disabled: !online, onClick: () => this.connect(d.id, this.name(d)) },
        { icon: 'hand', label: 'Solicitar confirmación', disabled: !online, onClick: () => this.connect(d.id, this.name(d), { ask: true }) },
        { icon: 'eye', label: 'Solo ver', disabled: !online, onClick: () => this.connect(d.id, this.name(d), { view: true }) },
        { sep: true },
        { icon: 'external', label: 'Abrir en la app de escritorio', onClick: () => { location.href = `agentdesk://connect/${d.id}`; } },
        { icon: 'upload', label: 'Transferir archivos', disabled: true, title: desktopOnly },
        { icon: 'terminal', label: 'Terminal remota', disabled: true, title: desktopOnly },
        ] },
      { icon: 'info', label: 'Mostrar detalles', onClick: () => this.showDetails(d.id, true) },
      { icon: 'pencil', label: 'Editar', onClick: () => this.edit(d) },
      { icon: 'folder-input', label: 'Mover a', sub: this.moveTargets(d) },
      { icon: 'palette', label: 'Color e icono', disabled: d.fromAgenda, sub: () => this.lookPanel(d) },
      { icon: 'star', label: this.isFav(d) ? 'Quitar de favoritos' : 'Agregar a favoritos', onClick: () => this.toggleFav(d) },
      { icon: 'message', label: 'Enviar mensaje', disabled: true, title: desktopOnly },
      { sep: true },
      { icon: 'terminal', label: 'Terminal remota', disabled: true, title: desktopOnly },
      { icon: 'globe', label: 'Servicios web / proxy', disabled: true, title: desktopOnly },
      this.isAdmin && d.agent_version && older(d.agent_version, this.appVersion)
        ? { icon: 'download', label: `Actualizar a ${this.appVersion}`, disabled: !online, onClick: () => this.forceUpdate(d) } : null,
      { icon: 'copy', label: 'Copiar ID', onClick: () => this.copyId(d.public_code) },
      { sep: true },
      { icon: 'trash', label: 'Eliminar', danger: true, onClick: () => this.remove(d) },
    ]);
  }

  moveTargets(d) {
    const items = [{ icon: 'home', label: 'Mis Dispositivos', check: !d.group_id, onClick: () => this.move(d, null) }];
    for (const g of this.groups.filter((g) => this.canWrite(g))) {
      items.push({ icon: 'folder', label: g.name, check: d.group_id === g.id, onClick: () => this.move(d, g.id) });
    }
    items.push({ sep: true }, { icon: 'folder-plus', label: 'Nuevo grupo…', onClick: () => this.newGroup(d) });
    return items;
  }

  lookPanel(d) {
    const el = document.createElement('div');
    el.className = 'look';
    el.innerHTML = `<small>COLOR</small><div class="swatches">${DEVICE_COLORS.map((c) => `<button type="button" data-c="${c}" title="${c || 'Automático'}" class="${(d.accent_color || '') === c ? 'on' : ''}">${c ? '' : svg('wand')}</button>`).join('')}</div>
      <small>ICONO</small><div class="kinds">${ICON_KINDS.map(([k, ic, label]) => `<button type="button" data-k="${k}" title="${label}" class="${(d.icon_kind || 'desktop') === k ? 'on' : ''}">${svg(ic)}</button>`).join('')}</div>`;
    for (const b of el.querySelectorAll('[data-c]')) if (b.dataset.c) b.style.setProperty('--c', b.dataset.c);
    el.addEventListener('click', (e) => {
      const c = e.target.closest('[data-c]'), k = e.target.closest('[data-k]');
      if (!c && !k) return;
      closeMenu();
      this.appearance(d, k ? k.dataset.k : d.icon_kind || 'desktop', c ? c.dataset.c : d.accent_color || '');
    });
    return el;
  }

  folderMenu(key, x, y) {
    if (key === 'root') {
      return openMenu(x, y, [
        { icon: 'folder-plus', label: 'Nuevo grupo', onClick: () => this.newGroup() },
        { icon: 'monitor', label: 'Agregar equipo', onClick: () => this.assign(null) },
        { sep: true },
        { icon: 'chevrons-down', label: 'Expandir todo', onClick: () => $('dv-expand').click() },
        { icon: 'chevrons-up', label: 'Contraer todo', onClick: () => $('dv-collapse').click() },
      ]);
    }
    if (key === 'recent') return openMenu(x, y, [{ icon: 'trash', label: 'Vaciar recientes', onClick: () => { store.set('recent', []); this.render(); } }]);
    if (key === 'mine') return openMenu(x, y, [{ icon: 'monitor', label: 'Agregar equipo', onClick: () => this.assign(null) }]);
    const g = this.groups.find((x) => x.id === key);
    if (!g) return;
    const write = this.canWrite(g), owner = g.my_permission === 'full_control' || this.groupMine(g);
    const colors = document.createElement('div');
    colors.className = 'look';
    colors.innerHTML = `<small>COLOR DE LA CARPETA</small><div class="swatches">${FOLDER_COLORS.map((c) => `<button type="button" data-c="${c}" title="${c}" class="${(this.folderColors[g.id] || FOLDER_COLORS[1]) === c ? 'on' : ''}"></button>`).join('')}</div>`;
    for (const b of colors.querySelectorAll('[data-c]')) b.style.setProperty('--c', b.dataset.c);
    colors.addEventListener('click', (e) => {
      const c = e.target.closest('[data-c]');
      if (!c) return;
      this.folderColors[g.id] = c.dataset.c;
      store.set('groupColors', this.folderColors);
      closeMenu();
      this.render();
    });
    openMenu(x, y, [
      write ? { icon: 'monitor', label: 'Agregar ordenador', onClick: () => this.assign(g.id) } : null,
      { icon: 'palette', label: 'Color', sub: () => colors },
      write ? { icon: 'pencil', label: 'Renombrar', onClick: () => this.renameGroup(g) } : null,
      owner ? { icon: 'users', label: 'Compartir grupo', onClick: () => this.shareGroup(g) } : null,
      { icon: 'arrow-up', label: 'Subir', onClick: () => this.reorder(g.id, -1) },
      { icon: 'arrow-down', label: 'Bajar', onClick: () => this.reorder(g.id, 1) },
      owner ? { sep: true } : null,
      owner ? { icon: 'trash', label: 'Eliminar grupo', danger: true, onClick: () => this.deleteGroup(g) } : null,
    ]);
  }

  reorder(gid, delta) {
    const ids = this.folders().filter((f) => f.gid).map((f) => f.gid);
    const i = ids.indexOf(gid), j = i + delta;
    if (i < 0 || j < 0 || j >= ids.length) return;
    [ids[i], ids[j]] = [ids[j], ids[i]];
    store.set('groupOrder', ids);
    this.render();
  }

  // ------------------------------------------------------------------ acciones

  async run(fn, ok) {
    try { await fn(); if (ok) this.toast(ok); } catch (e) { this.toast(e.message || String(e), true); }
    await this.load();
  }

  move(d, gid) {
    if (!d || (d.group_id || null) === gid) return;
    const name = gid ? (this.groups.find((g) => g.id === gid) || {}).name : 'Mis Dispositivos';
    return this.run(() => this.api(`devices/${d.id}/group`, { method: 'PATCH', body: { group_id: gid } }), `${this.name(d)} → ${name}`);
  }

  appearance(d, icon_kind, accent_color) {
    d.icon_kind = icon_kind; d.accent_color = accent_color; // respuesta inmediata
    this.render();
    return this.run(() => this.api(`devices/${d.id}/appearance`, { method: 'PATCH', body: { icon_kind, accent_color } }));
  }

  agendaBody(d, patch) {
    const a = this.agenda.get(d.id) || {};
    return {
      device_id: d.id, group_id: a.group_id ?? d.group_id ?? null, alias: a.alias || d.hostname, client_company: a.client_company || '',
      contact_name: a.contact_name || '', contact_email: a.contact_email || '', group_name: a.group_name || '', is_favorite: Boolean(a.is_favorite),
      notes: a.notes || '', scheduled_next_at: a.scheduled_next_at || null, icon_kind: d.icon_kind || 'desktop', accent_color: d.accent_color || '', ...patch,
    };
  }

  saveAgenda(d, patch, ok) {
    const a = this.agenda.get(d.id);
    const body = this.agendaBody(d, patch);
    return this.run(() => a ? this.api(`address-book/${a.id}`, { method: 'PATCH', body }) : this.api('address-book', { method: 'POST', body }), ok);
  }

  toggleFav(d) { return this.saveAgenda(d, { is_favorite: !this.isFav(d) }, this.isFav(d) ? 'Quitado de favoritos.' : 'Agregado a favoritos.'); }

  async edit(d) {
    const a = this.agenda.get(d.id) || {};
    const f = await this.form('Editar ' + this.name(d), 'pencil', [
      ['alias', 'Nombre', a.alias || d.hostname],
      ['client_company', 'Empresa', a.client_company || ''],
      ['contact_name', 'Contacto', a.contact_name || ''],
      ['contact_email', 'Correo', a.contact_email || '', 'email'],
      ['notes', 'Notas', a.notes || '', 'textarea'],
      ['password', 'Contraseña del equipo (vacía = no cambia)', '', 'password'],
    ], 'Guardar', PW_HELP);
    if (!f) return;
    const { password, ...patch } = f;
    if (!patch.alias.trim()) return this.toast('El nombre no puede quedar vacío.', true);
    await this.saveAgenda(d, patch, 'Cambios guardados.');
    if (password.trim()) await this.savePassword(d.id, patch.alias.trim(), password.trim());
  }

  async newGroup(device) {
    const f = await this.form('Nuevo grupo', 'folder-plus', [['name', 'Nombre', ''], ['description', 'Descripción', '']], 'Crear grupo');
    if (!f || !f.name.trim()) return;
    return this.run(async () => {
      const g = await this.api('groups', { method: 'POST', body: { name: f.name.trim(), description: f.description } });
      if (device && g && g.id) await this.api(`devices/${device.id}/group`, { method: 'PATCH', body: { group_id: g.id } });
    }, 'Grupo creado.');
  }

  async renameGroup(g) {
    const f = await this.form('Renombrar grupo', 'pencil', [['name', 'Nombre', g.name], ['description', 'Descripción', g.description || '']], 'Guardar');
    if (!f || !f.name.trim()) return;
    return this.run(() => this.api(`groups/${g.id}`, { method: 'PATCH', body: { name: f.name.trim(), description: f.description } }), 'Grupo renombrado.');
  }

  async deleteGroup(g) {
    // El servidor también lo rechaza: puede haber equipos que esta cuenta no ve.
    const n = this.devices.filter((d) => d.group_id === g.id).length;
    if (n) return this.notice(`No se puede eliminar «${g.name}»`, `Tiene ${n === 1 ? '1 equipo' : `${n} equipos`}. Movelos a otro grupo o eliminalos primero.`);
    if (!await this.confirm(`¿Eliminar el grupo «${g.name}»?`, 'No tiene equipos adentro. Deja de verlo también quien lo tenga compartido.', 'Eliminar grupo')) return;
    return this.run(async () => {
      await this.api(`groups/${g.id}`, { method: 'DELETE' });
      delete this.folderColors[g.id];
      store.set('groupColors', this.folderColors);
    }, 'Grupo eliminado.');
  }

  async assign(gid) {
    const f = await this.form('Agregar equipo', 'monitor', [
      ['connection_id', 'ID del equipo', '', 'id'],
      ['alias', 'Nombre (opcional)', ''],
      ['group_id', 'Grupo', gid || '', 'select', [['', 'Mis Dispositivos'], ...this.folders().filter((x) => x.gid && x.drop).map((x) => [x.gid, x.name])]],
      ['password', 'Contraseña (opcional)', '', 'password'],
    ], 'Agregar', PW_HELP);
    if (!f || !f.connection_id.trim()) return;
    gid = f.group_id || null;
    const dup = this.savedAs(f.connection_id);
    if (dup) {
      const see = await this.confirm('Ese ID ya está agendado', `Está como «${this.name(dup)}» en «${this.folderName(dup)}».`, 'Ver equipo', false);
      if (see) this.reveal(dup);
      return;
    }
    let added;
    await this.run(async () => {
      added = await this.api('devices/assign', {
        method: 'POST', body: { connection_id: f.connection_id.trim(), group_id: gid, alias: f.alias.trim() || null, owner_email: null },
      });
    }, 'Equipo agregado.');
    if (added && this.collapsed.delete(gid || 'mine')) { this.saveCollapsed(); this.render(); }
    if (added && f.password.trim()) await this.savePassword(added.device.id, f.alias.trim() || added.device.hostname, f.password.trim());
  }

  /** Guarda en la cuenta la contraseña del equipo. Si no sirve, dice por qué y la vuelve a pedir. */
  async savePassword(id, name, password) {
    for (;;) {
      try {
        const r = await this.api(`devices/${id}/saved-password`, { method: 'PUT', body: { password, fix: true } });
        this.toast(r.fixed ? 'El equipo tenía solo la contraseña aleatoria: le pusimos una fija, guardada en tu cuenta.' : 'Contraseña guardada en tu cuenta.');
        return this.load();
      } catch (e) {
        const f = await this.form(`Contraseña de ${name}`, 'lock', [['password', 'Contraseña', '', 'password']], 'Guardar', `Falta la contraseña: ${e.message || e}`);
        if (!f || !f.password.trim()) return undefined;
        password = f.password.trim();
      }
    }
  }

  /** Equipo de la lista con ese ID (se escriba con o sin espacios), o undefined. */
  savedAs(code) {
    const norm = (s) => String(s || '').replace(/[^a-z0-9]/gi, '').toUpperCase();
    const id = norm(code);
    return id ? this.devices.find((d) => norm(d.public_code) === id) : undefined;
  }

  /** Carpeta donde se ve el equipo; una que la cuenta no ve no se nombra. */
  folderName(d) { return (this.groups.find((g) => g.id === d.group_id) || { name: 'Mis Dispositivos' }).name; }

  /** Abre la carpeta del equipo y lo deja seleccionado a la vista. */
  reveal(d) {
    $('device-filter').value = '';
    const g = this.groups.find((x) => x.id === d.group_id);
    this.collapsed.delete('root');
    this.collapsed.delete(g ? g.id : 'mine');
    this.saveCollapsed();
    this.render();
    this.select(d.id);
    // El mismo equipo puede estar también en Recientes: se muestra el de su carpeta.
    const row = $('tree-rows').querySelector(`.trow.dev[data-id="${CSS.escape(d.id)}"][data-folder="${CSS.escape(g ? g.id : 'mine')}"]`);
    if (row) row.scrollIntoView({ block: 'nearest' });
  }

  async remove(d) {
    const own = !d.fromAgenda && this.isAdmin;
    const ok = await this.confirm(`¿Eliminar ${this.name(d)}?`,
      own ? 'Se quita el equipo del servidor. Para volver a verlo hay que agregarlo de nuevo.' : 'Se quita de tu libreta.', 'Eliminar');
    if (!ok) return;
    const a = this.agenda.get(d.id);
    if (this.selected === d.id) { this.selected = null; $('drawer').hidden = true; }
    return this.run(() => own ? this.api(`devices/${d.id}`, { method: 'DELETE' }) : a ? this.api(`address-book/${a.id}`, { method: 'DELETE' })
      : this.api(`devices/${d.id}/group`, { method: 'PATCH', body: { group_id: null } }), 'Eliminado.');
  }

  async forceUpdate(d) {
    if (!await this.confirm(`¿Actualizar ${this.name(d)} a ${this.appVersion}?`, 'El equipo baja la versión nueva y se reinicia el cliente. Una sesión abierta se corta unos segundos.', 'Actualizar', false)) return;
    return this.run(() => this.api(`devices/${d.id}/force-update`, { method: 'POST', body: {} }), 'Actualización enviada.');
  }

  /** Compartir grupo: como el diálogo del escritorio (correo + permiso, y la lista de con quién). */
  shareGroup(g) {
    const dlg = $('share-dialog');
    $('share-title').textContent = `Compartir «${g.name}»`;
    $('share-email').value = '';
    let perm = 'read_write';
    const paintPerm = () => {
      $('share-perm').innerHTML = PERMS.map(([v, l]) => `<button type="button" role="radio" data-perm="${v}" aria-checked="${v === perm}" class="${v === perm ? 'on' : ''}">${l}</button>`).join('');
      $('share-help').textContent = PERM_HELP[perm];
    };
    $('share-perm').onclick = (e) => { const b = e.target.closest('[data-perm]'); if (b) { perm = b.dataset.perm; paintPerm(); } };
    paintPerm();
    // Lista de usuarios de la organización para elegir (si la cuenta puede verla).
    if (!this.orgUsers) {
      this.orgUsers = [];
      this.api('users').then((l) => { this.orgUsers = Array.isArray(l) ? l : []; fillUsers(); }).catch(() => {});
    }
    const fillUsers = () => {
      $('share-users').innerHTML = this.orgUsers.filter((u) => u.is_active !== false && u.role !== 'client' && u.email !== (this.me && this.me.email))
        .map((u) => `<option value="${esc(u.email)}">${esc(u.display_name || '')}</option>`).join('');
    };
    fillUsers();
    const paint = () => {
      const cur = this.groups.find((x) => x.id === g.id) || g;
      const shares = cur.shares || [];
      $('share-empty').hidden = shares.length > 0;
      $('share-list').innerHTML = shares.map((s) => `<li data-email="${esc(s.user_email)}" data-uid="${esc(s.user_id)}">
        <span class="who"><strong>${esc(s.user_display_name || s.user_email)}</strong><small>${esc(s.user_email)}</small></span>
        ${permSelect(s.permission)}<button type="button" class="icon danger" data-unshare title="Dejar de compartir">${svg('x')}</button></li>`).join('');
    };
    const share = async (email, permission) => {
      try {
        await this.api(`groups/${g.id}/shares`, { method: 'POST', body: { user_email: email, permission } });
        this.toast(`Compartido con ${email}: ${PERMS.find(([v]) => v === permission)[1]}.`);
      } catch (e) { this.toast(e.message || String(e), true); }
      await this.load();
      paint();
    };
    $('share-add').onclick = () => {
      const email = $('share-email').value.trim();
      if (!email) return $('share-email').focus();
      $('share-email').value = '';
      share(email, perm);
    };
    $('share-email').onkeydown = (e) => { if (e.key === 'Enter') { e.preventDefault(); $('share-add').click(); } };
    $('share-list').onchange = (e) => {
      const li = e.target.closest('li');
      if (li && e.target.matches('select')) share(li.dataset.email, e.target.value);
    };
    $('share-list').onclick = async (e) => {
      const li = e.target.closest('li');
      if (!li || !e.target.closest('[data-unshare]')) return;
      try {
        await this.api(`groups/${g.id}/shares/${li.dataset.uid}`, { method: 'DELETE' });
        this.toast(`Ya no se comparte con ${li.dataset.email}.`);
      } catch (err) { this.toast(err.message || String(err), true); }
      await this.load();
      paint();
    };
    paint();
    dlg.showModal();
    $('share-email').focus();
  }

  // ------------------------------------------------------------------ detalles

  showDetails(id, open) {
    const d = this.byId(id);
    if (!d) { $('drawer').hidden = true; return; }
    if (open) $('drawer').hidden = false;
    if ($('drawer').hidden) return;
    const st = statusOf(d);
    const t = TYPES[typeOf(d)];
    const a = this.agenda.get(d.id) || {};
    const g = this.groups.find((x) => x.id === d.group_id);
    const rows = [
      ['Sistema', [d.os_name, d.os_arch].filter(Boolean).join(' ')],
      ['Tipo', t.label],
      ['Versión', d.agent_version],
      ['Grupo', g ? g.name : 'Mis Dispositivos'],
      ['Empresa', a.client_company], ['Contacto', [a.contact_name, a.contact_email].filter(Boolean).join(' · ')],
      ['Propietario', d.owner_email], ['Pantalla', d.screen_width ? `${d.screen_width}×${d.screen_height}` : ''],
      ['IP', (d.lan_ips || []).join(', ')], ['MAC', (d.mac_addresses || []).join(', ')],
      ['Último contacto', d.status === 'online' ? 'Ahora' : ago(d.last_heartbeat_at)],
      ['Contraseña fija', d.has_personal_password ? 'Sí' : ''],
      ['Notas', a.notes],
    ].filter(([, v]) => v);
    $('drawer-body').innerHTML = `<div class="dhead"><span class="os big" data-color="${esc(d.accent_color || '')}">${svg(deviceIcon(d))}</span>
      <div><strong>${esc(this.name(d))}</strong><span class="mono"><span class="dot ${st.cls}"></span>${esc(d.public_code)}</span></div></div>
      <dl>${rows.map(([k, v]) => `<dt>${esc(k)}</dt><dd>${esc(v)}</dd>`).join('')}</dl>`;
    for (const el of $('drawer-body').querySelectorAll('[data-color]')) el.style.setProperty('--c', el.dataset.color);
    $('drawer-connect').disabled = d.status !== 'online';
    $('drawer-connect').onclick = () => this.connect(d.id, this.name(d));
    $('drawer-view').onclick = () => this.connect(d.id, this.name(d), { view: true });
    $('drawer-edit').onclick = () => this.edit(d);
    $('drawer-copy').onclick = () => this.copyId(d.public_code);
  }

  // ------------------------------------------------------------------ diálogos

  form(title, icon, fields, okLabel, note = '') {
    const dlg = $('form-dialog');
    $('form-title').innerHTML = `${svg(icon)}<span></span>`;
    $('form-title').querySelector('span').textContent = title;
    $('form-ok').lastChild.textContent = okLabel;
    $('form-fields').innerHTML = fields.map(([k, label, , type, options]) => `<label>${esc(label)}${type === 'textarea'
      ? `<textarea name="${k}" rows="3"></textarea>`
      : type === 'select' ? `<select name="${k}">${options.map(([v, t]) => `<option value="${esc(v)}">${esc(t)}</option>`).join('')}</select>`
      : `<input name="${k}" ${type === 'email' ? 'type="email"' : type === 'password' ? 'type="password"' : ''} ${type === 'id' ? 'inputmode="numeric" class="mono-in" placeholder="123 456 789" required' : ''} autocomplete="${type === 'password' ? 'new-password' : 'off'}">`}</label>`).join('') + (note ? `<p class="faint">${esc(note)}</p>` : '');
    fields.forEach(([k, , v]) => { dlg.querySelector(`[name="${k}"]`).value = v; });
    dlg.showModal();
    dlg.querySelector('input, textarea').select();
    return new Promise((resolve) => {
      dlg.onclose = () => {
        const out = {};
        for (const [k] of fields) out[k] = dlg.querySelector(`[name="${k}"]`).value;
        dlg.querySelectorAll('[type=password]').forEach((i) => { i.value = ''; });
        if (dlg.returnValue !== 'ok') return resolve(null);
        resolve(out);
      };
    });
  }

  /** Aviso con un solo botón, en el mismo diálogo que `confirm`. */
  async notice(title, text) {
    $('confirm-cancel').hidden = true;
    try { await this.confirm(title, text, 'Entendido', false); } finally { $('confirm-cancel').hidden = false; }
  }

  confirm(title, text, okLabel, danger = true) {
    const dlg = $('confirm-dialog');
    $('confirm-title').textContent = title;
    $('confirm-text').textContent = text;
    $('confirm-ok').textContent = okLabel;
    $('confirm-ok').className = danger ? 'btn danger' : 'btn primary';
    dlg.showModal();
    return new Promise((resolve) => { dlg.onclose = () => resolve(dlg.returnValue === 'ok'); });
  }
}

/** Roles con administración (como `is_admin` del servidor). */
export function isAdminRole(role) {
  return ['instance_admin', 'admin', 'org_admin'].includes((role || '').toLowerCase());
}

/** Recientes: los últimos 5 equipos abiertos desde este navegador. */
export function rememberRecent(id) {
  const list = store.get('recent', []).filter((x) => x !== id);
  list.unshift(id);
  store.set('recent', list.slice(0, 5));
}
