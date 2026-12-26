// Archivos del equipo remoto desde el navegador: el mismo explorador del escritorio (mensajes
// Fs* del protocolo, cifrados en la sesión Noise). Recorrer unidades y carpetas, bajar
// (un archivo tal cual; varios o carpetas en un .zip), subir (botón o arrastrando), crear
// carpeta, renombrar y borrar. Soltar archivos sobre la pantalla los pone en el portapapeles
// del equipo para pegarlos con Ctrl+V, como en la app de escritorio.
//
// El visor web habla la versión 1 de las copias (no contesta `FsHello`), así el equipo no le
// pide acks ni SHA-256 por archivo; el navegador junta los bloques en memoria o, con un solo
// archivo en Chrome/Edge, los escribe directo al disco con el selector de "Guardar como".

const $ = (id) => document.getElementById(id);
const CHUNK = 64 * 1024;
const MAX_BUFFERED = 1 << 20;
const MEMORY_WARN = 1536 * 1024 * 1024;

function esc(s) {
  return String(s).replace(/[&<>"']/g, (c) => ({ '&': '&amp;', '<': '&lt;', '>': '&gt;', '"': '&quot;', "'": '&#39;' }[c]));
}
const svg = (id) => `<svg><use href="#i-${id}"/></svg>`;

export function size(n) {
  if (n < 1024) return `${n} B`;
  if (n < 1 << 20) return `${(n / 1024).toFixed(1)} KB`;
  if (n < 1 << 30) return `${(n / 1048576).toFixed(1)} MB`;
  return `${(n / 1073741824).toFixed(2)} GB`;
}
const sep = (p) => (p.includes('\\') || /^[A-Za-z]:/.test(p) ? '\\' : '/');
export function join(dir, name) { const s = sep(dir); return dir.endsWith(s) ? dir + name : dir + s + name; }
/** Carpeta de arriba; null = ya es la raíz de una unidad. */
export function parent(path) {
  const s = sep(path);
  if (path === '/' || /^[A-Za-z]:\\?$/.test(path)) return null;
  const p = path.endsWith(s) ? path.slice(0, -1) : path;
  const i = p.lastIndexOf(s);
  if (i < 0) return null;
  const up = p.slice(0, i + 1);
  if (up === '/' || /^[A-Za-z]:\\$/.test(up)) return up;
  return up.length > 1 ? up.slice(0, -1) : up;
}
const baseName = (rel) => rel.split(/[\\/]/).filter(Boolean).pop() || '';
const cleanName = (n) => n.replace(/[\\/:*?"<>|]/g, '_');
const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
const DATE = new Intl.DateTimeFormat('es-AR', { dateStyle: 'short', timeStyle: 'short' });

// ---------------------------------------------------------------- zip sin compresión

const CRC = (() => {
  const t = new Uint32Array(256);
  for (let n = 0; n < 256; n++) { let c = n; for (let k = 0; k < 8; k++) c = c & 1 ? 0xedb88320 ^ (c >>> 1) : c >>> 1; t[n] = c >>> 0; }
  return t;
})();
function crc32(parts) {
  let c = 0xffffffff;
  for (const p of parts) for (let i = 0; i < p.length; i++) c = CRC[(c ^ p[i]) & 0xff] ^ (c >>> 8);
  return (c ^ 0xffffffff) >>> 0;
}
function dosTime(ms) {
  const d = new Date(ms || Date.now());
  const time = (d.getHours() << 11) | (d.getMinutes() << 5) | (d.getSeconds() >> 1);
  const date = ((Math.max(1980, d.getFullYear()) - 1980) << 9) | ((d.getMonth() + 1) << 5) | d.getDate();
  return [time, date];
}
/** `entries`: [{ path, dir, chunks, size, mtime }] → Blob .zip (store, sin compresión). */
export function zip(entries) {
  const enc = new TextEncoder();
  const out = [], central = [];
  let offset = 0;
  for (const e of entries) {
    const name = enc.encode(e.path.replace(/\\/g, '/') + (e.dir ? '/' : ''));
    const data = e.dir ? [] : e.chunks;
    const len = e.dir ? 0 : e.size;
    const crc = e.dir ? 0 : crc32(data);
    const [t, d] = dosTime(e.mtime);
    const h = new DataView(new ArrayBuffer(30));
    h.setUint32(0, 0x04034b50, true); h.setUint16(4, 20, true); h.setUint16(6, 0x0800, true);
    h.setUint16(10, t, true); h.setUint16(12, d, true); h.setUint32(14, crc, true);
    h.setUint32(18, len, true); h.setUint32(22, len, true); h.setUint16(26, name.length, true);
    out.push(h, name, ...data);
    const c = new DataView(new ArrayBuffer(46));
    c.setUint32(0, 0x02014b50, true); c.setUint16(4, 20, true); c.setUint16(6, 20, true); c.setUint16(8, 0x0800, true);
    c.setUint16(12, t, true); c.setUint16(14, d, true); c.setUint32(16, crc, true);
    c.setUint32(20, len, true); c.setUint32(24, len, true); c.setUint16(28, name.length, true);
    c.setUint32(38, e.dir ? 0x10 : 0, true); c.setUint32(42, offset, true);
    central.push(c, name);
    offset += 30 + name.length + len;
  }
  const cdSize = central.reduce((n, p) => n + p.byteLength, 0);
  const end = new DataView(new ArrayBuffer(22));
  end.setUint32(0, 0x06054b50, true); end.setUint16(8, entries.length, true); end.setUint16(10, entries.length, true);
  end.setUint32(12, cdSize, true); end.setUint32(16, offset, true);
  return new Blob([...out, ...central, end], { type: 'application/zip' });
}

function saveBlob(blob, name) {
  const a = document.createElement('a');
  a.href = URL.createObjectURL(blob);
  a.download = name;
  document.body.appendChild(a);
  a.click();
  a.remove();
  setTimeout(() => URL.revokeObjectURL(a.href), 60000);
}

// ---------------------------------------------------------------- explorador

export class Files {
  /** `session`: { core, send, ws, name }. `ui`: { toast }. */
  constructor(session, ui) {
    this.s = session;
    this.ui = ui;
    this.ready = false;
    this.nextReq = 1;
    this.waiting = new Map();
    this.path = null;
    this.entries = [];
    this.selected = new Set();
    this.down = null; // bajada en curso
    this.up = null; // subida en curso
    this.bind();
  }

  hello() { this.s.send(this.s.core.fs_hello()); }

  msg(m) { this.s.send(this.s.core.fs(JSON.stringify(m))); }

  request(op) {
    const req_id = this.nextReq++;
    return new Promise((resolve, reject) => {
      this.waiting.set(req_id, { resolve, reject });
      this.msg({ FsRequest: { req_id, op } });
    });
  }

  // -------------------------------------------------------------- mensajes del equipo

  onMessage(m) {
    const [kind, v] = Object.entries(m)[0];
    switch (kind) {
      case 'FsHello': this.ready = true; $('btn-files').disabled = false; break;
      case 'FsResponse': {
        const w = this.waiting.get(v.req_id);
        if (!w) break;
        this.waiting.delete(v.req_id);
        if ('Err' in v.result) w.reject(new Error(v.result.Err)); else w.resolve(v.result.Ok);
        break;
      }
      case 'FsJobStart': case 'FsJobStartV2': {
        const d = this.down;
        if (d && d.job === v.job && !d.started) { d.started = true; d.total = v.total_bytes; this.progress(); }
        else this.msg({ FsJobResult: { job: v.job, ok: false, message: 'Transferencia rechazada' } });
        break;
      }
      case 'FsItem': {
        const d = this.down;
        if (!d || d.job !== v.job) break;
        this.closeItem();
        const parts = v.rel_path.split(/[\\/]/).filter((p) => p && p !== '.' && p !== '..');
        if (!parts.length) { this.abortDown('El equipo mandó un nombre de archivo inválido.', true); break; }
        d.cur = { path: parts.join('/'), dir: v.is_dir, chunks: [], size: 0, mtime: v.mtime_ms, expect: v.size };
        d.label = parts[parts.length - 1];
        if (v.is_dir) this.closeItem();
        this.progress();
        break;
      }
      case 'FsItemAck': case 'FsItemEnd': break;
      case 'FsJobEnd': {
        const d = this.down;
        if (!d || d.job !== v.job) break;
        if (!v.ok) { this.abortDown(v.message || 'El equipo canceló la copia.', false); break; }
        this.finishDown();
        break;
      }
      case 'FsJobResult': {
        const u = this.up;
        if (!u || u.job !== v.job) break;
        u.result = v;
        if (!u.sending) this.endUp();
        break;
      }
    }
  }

  onData(job, data) {
    const d = this.down;
    if (!d || d.job !== job || !d.cur || d.cur.dir) return;
    if (d.writer) d.write = d.write.then(() => d.writer.write(data)).catch((e) => this.abortDown(`No se pudo guardar: ${e.message}`, true));
    else d.cur.chunks.push(data);
    d.cur.size += data.length;
    d.done += data.length;
    if (!d.writer && d.done > MEMORY_WARN && !d.warned) { d.warned = true; this.ui.toast('La copia es muy grande para el navegador; puede fallar.', true); }
    this.progress();
  }

  closeItem() {
    const d = this.down;
    if (d && d.cur) { d.items.push(d.cur); d.cur = null; }
  }

  // -------------------------------------------------------------- panel

  bind() {
    $('btn-files').disabled = true;
    $('btn-files').onclick = () => this.toggle();
    $('fs-close').onclick = () => this.toggle(false);
    $('fs-up').onclick = () => { const p = this.path && parent(this.path); p ? this.list(p) : this.drives(); };
    $('fs-home').onclick = () => this.drives();
    $('fs-refresh').onclick = () => (this.path ? this.list(this.path) : this.drives());
    $('fs-path').onkeydown = (e) => { if (e.key === 'Enter') { e.preventDefault(); const p = e.target.value.trim(); p ? this.list(p) : this.drives(); } };
    $('fs-upload').onclick = () => $('fs-pick').click();
    $('fs-pick').onchange = (e) => { const f = [...e.target.files]; e.target.value = ''; if (f.length) this.upload(f.map((file) => ({ file, rel: file.name })), this.path); };
    $('fs-download').onclick = () => this.download([...this.selected]);
    $('fs-mkdir').onclick = () => this.mkdir();
    $('fs-rename').onclick = () => this.rename();
    $('fs-delete').onclick = () => this.remove();
    $('fs-job-cancel').onclick = () => this.cancel();
    const list = $('fs-list');
    list.onclick = (e) => {
      const row = e.target.closest('.fs-row');
      if (!row) { this.select(null); return; }
      this.select(row.dataset.path, e.ctrlKey || e.metaKey, e.shiftKey);
    };
    list.ondblclick = (e) => {
      const row = e.target.closest('.fs-row');
      if (!row) return;
      if (row.dataset.dir === '1') this.list(row.dataset.path);
      else if (this.path) this.download([row.dataset.path]);
    };
    list.onkeydown = (e) => {
      if (e.key === 'Delete' && this.selected.size) this.remove();
      else if (e.key === 'F2' && this.selected.size === 1) this.rename();
      else if (e.key === 'Backspace') $('fs-up').click();
      else return;
      e.preventDefault();
    };
    // Soltar archivos del PC sobre la lista = subirlos a esta carpeta.
    const panel = $('files');
    panel.ondragover = (e) => { if (this.path && e.dataTransfer.types.includes('Files')) { e.preventDefault(); e.stopPropagation(); panel.classList.add('drop'); } };
    panel.ondragleave = (e) => { if (!panel.contains(e.relatedTarget)) panel.classList.remove('drop'); };
    panel.ondrop = async (e) => {
      e.preventDefault(); e.stopPropagation(); panel.classList.remove('drop');
      if (!this.path) return;
      const items = await dropped(e.dataTransfer);
      if (items.length) this.upload(items, this.path);
    };
  }

  toggle(open = $('files').hidden) {
    if (open && !this.ready) { this.ui.toast('Este equipo no ofrece sus archivos (sesión sin control o AgentDesk viejo).', true); return; }
    if (open && !$('chat').hidden) $('chat-close').click();
    $('files').hidden = !open;
    $('viewer').classList.toggle('with-files', open);
    $('btn-files').classList.toggle('on', open);
    if (open && !this.loaded) { this.loaded = true; this.drives(); }
    if (open) $('fs-list').focus(); else this.s.focusInput();
  }

  async drives() {
    try {
      const r = await this.request('Drives');
      const d = r.Drives || { drives: [], places: [] };
      this.path = null;
      this.entries = [
        ...d.places.map((p) => ({ name: p.label || p.path, path: p.path, dir: true, kind: 'place' })),
        ...d.drives.map((p) => ({ name: p.label ? `${p.label} (${p.path})` : p.path, path: p.path, dir: true, kind: 'drive', free: p.free_bytes, total: p.total_bytes })),
      ];
      this.render();
    } catch (e) { this.ui.toast(e.message, true); }
  }

  async list(path) {
    try {
      const r = await this.request({ List: { path } });
      const l = r.Listing;
      this.path = l.path;
      this.entries = l.entries
        .map((e) => ({ name: e.name, path: join(l.path, e.name), dir: e.is_dir, size: e.size, mtime: e.mtime_ms, hidden: e.hidden }))
        .sort((a, b) => (a.dir !== b.dir ? (a.dir ? -1 : 1) : a.name.localeCompare(b.name, 'es', { sensitivity: 'base' })));
      this.render();
    } catch (e) { this.ui.toast(e.message, true); }
  }

  render() {
    this.selected.clear();
    this.anchor = null;
    $('fs-path').value = this.path || '';
    $('fs-path').placeholder = 'Unidades y lugares';
    $('fs-up').disabled = !this.path;
    $('fs-upload').disabled = !this.path;
    $('fs-mkdir').disabled = !this.path;
    const rows = this.entries.map((e) => {
      const icon = e.kind === 'drive' ? 'disk' : e.dir ? 'folder' : 'file';
      const meta = e.kind === 'drive' ? (e.total ? `${size(e.free)} libres de ${size(e.total)}` : '')
        : e.dir ? (e.mtime ? DATE.format(e.mtime) : '') : `${size(e.size)}${e.mtime ? ' · ' + DATE.format(e.mtime) : ''}`;
      return `<div class="fs-row${e.hidden ? ' faded' : ''}" data-path="${esc(e.path)}" data-dir="${e.dir ? 1 : 0}" draggable="false">${svg(icon)}<span class="fs-name">${esc(e.name)}</span><span class="fs-meta faint">${esc(meta)}</span></div>`;
    });
    $('fs-list').innerHTML = rows.join('') || '<p class="faint fs-empty">Carpeta vacía</p>';
    this.tools();
  }

  select(path, add = false, range = false) {
    if (!path) this.selected.clear();
    else if (range && this.anchor) {
      const paths = this.entries.map((e) => e.path);
      const [a, b] = [paths.indexOf(this.anchor), paths.indexOf(path)].sort((x, y) => x - y);
      if (!add) this.selected.clear();
      for (const p of paths.slice(a, b + 1)) this.selected.add(p);
    } else if (add) { this.selected.has(path) ? this.selected.delete(path) : this.selected.add(path); this.anchor = path; }
    else { this.selected = new Set([path]); this.anchor = path; }
    for (const row of $('fs-list').querySelectorAll('.fs-row')) row.classList.toggle('sel', this.selected.has(row.dataset.path));
    this.tools();
  }

  tools() {
    const n = this.selected.size, inFolder = Boolean(this.path), busy = Boolean(this.down || this.up);
    $('fs-download').disabled = !inFolder || !n || busy;
    $('fs-rename').disabled = !inFolder || n !== 1;
    $('fs-delete').disabled = !inFolder || !n;
    $('fs-upload').disabled = !inFolder || busy;
  }

  // -------------------------------------------------------------- operaciones

  async mkdir() {
    const name = await ask('Nueva carpeta', 'Nombre', 'Nueva carpeta', 'Crear');
    if (!name) return;
    try { await this.request({ Mkdir: { path: join(this.path, cleanName(name)) } }); this.list(this.path); }
    catch (e) { this.ui.toast(e.message, true); }
  }

  async rename() {
    const from = [...this.selected][0];
    const old = baseName(from);
    const name = await ask('Renombrar', 'Nombre nuevo', old, 'Renombrar');
    if (!name || name === old) return;
    try { await this.request({ Rename: { from, to: join(this.path, cleanName(name)) } }); this.list(this.path); }
    catch (e) { this.ui.toast(e.message, true); }
  }

  async remove() {
    const paths = [...this.selected];
    const what = paths.length === 1 ? `"${baseName(paths[0])}"` : `${paths.length} elementos`;
    if (!(await confirmDlg('Borrar en el equipo', `Se borra ${what} del equipo remoto. No se puede deshacer.`, 'Borrar'))) return;
    try { await this.request({ Delete: { paths } }); this.ui.toast('Borrado.'); this.list(this.path); }
    catch (e) { this.ui.toast(e.message, true); }
  }

  /** Bajar al PC: un archivo tal cual, varios o carpetas en un .zip. */
  async download(paths) {
    if (!paths.length || this.down || this.up) return;
    const entries = paths.map((p) => this.entries.find((e) => e.path === p)).filter(Boolean);
    const single = entries.length === 1 && !entries[0].dir;
    const name = single ? entries[0].name : `${entries.length === 1 ? entries[0].name : (baseName(this.path) || 'archivos')}.zip`;
    let writer = null;
    // Chrome/Edge: un archivo va directo al disco (sin límite de memoria).
    if (single && window.showSaveFilePicker) {
      try { writer = await (await window.showSaveFilePicker({ suggestedName: name })).createWritable(); }
      catch (e) { if (e.name === 'AbortError') return; }
    }
    const job = crypto.randomUUID();
    this.down = { job, name, single, writer, write: Promise.resolve(), items: [], cur: null, done: 0, total: entries.reduce((n, e) => n + (e.size || 0), 0), label: name };
    this.tools();
    this.progress();
    this.request({ Get: { job, paths, dest: { Dir: 'AgentDesk Web' }, conflict: 'Overwrite' } })
      .catch((e) => this.abortDown(e.message, false));
  }

  async finishDown() {
    const d = this.down;
    this.closeItem();
    try {
      if (d.writer) { await d.write; await d.writer.close(); }
      else {
        const files = d.items.filter((i) => !i.dir);
        if (d.single && files.length === 1 && d.items.length === 1) saveBlob(new Blob(files[0].chunks), d.name);
        else saveBlob(zip(d.items), d.name);
      }
      this.msg({ FsJobResult: { job: d.job, ok: true, message: `${d.items.filter((i) => !i.dir).length} archivo(s) recibidos` } });
      this.down = null;
      this.endJob(`✅ ${d.name} bajado.`);
    } catch (e) {
      this.abortDown(`No se pudo guardar: ${e.message}`, true);
    }
  }

  abortDown(message, tell) {
    const d = this.down;
    if (!d) return;
    this.down = null;
    if (tell) this.msg({ FsJobResult: { job: d.job, ok: false, message: 'Error en el navegador' } });
    if (d.writer) d.writer.abort().catch(() => {});
    this.endJob(message, true);
  }

  /** Subir archivos del PC (`items`: [{ file, rel }]) a `dir` del equipo, o a su portapapeles si `dir` es null. */
  async upload(items, dir) {
    if (this.down || this.up) { this.ui.toast('Esperá a que termine la copia en curso.', true); return; }
    if (!this.ready) { this.ui.toast('Este equipo no acepta archivos en esta sesión.', true); return; }
    const job = crypto.randomUUID();
    const total = items.reduce((n, i) => n + i.file.size, 0);
    const label = items.length === 1 ? items[0].file.name : `${items.length} archivos`;
    const u = this.up = { job, dir, sending: true, cancel: false, done: 0, total, label, result: null };
    this.tools();
    this.progress();
    const dest = dir ? { Dir: dir } : 'Clipboard';
    this.msg({ FsJobStart: { job, dest, conflict: 'KeepBoth', total_bytes: total, total_files: items.length } });
    try {
      for (const { file, rel } of items) {
        u.label = file.name;
        this.msg({ FsItem: { job, rel_path: rel, size: file.size, is_dir: false, mtime_ms: file.lastModified || Date.now() } });
        for (let at = 0; at < file.size; at += CHUNK) {
          if (u.cancel || u.result || this.s.closed) throw new Error(u.result ? u.result.message : 'Cancelado');
          while (this.s.ws.bufferedAmount > MAX_BUFFERED && !this.s.closed) await sleep(15);
          const data = new Uint8Array(await file.slice(at, at + CHUNK).arrayBuffer());
          this.s.send(this.s.core.fs_data(job, data));
          u.done += data.length;
          this.progress();
        }
      }
      this.msg({ FsJobEnd: { job, ok: true, message: '' } });
      u.sending = false;
      u.label = 'Esperando confirmación del equipo…';
      this.progress();
      if (u.result) this.endUp();
    } catch (e) {
      if (!u.result) this.msg({ FsJobEnd: { job, ok: false, message: e.message || 'Cancelado' } });
      u.sending = false;
      if (!u.result) u.result = { ok: false, message: e.message || 'Cancelado' };
      this.endUp();
    }
  }

  endUp() {
    const u = this.up;
    if (!u) return;
    this.up = null;
    const ok = u.result && u.result.ok;
    this.endJob(ok ? (u.dir ? '✅ Subido al equipo.' : '✅ En el portapapeles del equipo: pegalo con Ctrl+V.') : `No se pudo subir: ${u.result ? u.result.message : 'cancelado'}`, !ok);
    if (ok && u.dir && u.dir === this.path) this.list(this.path);
  }

  cancel() {
    if (this.up) this.up.cancel = true;
    if (this.down) this.abortDown('Copia cancelada.', true);
  }

  progress() {
    const j = this.down || this.up;
    if (!j) return;
    if (!this.pending) {
      this.pending = requestAnimationFrame(() => {
        this.pending = 0;
        const k = this.down || this.up;
        if (!k) return;
        $('fs-job').hidden = false;
        $('fs-job').dataset.dir = this.down ? 'down' : 'up';
        $('fs-job-name').textContent = `${this.down ? 'Bajando' : 'Subiendo'} ${k.label}`;
        $('fs-job-pct').textContent = `${size(k.done)}${k.total ? ` de ${size(k.total)} · ${Math.floor((k.done * 100) / k.total)} %` : ''}`;
        $('fs-job-bar').value = k.total ? k.done / k.total : 0;
      });
    }
  }

  endJob(message, bad = false) {
    $('fs-job').hidden = true;
    this.tools();
    if (message) this.ui.toast(message, bad);
  }

  close() {
    if (this.up) this.up.cancel = true;
    if (this.down && this.down.writer) this.down.writer.abort().catch(() => {});
    this.down = null;
    $('files').hidden = true;
    $('viewer').classList.remove('with-files');
    $('fs-job').hidden = true;
    $('btn-files').classList.remove('on');
  }
}

/** Archivos (y carpetas, en Chrome/Edge/Firefox) que se soltaron: [{ file, rel }]. */
export async function dropped(dt) {
  const roots = [...dt.items].map((i) => (i.webkitGetAsEntry ? i.webkitGetAsEntry() : null));
  if (!roots.some(Boolean)) return [...dt.files].map((file) => ({ file, rel: file.name }));
  const out = [];
  const walk = async (entry, prefix) => {
    if (!entry) return;
    if (entry.isFile) {
      const file = await new Promise((res, rej) => entry.file(res, rej));
      out.push({ file, rel: prefix + file.name });
    } else if (entry.isDirectory) {
      const reader = entry.createReader();
      for (;;) {
        const batch = await new Promise((res, rej) => reader.readEntries(res, rej));
        if (!batch.length) break;
        for (const e of batch) await walk(e, `${prefix}${entry.name}/`);
      }
    }
  };
  for (const r of roots) await walk(r, '');
  return out;
}

function ask(title, label, value, okLabel) {
  const dlg = $('form-dialog');
  $('form-title').innerHTML = `${svg('folder')}<span></span>`;
  $('form-title').querySelector('span').textContent = title;
  $('form-ok').lastChild.textContent = okLabel;
  $('form-fields').innerHTML = `<label><span></span><input name="v" autocomplete="off" required></label>`;
  $('form-fields').querySelector('span').textContent = label;
  const input = dlg.querySelector('[name="v"]');
  input.value = value;
  dlg.showModal();
  input.select();
  return new Promise((resolve) => { dlg.onclose = () => resolve(dlg.returnValue === 'ok' ? input.value.trim() : null); });
}

function confirmDlg(title, text, okLabel) {
  const dlg = $('confirm-dialog');
  $('confirm-title').textContent = title;
  $('confirm-text').textContent = text;
  $('confirm-ok').textContent = okLabel;
  $('confirm-ok').className = 'btn danger';
  dlg.showModal();
  return new Promise((resolve) => { dlg.onclose = () => resolve(dlg.returnValue === 'ok'); });
}
