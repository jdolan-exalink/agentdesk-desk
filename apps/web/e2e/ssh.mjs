// Prueba de la terminal SSH del cliente web: Chrome real -> fake_host (hace de relay y de
// agente Linux) -> un sshd de prueba. El cliente SSH corre en el WebAssembly del navegador.
// Uso: FAKE_SSH_ADDR=127.0.0.1:2222 SSH_USER=prueba SSH_PASS=... node apps/web/e2e/ssh.mjs <dist/web>
import { spawn } from 'node:child_process';
import { fileURLToPath } from 'node:url';
import path from 'node:path';
import { chromium } from 'playwright';

const dist = path.resolve(process.argv[2] || 'dist/web');
const core = path.join(path.dirname(fileURLToPath(import.meta.url)), '..', 'core');
const port = 8000 + Math.floor(Math.random() * 900);
const user = process.env.SSH_USER || 'prueba';
const pass = process.env.SSH_PASS;
if (!pass) { console.error('Falta SSH_PASS (y un sshd en FAKE_SSH_ADDR).'); process.exit(2); }
const host = spawn('cargo', ['run', '-q', '--example', 'fake_host', '--', dist, String(port)], { cwd: core });
let log = '';
host.stdout.on('data', (d) => { log += d; });
host.stderr.on('data', (d) => process.stderr.write(d));
const check = (ok, msg) => { if (!ok) throw new Error(msg); console.log('✓', msg); };
const NAS = '0b6f3f2a-6d2b-4b8e-9a51-6f7c2d0e9a16';

let browser;
try {
  while (!log.includes('LISTO')) await new Promise((r) => setTimeout(r, 100));
  browser = await chromium.launch({ executablePath: process.env.CHROME || '/usr/bin/google-chrome', args: ['--no-sandbox'] });
  const ctx = await browser.newContext({ viewport: { width: 1100, height: 700 } });
  await ctx.addCookies([{ name: 'prueba_sesion', value: '1', url: `http://127.0.0.1:${port}` }]);
  const page = await ctx.newPage();
  page.on('pageerror', (e) => console.error('pageerror', e));

  // Desde Dispositivos: el agente Linux abre la ventana de terminal (no la de pantalla).
  await page.goto(`http://127.0.0.1:${port}/app/cliente/`);
  await page.waitForSelector('.trow.dev');
  const [win] = await Promise.all([page.waitForEvent('popup'), (async () => {
    await page.locator('.trow.dev', { hasText: 'nas' }).click({ button: 'right' });
    await page.locator('.menu-item', { hasText: 'Terminal SSH' }).last().click();
  })()]);
  check(new URL(win.url()).searchParams.get('ssh') === '1', 'un servidor Linux abre la ventana de terminal SSH');
  await win.waitForSelector('#ssh-dialog[open]');
  await win.fill('#ssh-user', user);
  await win.fill('#ssh-pass', 'mala');
  await win.click('#ssh-dialog button[value=ok]');
  await win.waitForSelector('#ssh-dialog[open] #ssh-note:not([hidden])', { timeout: 30000 });
  check((await win.textContent('#ssh-note')).includes('incorrectos'), 'contraseña SSH incorrecta: vuelve a pedirla');
  await win.fill('#ssh-pass', pass);
  await win.click('#ssh-dialog button[value=ok]');
  await win.waitForFunction(() => document.getElementById('term-state').textContent === 'Conectado', null, { timeout: 30000 });
  await win.keyboard.type('echo HOLA-$((40+2))\n');
  await win.waitForFunction(() => {
    const b = window.agentdeskTerm.buffer.active;
    let t = '';
    for (let i = 0; i < b.length; i++) t += b.getLine(i).translateToString(true) + '\n';
    return t.includes('HOLA-42');
  }, null, { timeout: 15000 });
  check(true, 'la terminal ejecuta comandos en el servidor');
  check(log.includes(`MUT PUT devices/${NAS}/ssh-credentials {"username":"${user}"`), 'guarda usuario y contraseña en la cuenta');
  const fp = await win.evaluate(() => JSON.parse(localStorage.getItem('agentdesk.ssh.hostkeys') || '{}'));
  check(String(Object.values(fp)[0] || '').startsWith('SHA256:'), 'recuerda la huella del servidor');
  await win.click('#term-close');

  // Segunda vez: entra directo con lo guardado en la cuenta.
  const again = await ctx.newPage();
  await again.goto(`http://127.0.0.1:${port}/app/cliente/?device=${NAS}&name=nas&ssh=1`);
  await again.waitForFunction(() => document.getElementById('term-state').textContent === 'Conectado', null, { timeout: 30000 });
  check(!(await again.isVisible('#ssh-dialog[open]')), 'con la contraseña guardada entra sin preguntar');

  // Huella cambiada: no entra y avisa.
  await again.evaluate((id) => localStorage.setItem('agentdesk.ssh.hostkeys', JSON.stringify({ [id]: 'SHA256:otra' })), NAS);
  const third = await ctx.newPage();
  await third.goto(`http://127.0.0.1:${port}/app/cliente/?device=${NAS}&name=nas&ssh=1`);
  await third.waitForSelector('#status:not([hidden]) >> text=huella del servidor cambió', { timeout: 30000 });
  check(true, 'si la huella del servidor cambia, no entra y avisa');
  console.log('Todo OK');
} catch (e) {
  console.error('FALLÓ:', e.message);
  process.exitCode = 1;
} finally {
  if (browser) await browser.close();
  host.kill();
}
