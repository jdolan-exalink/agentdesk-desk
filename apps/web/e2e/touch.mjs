// Prueba del visor en un celular (Chrome con pantalla táctil emulada) contra fake_host:
// teclado, escritura, gestos, barra, aviso de equipo bloqueado y entrar a Windows con lo guardado.
// Uso: node apps/web/e2e/touch.mjs <dist/web>   (necesita playwright y Chrome)
// El teclado del sistema no se puede emular: se simula achicando `visualViewport`.
import { spawn } from 'node:child_process';
import { fileURLToPath } from 'node:url';
import path from 'node:path';
import { chromium, devices } from 'playwright';

const dist = path.resolve(process.argv[2] || 'dist/web');
const core = path.join(path.dirname(fileURLToPath(import.meta.url)), '..', 'core');
const DEVICE = '0b6f3f2a-6d2b-4b8e-9a51-6f7c2d0e9a12';
const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
const check = (ok, msg) => { if (!ok) throw new Error(msg); console.log('✓', msg); };
const until = async (fn, msg, ms = 8000) => {
  const end = Date.now() + ms;
  while (!(await fn())) { if (Date.now() > end) throw new Error('no pasó: ' + msg); await sleep(40); }
};

async function scenario(browser, port, env, run) {
  const host = spawn('cargo', ['run', '-q', '--example', 'fake_host', '--', dist, String(port)], { cwd: core, env: { ...process.env, ...env } });
  let log = '';
  host.stdout.on('data', (d) => { log += d; });
  host.stderr.on('data', (d) => process.stderr.write(d));
  try {
    await until(() => log.includes('LISTO'), 'equipo de prueba listo', 120000);
    const ctx = await browser.newContext({ ...devices['Pixel 7'] });
    const base = `http://127.0.0.1:${port}`;
    await ctx.addCookies([{ name: 'prueba_sesion', value: '1', url: base }]);
    const page = await ctx.newPage();
    const errors = [];
    page.on('pageerror', (e) => errors.push(e.message));
    page.on('console', (m) => { if (/Content Security Policy/i.test(m.text())) errors.push(m.text()); });
    await page.addInitScript(() => {
      // Teclado del sistema simulado: `kb(alto)` achica visualViewport como Android e iOS.
      const vv = window.visualViewport;
      let kb = 0;
      const full = () => window.innerHeight;
      Object.defineProperty(vv, 'height', { get: () => full() - kb });
      window.kb = (h) => { kb = h; vv.dispatchEvent(new Event('resize')); };
      window.clipReads = 0;
      navigator.clipboard.readText = async () => { window.clipReads++; return ''; };
    });
    await page.goto(`${base}/app/cliente/?device=${DEVICE}&name=PC-Recepcion`);
    await page.waitForSelector('#pw-dialog[open]');
    await page.fill('#pw-input', 'buena');
    await page.keyboard.press('Enter');
    await page.waitForFunction(() => window.agentdeskSession && window.agentdeskSession.hasImage, null, { timeout: 15000 });
    check(true, 'Enter en la contraseña conecta');
    const cdp = await ctx.newCDPSession(page);
    const touch = (type, pts) => cdp.send('Input.dispatchTouchEvent', { type, touchPoints: pts.map(([x, y], id) => ({ x, y, id })) });
    const since = () => { const n = log.length; return () => log.slice(n).split('\n').filter((l) => l.startsWith('INPUT ')).map((l) => l.slice(6)); };
    await run({ page, cdp, touch, since, log: () => log });
    check(errors.length === 0, `sin errores de página ni de CSP ${errors.join(' | ')}`);
    await ctx.close();
  } finally { host.kill(); }
}

/** Lo que quedaría escrito en el equipo con esas entradas. */
function typed(lines) {
  let out = '';
  for (const l of lines) {
    const ch = /UnicodeChar \{ ch: '(.*)' \}/u.exec(l);
    if (ch) out += ch[1];
    else if (l === 'Key { vk: 8, pressed: true }') out = [...out].slice(0, -1).join('');
    else if (l === 'Key { vk: 13, pressed: true }') out += '⏎';
  }
  return out;
}

const active = (page) => page.evaluate(() => document.activeElement.id);
const box = (page, sel) => page.locator(sel).evaluate((e) => { const r = e.getBoundingClientRect(); return { x: r.x, y: r.y, w: r.width, h: r.height, r: r.right, b: r.bottom }; });

