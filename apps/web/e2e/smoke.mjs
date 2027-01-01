// Prueba de punta a punta de la PWA con Chrome real contra examples/fake_host.rs.
// Uso: node apps/web/e2e/smoke.mjs <dist/web>   (necesita playwright y Chrome)
import { spawn } from 'node:child_process';
import { fileURLToPath } from 'node:url';
import path from 'node:path';
import { chromium } from 'playwright';

const dist = path.resolve(process.argv[2] || 'dist/web');
const core = path.join(path.dirname(fileURLToPath(import.meta.url)), '..', 'core');
const port = 8000 + Math.floor(Math.random() * 900);
const host = spawn('cargo', ['run', '-q', '--example', 'fake_host', '--', dist, String(port)], { cwd: core });
let log = '';
host.stdout.on('data', (d) => { log += d; });
host.stderr.on('data', (d) => process.stderr.write(d));
const waitLog = async (text, ms = 120000) => {
  const end = Date.now() + ms;
  while (!log.includes(text)) {
    if (Date.now() > end) throw new Error(`no apareció "${text}" en el equipo de prueba:\n${log}`);
    await new Promise((r) => setTimeout(r, 100));
  }
};
const check = (ok, msg) => { if (!ok) throw new Error(msg); console.log('✓', msg); };

