// «Agregar equipo»: muestra qué equipo es el ID mientras se escribe, deja buscar o crear el
// grupo en la misma lista, y agrega (Enter) o agrega y conecta. Esc cierra la lista y después
// el formulario. Funciona igual en compu y celular.

const $ = (id) => document.getElementById(id);
const el = (tag, cls, text) => Object.assign(document.createElement(tag), { className: cls || '', textContent: text || '' });
const norm = (s) => String(s || '').replace(/[^a-z0-9]/gi, '').toUpperCase();
/** 9 dígitos, o prefijo y número en los servidores viejos (AD-106562). */
const complete = (code) => (/^\d*$/.test(code) ? code.length === 9 : code.length >= 8);
const MINE = 'Mis Dispositivos';
const NAME_HINT = 'Ej.: PC de Sofía';

/** Abre el formulario. `dv` es la libreta (`Devices`) y `gid` el grupo de entrada. */
export function openAdd(dv, gid = null) {
  const dlg = $('add-dialog');
  const [id, alias, pw, status, list, query] = ['add-id', 'add-name', 'add-pw', 'add-status', 'add-list', 'add-query'].map($);
  let group = gid || null;
  let look = null; // { code, state: 'wait' | 'found' | 'missing' | 'error' | 'none', data }
  let timer = 0;
  let busy = false;

  const folders = () => dv.folders().filter((f) => f.drop);
  const fail = (text) => { $('add-error').textContent = text || ''; $('add-error').hidden = !text; };

  // ---------------------------------------------------------------- qué equipo es
  const canAdd = () => Boolean(norm(id.value)) && !busy && !dv.savedAs(id.value)
    && !(look && (look.state === 'missing' || (look.state === 'found' && look.data.saved)));

  const paint = () => {
    const mine = dv.savedAs(id.value);
    const d = look && look.state === 'found' ? look.data : null;
    status.className = 'add-status';
    status.replaceChildren();
    const say = (text, cls) => { status.append(el('span', 'cut', text)); if (cls) status.classList.add(cls); };
    if (mine) {
      say(`Ya está en «${dv.folderName(mine)}» como «${dv.name(mine)}».`, 'warn');
      const go = el('button', 'link', 'Ver equipo');
      go.type = 'button';
      go.onclick = () => { dlg.close(); dv.reveal(mine); };
      status.append(go);
    } else if (d && d.saved) {
      say(`Ya está en «${d.saved.folder}» como «${d.saved.name}».`, 'warn');
    } else if (d) {
      status.append(el('span', d.online ? 'dot ok' : 'dot'), el('b', '', d.hostname));
      say([d.os_name, d.online ? 'en línea' : 'desconectado'].filter(Boolean).join(' · '));
    } else if (look && look.state === 'missing') say('No encontramos ese ID. Revisalo en el otro equipo.', 'bad');
    else if (look && look.state === 'error') say(look.data, 'warn');
    else if (look && look.state === 'wait') say('Buscando el equipo…');
    else if (!complete(norm(id.value))) say('Al completar el ID te mostramos qué equipo es.');
    alias.placeholder = (d && d.hostname) || NAME_HINT;
    $('add-help').textContent = d && d.only_random ? 'Solo tiene la aleatoria: escribila y queda como fija.' : 'Queda guardada en tu cuenta.';
    const f = folders().find((x) => (x.gid || null) === group);
    $('add-group-name').textContent = f ? f.name : MINE;
    $('add-ok').textContent = busy ? 'Agregando…' : 'Agregar';
    $('add-ok').disabled = $('add-connect').disabled = !canAdd();
  };

  const lookup = () => {
    const code = norm(id.value);
    if (look && look.code === code) return;
    clearTimeout(timer);
    fail('');
    look = null;
    if (complete(code) && !dv.savedAs(code)) {
      const mine = look = { code, state: 'wait' };
      timer = setTimeout(async () => {
        try {
          const data = await dv.api(`devices/lookup?connection_id=${encodeURIComponent(code)}`);
          Object.assign(mine, data.exists ? { state: 'found', data } : { state: 'missing' });
        } catch (e) {
          // Un servidor anterior no tiene esta búsqueda: se puede agregar igual.
          Object.assign(mine, e.status === 429 ? { state: 'error', data: e.message } : { state: 'none' });
        }
        if (look === mine && dlg.open) paint();
      }, 250);
    }
    paint();
  };

  // ---------------------------------------------------------------- grupo
  const closeList = () => { list.hidden = true; $('add-group').setAttribute('aria-expanded', 'false'); };
  const choose = (g) => { group = g; closeList(); paint(); $('add-group').focus(); };
  const matches = () => folders().filter((f) => f.name.toLowerCase().includes(query.value.trim().toLowerCase()));

  const create = async () => {
    const name = query.value.trim();
    if (!name) { query.focus(); query.placeholder = 'Escribí el nombre del grupo nuevo'; return; }
    try {
      const g = await dv.api('groups', { method: 'POST', body: { name, description: '' } });
      await dv.load();
      if (!dv.groups.some((x) => x.id === g.id)) dv.groups.push(g);
      if (!list.hidden) choose(g.id);
    } catch (e) { fail(`No se creó el grupo: ${e.message || e}`); }
  };

  const paintList = () => {
    const name = query.value.trim();
    $('add-rows').replaceChildren(...matches().map((f) => {
      const b = el('button', (f.gid || null) === group ? 'on' : '');
      b.type = 'button';
      b.append(el('span', 'cut', f.name), el('small', '', f.items.length === 1 ? '1 equipo' : `${f.items.length} equipos`));
      b.onclick = () => choose(f.gid || null);
      return b;
    }));
    const exists = folders().some((f) => f.name.toLowerCase() === name.toLowerCase());
    $('add-new').textContent = name && !exists ? `Crear «${name}»` : '+ Nuevo grupo';
  };

  const openList = () => {
    query.value = '';
    query.placeholder = 'Buscar o crear un grupo';
    paintList();
    list.classList.remove('up');
    list.hidden = false;
    $('add-group').setAttribute('aria-expanded', 'true');
    list.classList.toggle('up', list.getBoundingClientRect().bottom > innerHeight - 8);
    query.focus();
  };

  // ---------------------------------------------------------------- agregar
  const submit = async (connect) => {
    if (!canAdd()) return;
    const password = pw.value.trim();
    const name = alias.value.trim();
    const target = group;
    busy = true;
    fail('');
    paint();
    let added;
    try {
      added = await dv.api('devices/assign', {
        method: 'POST', body: { connection_id: id.value.trim(), group_id: target, alias: name || null, owner_email: null },
      });
    } catch (e) {
      busy = false;
      fail(e.message || String(e));
      paint();
      return;
    }
    busy = false;
    dlg.close();
    const device = added.device;
    if (dv.collapsed.delete(target || 'mine')) dv.saveCollapsed();
    dv.toast('Equipo agregado.');
    await dv.load();
    if (password) await dv.savePassword(device.id, name || device.hostname, password);
    if (connect) dv.connect(device.id, name || device.hostname);
  };

  id.value = alias.value = pw.value = '';
  fail('');
  closeList();
  id.oninput = lookup;
  $('add-group').onclick = () => (list.hidden ? openList() : closeList());
  query.oninput = paintList;
  query.onkeydown = (e) => {
    if (e.key !== 'Enter') return;
    e.preventDefault();
    const first = matches()[0];
    if (first) choose(first.gid || null); else create();
  };
  $('add-new').onclick = create;
  $('add-form').onsubmit = (e) => { e.preventDefault(); submit(false); };
  $('add-connect').onclick = () => submit(true);
  // Esc cierra primero la lista; un clic afuera de la lista también.
  dlg.onkeydown = (e) => {
    if (e.key === 'Escape' && !list.hidden) { e.preventDefault(); closeList(); $('add-group').focus(); }
  };
  dlg.onpointerdown = (e) => { if (!list.hidden && !e.target.closest('.add-pick')) closeList(); };
  dlg.onclose = () => { clearTimeout(timer); look = null; pw.value = ''; };
  paint();
  dlg.showModal();
  id.focus();
}