async function keyboard({ page, cdp, since }) {
  check((await active(page)) !== 'ime', 'al conectar no se abre el teclado solo');
  for (const id of ['#btn-kb', '#btn-mode', '#btn-zoom', '#btn-more', '#btn-close']) {
    const b = await box(page, id);
    if (!(b.w >= 40 && b.h >= 40 && b.x >= 0 && b.r <= 412 && b.b <= 839)) throw new Error(`${id} fuera de la pantalla o chico: ${JSON.stringify(b)}`);
  }
  check(true, 'los botones de la barra entran en la pantalla y miden 40 px o más (Desconectar incluido)');
  await page.locator('#btn-kb').tap();
  check((await active(page)) === 'ime', 'el botón de teclado lo abre');
  await page.evaluate(() => window.kb(330));
  await until(async () => (await box(page, '#keybar')).b <= 510, 'fila de teclas arriba del teclado');
  const img = await box(page, '#stage'), bar = await box(page, '#keybar');
  check(img.b <= bar.y + 1 && bar.b <= 510 && img.h > 300, 'la imagen y las teclas quedan arriba del teclado');
  const stage = await box(page, '#stage');
  await page.touchscreen.tap(stage.w / 2, stage.y + 6);
  await page.touchscreen.tap(stage.w / 2, stage.b - 6);
  await page.touchscreen.tap(stage.w / 2, stage.y + stage.h / 2);
  await sleep(100);
  check((await active(page)) === 'ime', 'tocar la imagen o las franjas negras no cierra el teclado');
  check((await page.evaluate(() => window.clipReads)) === 0, 'abrir el teclado no pide el portapapeles');

  // Escritura con composición, como Gboard.
  let got = since();
  const compose = async (s) => { await cdp.send('Input.imeSetComposition', { text: s, selectionStart: s.length, selectionEnd: s.length }); await sleep(30); };
  for (const s of ['h', 'ho', 'hol']) await compose(s);
  await until(() => typed(got()) === 'hol', 'letras al instante');
  check(true, 'cada letra llega al instante, sin esperar el fin de la palabra');
  await compose('ho');
  await until(() => typed(got()) === 'ho', 'borrar a mitad de palabra');
  await compose('hola');
  await cdp.send('Input.insertText', { text: 'Hola' });
  await until(() => typed(got()) === 'Hola', 'corrección del teclado');
  check(true, 'borrar y las correcciones del teclado llegan bien');
  // Borrar de Android: sin tecla reconocible, solo cambia el texto del campo.
  got = since();
  for (let i = 0; i < 6; i++) await page.evaluate(() => document.execCommand('delete'));
  await until(() => got().filter((l) => l === 'Key { vk: 8, pressed: false }').length === 6, 'seis borrados');
  check(true, 'borrar funciona también con el campo vacío');
  got = since();
  await cdp.send('Input.dispatchKeyEvent', { type: 'keyDown', key: 'Enter', code: '', windowsVirtualKeyCode: 13, text: '\r' });
  await cdp.send('Input.dispatchKeyEvent', { type: 'keyUp', key: 'Enter', code: '', windowsVirtualKeyCode: 13 });
  await until(() => got().length >= 2, 'Enter');
  check(got().join('|') === 'Key { vk: 13, pressed: true }|Key { vk: 13, pressed: false }', 'Enter llega una vez, como tecla');

  got = since();
  await page.locator('#keybar [data-mod="17"]').tap();
  await compose('c');
  await until(() => got().length >= 4, 'Ctrl+C');
  await sleep(80);
  check(got().join('|') === 'Key { vk: 17, pressed: true }|Key { vk: 67, pressed: true }|Key { vk: 67, pressed: false }|Key { vk: 17, pressed: false }', 'Ctrl de la fila + letra = Ctrl+C y se suelta solo');
  got = since();
  await page.locator('#keybar [data-vk="27"]').tap();
  await until(() => got().length >= 2, 'Esc');
  check(got()[0] === 'Key { vk: 27, pressed: true }' && (await active(page)) === 'ime', 'Esc de la fila no cierra el teclado');
  await page.locator('#keybar [data-close-kb]').tap();
  check((await active(page)) !== 'ime', 'el botón ⌨ cierra el teclado');
  await page.evaluate(() => window.kb(0));
  await page.locator('#btn-kb').tap();
  await page.evaluate(() => window.kb(330));
  await page.evaluate(() => window.kb(0));
  await until(async () => (await active(page)) !== 'ime', 'cerrar con «atrás»');
  await page.locator('#btn-kb').tap();
  check((await active(page)) === 'ime', 'después de cerrarlo con «atrás», el botón lo vuelve a abrir');
  await page.locator('#keybar [data-close-kb]').tap();
}