let browser;
try {
  await waitLog('LISTO');
  browser = await chromium.launch({ executablePath: process.env.CHROME || '/usr/bin/google-chrome', args: ['--no-sandbox'] });
  const page = await browser.newPage({ viewport: { width: 1000, height: 700 } });
  page.on('console', (m) => { if (process.env.DBG) console.error('console', m.text()); });
  page.on('response', (r) => { if (process.env.DBG && r.status() >= 400) console.error('resp', r.status(), r.url()); });
  page.on('pageerror', (e) => console.error('pageerror', e));
  // Sin cuenta no hay conexiones salientes (0.4.8): primero lo comprobamos, después entramos.
  await page.goto(`http://127.0.0.1:${port}/app/cliente/`);
  await page.waitForFunction(() => !document.getElementById('connect-btn').disabled);
  await page.fill('#device-id', '123 456 789');
  await page.fill('#device-pw', 'buena');
  await page.click('#connect-btn');
  await page.waitForSelector('#toast >> text=Iniciá sesión');
  check(!log.includes('connect-by-id'), 'sin sesión no intenta conectar y pide iniciar sesión');
  await page.context().addCookies([{ name: 'prueba_sesion', value: '1', url: `http://127.0.0.1:${port}` }]);
  await page.goto(`http://127.0.0.1:${port}/app/cliente/#inicio`);
  await page.reload(); // cambiar solo el # no recarga la página
  await page.waitForSelector('#rail:not([hidden])');
  await page.waitForSelector('#connect-form #device-id');
  await page.waitForFunction(() => !document.getElementById('connect-btn').disabled);
  check(true, 'la PWA carga el núcleo WASM');

  await page.fill('#device-id', '123 456 789');
  await page.fill('#device-pw', 'mala');
  await page.click('#connect-btn');
  await page.waitForSelector('.toast.bad.show');
  check(await page.isVisible('#home'), 'contraseña incorrecta: queda en el inicio con aviso');

  await page.fill('#device-pw', 'buena');
  await page.click('#connect-btn');
  await waitLog('HANDSHAKE ok');
  check(log.includes('"connection_id":"123456789"'), 'manda el ID sin espacios a connect-by-id');
  await page.waitForSelector('#wait', { state: 'hidden' });
  const px = await page.evaluate(() => {
    const c = document.getElementById('screen');
    const ctx = c.getContext('2d');
    return { w: c.width, h: c.height, bg: [...ctx.getImageData(5, 5, 1, 1).data], tile: [...ctx.getImageData(c.width - 1, 100, 1, 1).data] };
  });
  check(px.w === 320 && px.h === 200, `canvas del tamaño del cuadro (${px.w}x${px.h})`);
  check(Math.abs(px.bg[0] - 0x25) < 3 && Math.abs(px.bg[1] - 0x63) < 3 && Math.abs(px.bg[2] - 0xeb) < 3, `tile LZ4 BGRA pintada con colores correctos (${px.bg})`);
  check(await page.isVisible('#monitor'), 'muestra selector de monitor con 2 pantallas');
  await page.waitForFunction(() => {
    // El tablero JPEG se mueve: algún píxel de la fila 100 deja de ser azul.
    const c = document.getElementById('screen');
    const d = c.getContext('2d').getImageData(0, 100, c.width, 1).data;
    for (let i = 0; i < d.length; i += 4) if (d[i] > 150) return true;
    return false;
  });
  check(true, 'tile JPEG decodificada por el navegador');

  const box = await page.locator('#screen').boundingBox();
  await page.mouse.click(box.x + box.width / 2, box.y + box.height / 4, { button: 'right' });
  await waitLog('MouseButton { button: Right, pressed: false }');
  const move = /MouseMoveNorm \{ x: ([\d.]+), y: ([\d.]+) \}/.exec(log);
  check(move && Math.abs(Number(move[1]) - 0.5) < 0.02 && Math.abs(Number(move[2]) - 0.25) < 0.02, `clic derecho en la posición normalizada (${move && move.slice(1)})`);

  await page.keyboard.type('hola ñ@');
  await waitLog("UnicodeChar { ch: '@' }");
  const typed = ['h', 'o', 'l', 'a', 'ñ'].every((c) => log.includes(`UnicodeChar { ch: '${c}' }`));
  check(typed, typed ? 'el texto llega como caracteres Unicode (incluida la ñ)' : 'texto incompleto:\n' + log);
  await page.keyboard.press('Control+c');
  await waitLog('Key { vk: 17, pressed: false }');
  check(log.includes('Key { vk: 17, pressed: true }') && log.includes('Key { vk: 17, pressed: false }'), 'Ctrl+C llega como teclas con Ctrl');
  await page.keyboard.press('ArrowLeft');
  await waitLog('Key { vk: 37, pressed: false }');
  check(true, 'flecha izquierda como VK_LEFT');
  await page.mouse.wheel(0, 120);
  await waitLog('MouseWheel { delta_y: -120 }');
  check(true, 'rueda hacia abajo = delta negativo (como Windows)');

  await page.click('#btn-cad');
  await waitLog('SpecialKey { combo: "Ctrl+Alt+Del" }');
  check(true, 'botón Ctrl+Alt+Supr');
  await page.selectOption('#monitor', '1');
  await waitLog('SelectMonitor { index: 1 }');
  check(true, 'cambio de monitor');

  await page.click('#btn-close');
  await waitLog('TERMINATE');
  check(await page.isVisible('#home'), 'desconectar avisa al equipo y vuelve al inicio');

  // --- Dispositivos: el árbol del escritorio con la cuenta (carpetas, menú, mover, editar).
  const ctx = page.context();
  await ctx.addCookies([{ name: 'prueba_sesion', value: '1', url: `http://127.0.0.1:${port}` }]);
  const csp = [];
  page.on('console', (m) => { if (/Content Security Policy/i.test(m.text())) csp.push(m.text()); });
  await page.setViewportSize({ width: 1360, height: 800 });
  await page.goto(`http://127.0.0.1:${port}/app/cliente/`);
  await page.waitForSelector('.trow.dev');
  const folders = await page.locator('.trow.folder strong').allTextContents();
  check(folders.join('|') === 'Todos los grupos|Mis Dispositivos|Clientes|General|Soporte externo', `carpetas como en el escritorio (${folders.join(', ')})`);
  check((await page.locator('.trow.dev').count()) === 5 && (await page.textContent('#me')).includes('Tecnico'), 'con sesión muestra los 5 equipos y el usuario');
  check(await page.isVisible('.trow.folder[data-folder="g3"] .cloud'), 'el grupo compartido lleva la nube');
  check(await page.isVisible('#rail .rail-btn.on[data-page="dispositivos"]') && (await page.textContent('#page-title')) === 'Dispositivos', 'riel del escritorio con Dispositivos como pantalla principal');
  check(await page.isVisible('#rail-admin a[href="/admin/users"]'), 'un administrador ve la administración al final del riel');
  await page.click('#rail-avatar');
  check(await page.isVisible('#account-menu >> text=Cerrar sesión'), 'el avatar abre el menú de la cuenta');
  await page.keyboard.press('Escape');
  check(await page.isHidden('#account-menu'), 'Esc cierra el menú de la cuenta');
  const row = (name) => page.locator('.trow.dev', { hasText: name });
  check((await row('mac-diseño').locator('.tchip').textContent()).includes('QuickSupport') && (await row('nas').locator('.tchip').textContent()).includes('Agente Linux'), 'chips de tipo AgentDesk / QuickSupport / Agente Linux');
  check((await row('mac-diseño').locator('.badge').textContent()).includes('Inactivo · 15 min') && (await row('Apagado').locator('.badge').textContent()).startsWith('Hace'), 'estado: En línea / Inactivo · N min / Hace N h');
  check(await row('mac-diseño').locator('use[href="#i-os-macos"]').count() === 1 && await row('contable').locator('use[href="#i-os-windows"]').count() === 1, 'íconos por sistema operativo');
  check(await row('contable').locator('.ver.old').count() === 1, 'versión vieja marcada en naranja');
  await page.fill('#device-filter', 'nas');
  check((await page.locator('.trow.dev').count()) === 1, 'el buscador filtra el árbol');
  await page.fill('#device-filter', '');

  const menuItem = (label) => page.locator('.menu-item', { hasText: label }).last();
  const mut = async (text) => { await waitLog(text); check(true, `el servidor recibe ${text.slice(4)}`); };
  await row('Servidor de prueba').click({ button: 'right' });
  check(await page.isVisible('.menu-header >> text=Servidor de prueba'), 'clic derecho abre el menú del equipo');
  await menuItem('Mover a').hover();
  await menuItem('Clientes').click();
  await mut('MUT PATCH devices/0b6f3f2a-6d2b-4b8e-9a51-6f7c2d0e9a12/group {"group_id":"g2"}');
  await page.waitForFunction(() => document.querySelector('.trow.dev[data-id$="9a12"]').dataset.folder === 'g2');
  check(true, 'Mover a → Clientes lo pasa a esa carpeta');

  await row('contable').dragTo(page.locator('.trow.folder[data-folder="g1"]'));
  await mut('MUT PATCH devices/0b6f3f2a-6d2b-4b8e-9a51-6f7c2d0e9a15/group {"group_id":"g1"}');
  check(true, 'arrastrar un equipo a una carpeta lo mueve');

  await row('nas').click({ button: 'right' });
  await menuItem('Color e icono').hover();
  await page.click('.look [data-c="#EF4444"]');
  await mut('MUT PATCH devices/0b6f3f2a-6d2b-4b8e-9a51-6f7c2d0e9a16/appearance {"icon_kind":"desktop","accent_color":"#EF4444"}');
  await page.waitForFunction(() => document.querySelector('.trow.dev[data-id$="9a16"] .os').style.getPropertyValue('--c') === '#EF4444');
  check(true, 'el color elegido se ve en el ícono del equipo');

  await row('contable').click({ button: 'right' });
  await menuItem('Editar').click();
  await page.fill('#form-dialog [name=alias]', 'Contaduría');
  await page.fill('#form-dialog [name=client_company]', 'Estudio Pérez');
  await page.click('#form-ok');
  await mut('MUT POST address-book');
  await page.waitForSelector('.trow.dev >> text=Contaduría');
  check(true, 'Editar guarda nombre y empresa en la libreta');

  await row('mac-diseño').click({ button: 'right' });
  await menuItem('Agregar a favoritos').click();
  await waitLog('"is_favorite":true');
  await page.waitForSelector('.trow.dev:has-text("mac-diseño") .fav');
  check(true, 'favoritos con estrella');

  // Agregar equipo. Un ID que ya está en la lista lo dice debajo del ID y no deja agregarlo.
  const dupCode = await page.evaluate(async () => (await (await fetch('/api/v1/devices')).json()).find((d) => d.id.endsWith('9a12')).public_code);
  const openAdd = async () => {
    await page.click('.trow.folder[data-folder="g1"]', { button: 'right' });
    await menuItem('Agregar equipo').click();
    await page.waitForSelector('#add-dialog[open]');
  };
  const status = (text) => page.waitForSelector(`#add-status >> text=${text}`);
  const height = () => page.evaluate(() => document.querySelector('#add-dialog').offsetHeight);
  const shot = async (name) => { if (process.env.SHOTS) await page.screenshot({ path: `${process.env.SHOTS}/${name}.png` }); };
  await openAdd();
  const h0 = await height();
  check((await page.textContent('#add-group-name')) === 'General', 'el grupo viene elegido según la carpeta');
  check(await page.isDisabled('#add-ok') && await page.isDisabled('#add-connect'), 'sin ID no se puede agregar');
  await page.fill('#add-id', dupCode.replace(/\s/g, ''));
  await status('Ya está en «Clientes» como «Servidor de prueba».');
  check(await page.isDisabled('#add-ok') && (await height()) === h0, 'ID ya agendado: dice dónde está, no lo deja agregar y el formulario no cambia de tamaño');
  check(!log.includes('LOOKUP'), 'lo que ya está en la lista no se le pregunta al servidor');
  await page.click('#add-status .link');
  await page.waitForSelector('.trow.dev.sel[data-id$="9a12"]');
  check(await page.isHidden('#add-dialog'), 'Ver equipo cierra el formulario y lo deja seleccionado');

  // Muestra qué equipo es; un ID que no existe no se puede agregar.
  await openAdd();
  await page.fill('#add-id', '999 999 999');
  await status('No encontramos ese ID');
  check(await page.isDisabled('#add-ok') && (await height()) === h0, 'ID inexistente: avisa antes de agregar');
  await page.fill('#add-id', '101 202 303');
  await status('Windows 11 · en línea');
  check((await page.textContent('#add-status b')) === 'PC-CONTADURIA' && (await page.getAttribute('#add-name', 'placeholder')) === 'PC-CONTADURIA', 'el ID completo muestra nombre, sistema y estado');
  check((await page.textContent('#add-help')).startsWith('Solo tiene la aleatoria') && (await height()) === h0, 'la ayuda de la aleatoria aparece solo cuando hace falta');
  await shot('agregar');

  // Grupo: buscar, crear, y Esc cierra primero la lista.
  await page.click('#add-group');
  const rows = await page.locator('#add-rows .cut').allTextContents();
  check(rows.join() === 'Mis Dispositivos,Clientes,General', `se puede elegir el grupo, sin los de solo lectura (${rows})`);
  await shot('grupos');
  check((await height()) === h0, 'la lista flota sin agrandar el formulario');
  await page.keyboard.press('Escape');
  check(await page.isHidden('#add-list') && await page.isVisible('#add-dialog'), 'Esc cierra la lista y deja el formulario');
  await page.click('#add-group');
  await page.fill('#add-query', 'Obra norte');
  check((await page.textContent('#add-new')) === 'Crear «Obra norte»', 'ofrece crear el grupo escrito');
  await page.keyboard.press('Enter');
  await waitLog('MUT POST groups {"name":"Obra norte"');
  await page.waitForFunction(() => document.getElementById('add-group-name').textContent === 'Obra norte');
  check(!log.includes('MUT POST devices/assign'), 'el grupo nuevo queda elegido y Enter en el buscador no agrega el equipo');
  await page.click('#add-group');
  await page.fill('#add-query', 'client');
  await page.keyboard.press('Enter');
  check((await page.textContent('#add-group-name')) === 'Clientes', 'buscar y Enter elige el primero');

  // Enter agrega. Si la contraseña no sirve se vuelve a pedir, sin perder el equipo.
  await page.fill('#add-pw', 'mala');
  await page.keyboard.press('Enter');
  await mut('MUT POST devices/assign');
  check(/MUT POST devices\/assign .*"group_id":"g2"/.test(log), 'el equipo va al grupo elegido');
  await page.waitForSelector('#form-dialog[open] >> text=Falta la contraseña: no es la contraseña del equipo');
  await shot('reintento');
  check((await page.inputValue('#form-dialog [name=password]')) === '' && (await page.inputValue('#add-pw')) === '', 'contraseña que no sirve: la vuelve a pedir y dice por qué');
  await page.fill('#form-dialog [name=password]', 'buena-fija');
  await page.click('#form-ok');
  await waitLog('SAVED /api/v1/devices/0b6f3f2a-6d2b-4b8e-9a51-6f7c2d0e9a17/saved-password {"password":"buena-fija","fix":true}');
  check(log.split('MUT POST devices/assign').length === 2, 'Agregar equipo guarda la contraseña y lo agrega una sola vez');
  await page.waitForSelector('.trow.dev[data-id$="9a17"]');
  await page.waitForSelector('#form-dialog', { state: 'hidden' });

  // En el celular, con un servidor anterior (sin la búsqueda): se agrega igual y se conecta.
  await page.setViewportSize({ width: 360, height: 700 });
  await openAdd();
  await page.fill('#add-id', '404404404');
  await waitLog('LOOKUP connection_id=404404404');
  await page.waitForFunction(() => document.getElementById('add-status').textContent === '');
  check(await page.isEnabled('#add-ok'), 'con un servidor anterior no muestra el equipo pero deja agregarlo');
  const fits = await page.evaluate(() => {
    const out = [...document.querySelectorAll('#add-dialog button, #add-dialog input')].filter((e) => e.offsetParent && (e.getBoundingClientRect().right > innerWidth || e.scrollWidth > e.clientWidth + 1));
    const tops = new Set([...document.querySelectorAll('.add-foot .btn')].map((e) => e.offsetTop));
    return out.length === 0 && tops.size === 1 && Math.round(document.querySelector('#add-dialog').getBoundingClientRect().bottom) === innerHeight;
  });
  check(fits, 'en el celular entra entero, pegado abajo y con los tres botones en una línea');
  await shot('celular');
  await page.click('#add-group');
  check(await page.evaluate(() => { const r = document.getElementById('add-list').getBoundingClientRect(); return r.top >= 0 && r.bottom <= innerHeight; }), 'la lista de grupos entra en la pantalla del celular');
  await shot('celular-grupos');
  await page.keyboard.press('Escape');
  const [addedWin] = await Promise.all([page.waitForEvent('popup'), page.click('#add-connect')]);
  check(new URL(addedWin.url()).searchParams.get('device').endsWith('9a18'), 'Agregar y conectar abre la sesión del equipo nuevo');
  await addedWin.close();
  await page.setViewportSize({ width: 1360, height: 800 });

  // Editar: la contraseña va aparte, nunca en la libreta.
  await page.click('.trow.dev[data-id$="9a17"]', { button: 'right' });
  await menuItem('Editar').click();
  await page.fill('#form-dialog [name=password]', 'otra-fija');
  if (process.env.SHOTS) await page.screenshot({ path: `${process.env.SHOTS}/editar.png` });
  await page.click('#form-ok');
  await waitLog('"password":"otra-fija","fix":true');
  check(!/MUT [^\n]*otra-fija/.test(log), 'Editar guarda la contraseña sin mandarla a la libreta');

  // Un grupo con equipos no se puede eliminar: avisa y no manda el pedido.
  await page.click('.trow.folder[data-folder="g2"]', { button: 'right' });
  await menuItem('Eliminar grupo').click();
  await page.waitForSelector('#confirm-dialog[open]');
  const fullText = await page.textContent('#confirm-dialog');
  check(fullText.includes('No se puede eliminar «Clientes»') && !(await page.isVisible('#confirm-cancel')), 'grupo con equipos: avisa que no se puede eliminar');
  await page.click('#confirm-ok');
  check(await page.isVisible('.trow.folder[data-folder="g2"]'), 'el grupo con equipos sigue en el árbol');

  await page.click('#dv-new-group');
  await page.fill('#form-dialog [name=name]', 'Sucursal');
  await page.click('#form-ok');
  await mut('MUT POST groups');
  await page.waitForSelector('.trow.folder >> text=Sucursal');
  await page.click('.trow.folder:has-text("Sucursal")', { button: 'right' });
  await menuItem('Renombrar').click();
  await page.fill('#form-dialog [name=name]', 'Sucursal Norte');
  await page.click('#form-ok');
  await mut('MUT PATCH groups/g1');
  await page.click('.trow.folder:has-text("Sucursal Norte")', { button: 'right' });
  await menuItem('Color').hover();
  await page.click('.look [data-c="#2BC46A"]');
  check(await page.evaluate(() => [...document.querySelectorAll('.trow.folder')].find((r) => r.textContent.includes('Sucursal Norte')).querySelector('.ficon').style.getPropertyValue('--c')) === '#2BC46A', 'color de carpeta');
  await page.click('.trow.folder:has-text("Sucursal Norte")', { button: 'right' });
  await menuItem('Compartir grupo').click();
  await page.fill('#share-email', 'ana@prueba');
  await page.click('#share-perm [data-perm=full_control]');
  await page.click('#share-add');
  await waitLog('"user_email":"ana@prueba","permission":"full_control"');
  await page.waitForSelector('#share-list li >> text=ana@prueba');
  check(await page.inputValue('#share-list li select') === 'full_control', 'Compartir grupo con Control total queda en Control total');
  await page.selectOption('#share-list li select', 'read_write');
  await waitLog('"user_email":"ana@prueba","permission":"read_write"');
  await page.click('#share-list [data-unshare]');
  await waitLog('MUT DELETE groups/g1');
  await page.waitForSelector('#share-empty:not([hidden])');
  check(true, 'cambiar el permiso y dejar de compartir desde el mismo diálogo');
  await page.click('#share-dialog button[value=close]');
  await page.click('.trow.folder:has-text("Sucursal Norte")', { button: 'right' });
  await menuItem('Eliminar grupo').click();
  check(await page.isVisible('#confirm-cancel'), 'eliminar un grupo vacío pide confirmación');
  await page.click('#confirm-ok');
  await mut('MUT DELETE groups/g1');
  await page.waitForSelector('.trow.folder >> text=Sucursal Norte', { state: 'detached' });
  check(true, 'crear, renombrar y eliminar grupos desde el árbol');

  await row('nas').click({ button: 'right' });
  await menuItem('Mostrar detalles').click();
  check(await page.isVisible('#drawer') && (await page.textContent('#drawer')).includes('Debian 12'), 'Mostrar detalles abre el panel lateral');
  await page.click('#drawer-close');

  await page.click('#dv-connect-id');
  check(await page.isVisible('#connect-dialog[open] #device-id'), 'Conectar por ID se abre en un diálogo');
  await page.click('#connect-dialog [data-close]');

  const [sshWin] = await Promise.all([page.waitForEvent('popup'), (async () => {
    await row('nas').click({ button: 'right' });
    await menuItem('Terminal SSH').click();
  })()]);
  check(new URL(sshWin.url()).searchParams.get('ssh') === '1', 'un servidor Linux abre la terminal SSH, no la pantalla');
  await sshWin.waitForSelector('#ssh-dialog[open]');
  await sshWin.close();

  const [viewOnly] = await Promise.all([page.waitForEvent('popup'), (async () => {
    await row('Servidor de prueba').click({ button: 'right' });
    await menuItem('Conectar').hover();
    await menuItem('Solo ver').click();
  })()]);
  check(new URL(viewOnly.url()).searchParams.get('view') === '1', 'Conectar ▸ Solo ver abre la ventana en modo solo ver');
  await viewOnly.waitForSelector('#pw-dialog[open]');
  await viewOnly.close();
  await page.waitForSelector('.trow.folder[data-folder="recent"]');
  check(true, 'los equipos abiertos aparecen en Recientes');

  await page.click('.rail-btn[data-page="inicio"]');
  await page.waitForSelector('#recent-list >> text=Servidor de prueba');
  check(await page.isVisible('#connect-form') && (await page.textContent('#recent-list')).includes('Servidor de prueba') && (await page.textContent('#k-total')) === '7', 'Inicio: conectar por ID, recientes y totales');
  const [cf, ini] = [await page.locator('#connect-form').boundingBox(), await page.locator('#inicio').boundingBox()];
  check(Math.abs(cf.y - ini.y) < 4 && cf.x < ini.x, 'Inicio: conectar a la izquierda y resumen a la derecha, alineados arriba');
  check(await page.isVisible('#btn-web') && (await page.getAttribute('#btn-web', 'href')) === '/' && (await page.getAttribute('.rail-logo', 'href')) === '/', 'barra superior y logo del riel vuelven al sitio web');
  await page.click('.rail-btn[data-page="dispositivos"]');
  await page.waitForSelector('#inicio', { state: 'hidden' });
  check(await page.isVisible('#devices') && !(await page.isVisible('#connect-form')), 'volver a Dispositivos desde el riel');

  const tech = await browser.newContext({ viewport: { width: 1200, height: 760 } });
  await tech.addCookies([{ name: 'prueba_sesion', value: '2', url: `http://127.0.0.1:${port}` }]);
  const tpage = await tech.newPage();
  await tpage.goto(`http://127.0.0.1:${port}/app/cliente/`);
  await tpage.waitForSelector('.trow.dev');
  check(await tpage.isVisible('#rail .rail-btn[data-page="soporte"]') && !(await tpage.isVisible('#rail-admin')), 'un técnico ve el mismo riel sin la administración');
  await tech.close();

  check(csp.length === 0, csp.length ? 'violaciones de CSP: ' + csp.join('\n') : 'sin violaciones de la CSP');
  const [popup] = await Promise.all([page.waitForEvent('popup'), row('Servidor de prueba').first().locator('[data-connect]').click()]);
  await popup.waitForSelector('#pw-dialog[open]');
  check(new URL(popup.url()).searchParams.get('device') === '0b6f3f2a-6d2b-4b8e-9a51-6f7c2d0e9a12', 'Conectar abre una ventana emergente para ese equipo');
  check((await popup.title()).startsWith('Servidor de prueba'), 'la ventana lleva el nombre del equipo');
  await popup.fill('#pw-input', 'mala');
  await popup.click('#pw-dialog button[value=ok]');
  await popup.waitForFunction(() => document.getElementById('pw-title').textContent.includes('incorrecta') && document.getElementById('pw-dialog').open);
  check(true, 'contraseña incorrecta: vuelve a pedirla');
  log = log.replace('HANDSHAKE ok', 'handshake-1');
  await popup.fill('#pw-input', 'buena');
  await popup.click('#pw-dialog button[value=ok]');
  await waitLog('HANDSHAKE ok');
  await waitLog('/saved-password {"password":"buena","reconnect_token":null,"fix":true}');
  check(true, 'conecta con la cuenta y guarda la contraseña en la cuenta');
  await popup.waitForSelector('#wait', { state: 'hidden' });
  await popup.waitForSelector('#dock.hide', { timeout: 6000 });
  check(true, 'la barra flotante se esconde sola');
  await popup.mouse.move(400, 20);
  await popup.waitForSelector('#dock:not(.hide)');
  check(true, 'y vuelve al acercar el mouse arriba');
  await popup.click('#btn-close');
  await popup.waitForSelector('#status-actions:not([hidden])');
  check((await popup.textContent('#status-title')).includes('terminada'), 'al desconectar la ventana muestra Reconectar/Cerrar');
  console.log('\nTodo OK');
} catch (e) {
  console.error('FALLÓ:', e.message);
  process.exitCode = 1;
} finally {
  if (browser) await browser.close();
  host.kill();
}
