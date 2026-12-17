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
  page.on('pageerror', (e) => console.error('pageerror', e));
  await page.goto(`http://127.0.0.1:${port}/app/cliente/`);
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
  await waitLog('Key { vk: 67, pressed: true }');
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

  // --- Consola: ventana emergente por equipo con la cuenta y su contraseña guardada.
  const ctx = page.context();
  await ctx.addCookies([{ name: 'prueba_sesion', value: '1', url: `http://127.0.0.1:${port}` }]);
  await page.goto(`http://127.0.0.1:${port}/app/cliente/`);
  await page.waitForSelector('#device-list li');
  check((await page.locator('#device-list li').count()) === 2 && (await page.textContent('#me')).includes('Tecnico'), 'con sesión muestra "Mis equipos" y el usuario');
  await page.fill('#device-filter', 'servidor');
  check((await page.locator('#device-list li').count()) === 1, 'el buscador filtra la libreta');
  const [popup] = await Promise.all([page.waitForEvent('popup'), page.click('#device-list li button')]);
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
  await waitLog('SAVED {"password":"buena"}');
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