/** Esc después de haber aceptado antes el mismo diálogo tiene que seguir siendo «cancelar». */
async function escCancels(page) {
  return page.evaluate(async () => {
    const d = document.getElementById('confirm-dialog');
    d.showModal();
    d.close('ok');
    d.showModal();
    d.dispatchEvent(new Event('cancel', { cancelable: true }));
    d.close();
    return d.returnValue;
  });
}

async function gestures({ page, touch, since, log }) {
  const s = await box(page, '#stage');
  const cx = s.x + s.w / 2, cy = s.y + s.h / 2;
  const cursor = () => page.evaluate(() => [window.agentdeskSession.touch.cx, window.agentdeskSession.touch.cy]);
  let got = since();
  const c0 = await cursor();
  await touch('touchStart', [[cx, cy]]);
  for (let i = 1; i <= 5; i++) await touch('touchMove', [[cx + i * 10, cy]]);
  await touch('touchEnd', []);
  await until(() => got().length > 0, 'mover el puntero');
  const c1 = await cursor();
  check(got().every((l) => l.startsWith('MouseMove')) && Math.abs(c1[0] - c0[0] - 50 / 412) < 0.02, 'un dedo mueve el puntero sin hacer clic');
  await sleep(350);
  got = since();
  await page.touchscreen.tap(cx, s.y + 20);
  await until(() => got().length >= 3, 'clic');
  check(got().slice(-2).join('|') === 'MouseButton { button: Left, pressed: true }|MouseButton { button: Left, pressed: false }' && Math.abs((await cursor())[0] - c1[0]) < 0.001, 'un toque hace clic donde está el puntero');
  await sleep(350);

  got = since();
  const w0 = (await box(page, '#screen')).w;
  await touch('touchStart', [[cx - 40, cy], [cx + 40, cy]]);
  for (let i = 1; i <= 5; i++) await touch('touchMove', [[cx - 40 - i * 8, cy], [cx + 40 + i * 8, cy]]);
  await touch('touchEnd', []);
  await sleep(150);
  const w1 = (await box(page, '#screen')).w;
  check(Math.abs(w1 / w0 - 2) < 0.15 && got().length === 0, `dos dedos hacen zoom (${(w1 / w0).toFixed(2)}×) sin clics accidentales`);
  await page.locator('#btn-zoom').tap();
  check(Math.abs((await box(page, '#screen')).w - w0) < 2, 'el botón de zoom vuelve a la pantalla completa');

  got = since();
  await touch('touchStart', [[cx - 20, cy], [cx + 20, cy]]);
  await touch('touchEnd', []);
  await until(() => got().length >= 2, 'clic derecho');
  check(got().slice(-2).join('|') === 'MouseButton { button: Right, pressed: true }|MouseButton { button: Right, pressed: false }', 'toque con dos dedos = clic derecho');
  got = since();
  const three = (y) => [[cx - 40, y], [cx, y], [cx + 40, y]];
  await touch('touchStart', three(cy));
  for (let i = 1; i <= 4; i++) await touch('touchMove', three(cy - i * 15));
  await touch('touchEnd', []);
  await until(() => got().some((l) => l.includes('MouseWheel')), 'rueda');
  check(got().every((l) => l === 'MouseWheel { delta_y: -120 }'), 'tres dedos hacia arriba = rueda hacia abajo');

  // Doble toque y arrastrar: el botón queda apretado mientras se mueve.
  await sleep(350);
  got = since();
  await page.touchscreen.tap(cx, cy);
  await until(() => got().some((l) => l.includes('Left, pressed: false')), 'primer toque');
  got = since();
  await touch('touchStart', [[cx, cy]]);
  for (let i = 1; i <= 3; i++) await touch('touchMove', [[cx, cy + i * 10]]);
  await touch('touchEnd', []);
  await until(() => got().some((l) => l.includes('Left, pressed: false')), 'soltar');
  const seq = got().filter((l) => l.startsWith('MouseButton'));
  check(seq.join('|') === 'MouseButton { button: Left, pressed: true }|MouseButton { button: Left, pressed: false }' && got().indexOf(seq[1]) > got().indexOf(seq[0]) + 1, `doble toque y arrastrar = arrastrar (${got().join(' | ')})`);

  // Modo táctil: el clic va donde se toca.
  await page.locator('#btn-mode').tap();
  await sleep(350);
  const img = await box(page, '#screen');
  got = since();
  await page.touchscreen.tap(img.x + img.w * 0.25, img.y + img.h * 0.25);
  await until(() => got().some((l) => l.includes('Left, pressed: false')), 'clic táctil');
  const m = /x: ([\d.]+), y: ([\d.]+)/.exec(got()[0]);
  check(Math.abs(m[1] - 0.25) < 0.02 && Math.abs(m[2] - 0.25) < 0.02, 'modo táctil: el clic va donde tocás');

  await page.locator('#btn-more').tap();
  for (const t of ['Archivos del equipo', 'Chat', 'Calidad', 'Ctrl+Alt+Supr', 'Bloquear equipo remoto']) {
    if (!(await page.locator('.menu-item', { hasText: t }).count())) throw new Error('falta en el menú: ' + t);
  }
  const menu = await box(page, '.menu-layer .menu');
  check(menu.x >= 0 && menu.r <= 412 && menu.y >= 0 && menu.b <= 839, 'el menú ⋮ tiene el resto de las acciones y entra en la pantalla');
  await page.locator('.menu-item', { hasText: 'Pantalla 2' }).tap();
  await until(() => log().includes('SelectMonitor { index: 1 }'), 'cambiar de monitor');
  check(true, 'cambia de monitor desde el menú');
  check(await page.locator('#logon').isHidden(), 'con la sesión de Windows abierta no aparece el botón de entrar');
  check(await page.locator('#black').isHidden(), 'con imagen normal no aparece el aviso de pantalla negra');
  await page.locator('#btn-close').tap();
  await until(() => log().includes('TERMINATE'), 'desconectar');
  check(true, 'Desconectar cierra la sesión');
}

async function locked({ page, log }) {
  check((await escCancels(page)) !== 'ok', 'Esc cancela aunque antes se haya aceptado el mismo diálogo');
  await page.waitForSelector('#black:not([hidden])', { timeout: 10000 });
  const text = await page.textContent('#black');
  check(text.includes('Windows está bloqueado') && !/winlogon/i.test(await page.textContent('body')), 'equipo bloqueado: aviso claro, sin «Winlogon»');
  await page.locator('#black-wake').tap();
  await until(() => log().includes('Key { vk: 16, pressed: false }'), 'despertar');
  await page.waitForSelector('#black', { state: 'hidden', timeout: 10000 });
  check(true, '«Despertar pantalla» trae la imagen y el aviso se va solo');
}

/** Usuario de Windows guardado: FAKE_LOGON muestra SRV01\\vero bloqueado y acepta «win-buena». */
async function logon({ page, log }) {
  const shot = async (name) => { if (process.env.SHOTS) await page.screenshot({ path: path.join(process.env.SHOTS, `${name}.png`) }); };
  const tries = () => log().split('\n').filter((l) => l.startsWith('LOGON signin'));
  const button = page.locator('#logon'), toast = (t) => until(async () => (await page.textContent('#toast')).includes(t), `aviso «${t}»`);
  await page.waitForSelector('#logon:not([hidden])');
  check((await button.textContent()).includes('Guardar usuario de Windows') && tries().length === 0, 'Windows bloqueado sin nada guardado: ofrece guardar');
  await button.tap();
  check((await page.inputValue('#logon-user')) === 'SRV01\\vero', 'propone el usuario que muestra la pantalla');
  await page.fill('#logon-user', 'juan');
  await page.fill('#logon-pass', 'win-vieja');
  await shot('guardar');
  await page.locator('#logon-ok').tap();
  await page.waitForSelector('#confirm-dialog[open]');
  check(tries().join() === 'LOGON signin juan win-vieja force=false' && (await page.textContent('#confirm-text')).includes('SRV01\\vero'), 'otro usuario en pantalla: avisa antes de escribir');
  await shot('otro-usuario');
  await page.locator('#confirm-dialog button[value=cancel]').tap();
  await sleep(200);
  check(tries().length === 1, 'cancelar no intenta nada');
  await button.tap();
  await page.waitForSelector('#confirm-dialog[open]');
  await page.locator('#confirm-ok').tap();
  await until(async () => (await page.textContent('#confirm-title')).includes('Windows no abrió la sesión'), 'aviso de contraseña rechazada');
  await shot('rechazada');
  await sleep(1500);
  check(tries().length === 3 && tries()[2].endsWith('force=true'), 'contraseña rechazada: avisa y no reintenta solo');
  await page.locator('#confirm-ok').tap();
  await page.waitForSelector('#logon-dialog[open]');
  check(await page.locator('#logon-pass').evaluate((i) => i === document.activeElement), 'contraseña rechazada: «Cambiar contraseña» abre el editor');
  check((await page.inputValue('#logon-pass')) === '' && (await page.getAttribute('#logon-pass', 'placeholder')).includes('●●●●●●●● guardada'), 'la contraseña guardada no se muestra');
  await page.fill('#logon-user', 'vero');
  await page.fill('#logon-pass', 'win-lenta');
  await page.locator('#logon-ok').tap();
  await until(async () => (await button.textContent()).includes('Entrando'), 'intento en curso');
  await page.locator('#logon-edit').tap();
  await shot('cambiar');
  await page.fill('#logon-pass', 'win-buena');
  await page.locator('#logon-ok').tap();
  await toast('Guardada');
  await toast('Ya podés probar con la nueva');
  check(tries().length === 4, 'se puede corregir mientras espera a Windows, sin intentar de nuevo solo');
  await shot('boton');
  await button.tap();
  await toast('Sesión de Windows iniciada');
  check(tries().length === 5 && await button.isHidden(), 'entra y el botón desaparece');
  await page.locator('#btn-more').tap();
  await page.locator('.menu-item', { hasText: 'Usuario de Windows guardado' }).tap();
  await page.locator('#logon-forget').tap();
  await toast('borrados');
  check(!(await page.content()).includes('win-buena'), 'se puede borrar y la contraseña no queda en la página');
}

/** «Entrar solo al conectar»: entra al llegar, una vez por conexión, y se pausa si Windows no abre. */
async function alone({ page, log }) {
  const count = (t) => log().split('\n').filter((l) => l.startsWith(t)).length;
  const toast = (t) => until(async () => (await page.textContent('#toast')).includes(t), `aviso «${t}»`);
  const connect = async () => {
    await page.reload();
    await page.waitForSelector('#pw-dialog[open]');
    await page.fill('#pw-input', 'buena');
    await page.keyboard.press('Enter');
    await page.waitForFunction(() => window.agentdeskSession && window.agentdeskSession.hasImage, null, { timeout: 15000 });
  };
  const save = async (pass, option) => {
    await page.locator('#logon-edit:visible, #logon:visible').last().tap();
    await page.fill('#logon-user', 'vero');
    if (pass) await page.fill('#logon-pass', pass);
    await page.locator('#logon-auto').setChecked(option);
    await page.locator('#logon-ok').tap();
  };
  await page.waitForSelector('#logon:not([hidden])');
  await page.locator('#logon').tap();
  check(!(await page.isChecked('#logon-auto')), 'entrar solo viene apagado');
  if (process.env.SHOTS) await page.screenshot({ path: path.join(process.env.SHOTS, 'entrar-solo.png') });
  await page.locator('#logon-dialog [data-cancel]').tap();
  await save('win-vieja', true);
  await page.waitForSelector('#confirm-dialog[open]');
  await page.locator('#confirm-dialog button[value=cancel]').tap();
  check(count('LOGON use auto=false') === 1, 'guardar y entrar cuenta como un toque');

  await connect();
  await page.waitForSelector('#confirm-dialog[open]');
  check(count('LOGON use auto=true') === 1 && (await page.textContent('#confirm-text')).includes('en pausa'), 'entra solo al conectar; si Windows no abre, avisa que queda en pausa');
  await page.locator('#confirm-dialog button[value=cancel]').tap();
  await connect();
  await toast('Entrar solo está en pausa');
  await sleep(800);
  check(count('LOGON signin') === 2 && count('LOGON rearm') === 0, 'en pausa no vuelve a probar la contraseña vieja');

  await save('win-buena', true);
  await toast('Sesión de Windows iniciada');
  await connect();
  await toast('Sesión de Windows iniciada');
  await until(() => count('LOGON rearm') === 1, 'habilitar la próxima');
  check(count('LOGON use auto=true') === 2, 'con la contraseña corregida entra solo');
  await page.evaluate(() => window.agentdeskSession.logon.onMessage('winlogon-state', JSON.stringify({ screen: 'locked', user: 'SRV01\\vero', asks_user: false, can_type: true })));
  await page.waitForSelector('#logon:not([hidden])');
  await sleep(500);
  check(count('LOGON signin') === 4, 'si se bloquea durante la sesión no vuelve a entrar solo');
}

const browser = await chromium.launch(process.env.CHROME ? { executablePath: process.env.CHROME, args: ['--no-sandbox'] } : { args: ['--no-sandbox'] });
let failed = 0;
const port = 9000 + Math.floor(Math.random() * 900);
// Escenarios independientes, en paralelo.
await Promise.all([['teclado', {}, keyboard], ['gestos', {}, gestures], ['bloqueado', { FAKE_LOCKED: '1' }, locked], ['entrar', { FAKE_LOGON: '1' }, logon], ['entrar solo', { FAKE_LOGON: '1' }, alone]].map(([name, env, run], i) =>
  scenario(browser, port + i, env, run).catch((e) => { failed++; console.error(`✗ [${name}]`, e.message); })));
await browser.close();
process.exitCode = failed ? 1 : 0;
