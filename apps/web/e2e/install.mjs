// Prueba de la instalación en iPad y iPhone: Safari y Chrome no ofrecen instalar, así que el
// cliente explica cómo agregarlo a la pantalla de inicio. Chrome con iPad/iPhone emulados.
// Uso: node apps/web/e2e/install.mjs <dist/web>   (necesita playwright y Chrome)
import { spawn } from 'node:child_process';
import { fileURLToPath } from 'node:url';
import path from 'node:path';
import { chromium, devices } from 'playwright';

const dist = path.resolve(process.argv[2] || 'dist/web');
const core = path.join(path.dirname(fileURLToPath(import.meta.url)), '..', 'core');
const DEVICE = '0b6f3f2a-6d2b-4b8e-9a51-6f7c2d0e9a12';
const check = (ok, msg) => { if (!ok) throw new Error(msg); console.log('✓', msg); };
const port = 8000 + Math.floor(Math.random() * 900);
const base = `http://127.0.0.1:${port}`;
const host = spawn('cargo', ['run', '-q', '--example', 'fake_host', '--', dist, String(port)], { cwd: core });
let log = '';
host.stdout.on('data', (d) => { log += d; });
host.stderr.on('data', (d) => process.stderr.write(d));

const MAC_UA = 'Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/605.1.15 (KHTML, like Gecko) Version/26.0 Safari/605.1.15';
// Safari en iPad se presenta como una Mac: lo delata la pantalla táctil.
const ipad = { ...devices['iPad Pro 11'], userAgent: MAC_UA };

let browser;
async function open(device, { platform, points, standalone }) {
  const ctx = await browser.newContext({ ...device });
  await ctx.addCookies([{ name: 'prueba_sesion', value: '1', url: base }]);
  const page = await ctx.newPage();
  page.errors = [];
  page.on('pageerror', (e) => page.errors.push(e.message));
  page.on('console', (m) => { if (/Content Security Policy/i.test(m.text())) page.errors.push(m.text()); });
  await page.addInitScript((v) => {
    Object.defineProperty(navigator, 'platform', { get: () => v.platform });
    Object.defineProperty(navigator, 'maxTouchPoints', { get: () => v.points });
    Object.defineProperty(navigator, 'standalone', { get: () => v.standalone });
  }, { platform, points, standalone });
  await page.goto(`${base}/app/cliente/`);
  await page.waitForSelector('#connect-btn:not([disabled])', { state: 'attached' });
  return page;
}

try {
  while (!log.includes('LISTO')) await new Promise((r) => setTimeout(r, 100));
  browser = await chromium.launch({ executablePath: process.env.CHROME || undefined, args: ['--no-sandbox'] });

  for (const [name, device, platform] of [['iPad (Safari, dice ser Mac)', ipad, 'MacIntel'], ['iPhone', devices['iPhone 14'], 'iPhone']]) {
    const page = await open(device, { platform, points: 5, standalone: false });
    check(await page.isVisible('#btn-install'), `${name}: aparece el botón Instalar`);
    const r = await page.locator('#btn-install').evaluate((e) => { const b = e.getBoundingClientRect(); return b.left >= 0 && b.right <= innerWidth; });
    check(r, `${name}: el botón entra en la pantalla`);
    await page.click('#btn-install');
    check(await page.isVisible('#install-dialog[open]'), `${name}: muestra los pasos`);
    if (process.env.SHOTS) await page.screenshot({ path: path.join(process.env.SHOTS, `instalar-${platform}.png`) });
    await page.click('#install-dialog button');
    check(!(await page.isVisible('#install-dialog')), `${name}: se cierra`);
    check(page.errors.length === 0, `${name}: sin errores ni avisos de CSP ${page.errors.join(' | ')}`);
    await page.context().close();
  }

  const mac = await open(devices['Desktop Safari'], { platform: 'MacIntel', points: 0, standalone: undefined });
  check(!(await mac.isVisible('#btn-install')), 'una Mac de verdad no muestra los pasos del iPad');
  await mac.context().close();

  const app = await open(ipad, { platform: 'MacIntel', points: 5, standalone: true });
  check(!(await app.isVisible('#btn-install')), 'ya instalada: no ofrece instalar');
  // En la app instalada no hay ventanas emergentes: la sesión se abre en la misma pantalla.
  let popups = 0;
  app.context().on('page', () => { popups++; });
  await app.evaluate(() => { window.open = () => { throw new Error('window.open en la app instalada'); }; });
  await app.locator(`.trow.dev[data-id="${DEVICE}"]`).first().dblclick();
  await app.waitForURL((u) => u.searchParams.get('device') === DEVICE, { timeout: 8000 });
  check(popups === 0, 'instalada: la sesión se abre en la misma pantalla');
  check(app.errors.length === 0, `instalada: sin errores ${app.errors.join(' | ')}`);

  const info = await app.evaluate(async () => {
    const m = await (await fetch(document.querySelector('link[rel=manifest]').href)).json();
    const img = new Image();
    img.src = document.querySelector('link[rel=apple-touch-icon]').href;
    await img.decode();
    const c = document.createElement('canvas');
    c.width = img.width; c.height = img.height;
    const g = c.getContext('2d');
    g.drawImage(img, 0, 0);
    const d = g.getImageData(0, 0, c.width, c.height).data;
    let opaque = true;
    for (let i = 3; i < d.length; i += 4) if (d[i] !== 255) opaque = false;
    return { m, w: img.width, h: img.height, opaque };
  });
  check(info.m.display === 'standalone', 'el manifiesto abre como app');
  check('/login'.startsWith(info.m.scope), 'el inicio de sesión queda dentro de la app');
  check(info.w === 180 && info.h === 180 && info.opaque, 'ícono de iPad de 180 px y sin transparencia');

  // Configuración general, en el menú de la cuenta: instalar desde cualquier dispositivo.
  const config = async (page) => { await page.click('#rail-avatar'); await page.click('#acc-config'); await page.waitForSelector('#config-dialog[open]'); };
  const shot = (page, n) => process.env.SHOTS && page.screenshot({ path: path.join(process.env.SHOTS, `config-${n}.png`) });
  const FF = 'Mozilla/5.0 (Windows NT 10.0; Win64; x64; rv:146.0) Gecko/20100101 Firefox/146.0';
  const NO = { platform: 'Win32', points: 0, standalone: undefined };

  for (const [name, dev, platform] of [['compu', { viewport: { width: 1280, height: 800 } }, 'Win32'], ['Android', devices['Pixel 7'], 'Linux armv8l']]) {
    const page = await open(dev, { platform, points: 0, standalone: undefined });
    await page.evaluate(() => {
      const e = new Event('beforeinstallprompt', { cancelable: true });
      e.prompt = () => { window.asked = (window.asked || 0) + 1; };
      window.dispatchEvent(e);
    });
    await config(page);
    await shot(page, name);
    await page.click('#cfg-install');
    check(await page.evaluate(() => window.asked) === 1, `${name}: Instalar abre la instalación del navegador`);
    await page.evaluate(() => window.dispatchEvent(new Event('appinstalled')));
    check(!(await page.isVisible('#cfg-install')) && /Ya está instalado/.test(await page.textContent('#cfg-install-text')), `${name}: después dice que ya está instalado`);
    check(page.errors.length === 0, `${name}: sin errores ni avisos de CSP ${page.errors.join(' | ')}`);
    await page.context().close();
  }

  const fire = await open({ viewport: { width: 1280, height: 800 }, userAgent: FF }, NO);
  await config(fire);
  await fire.click('#cfg-install');
  check(/Chrome o Edge/.test(await fire.textContent('#steps-other')) && !(await fire.isVisible('#steps-ios')), 'sin aviso del navegador: explica cómo instalarla');
  await shot(fire, 'pasos');
  check(fire.errors.length === 0, `pasos: sin errores ni avisos de CSP ${fire.errors.join(' | ')}`);
  await fire.context().close();

  const pad = await open(ipad, { platform: 'MacIntel', points: 5, standalone: false });
  await config(pad);
  await pad.click('#cfg-install');
  check(await pad.isVisible('#steps-ios') && !(await pad.isVisible('#steps-other')), 'iPad: Instalar muestra los pasos de Compartir');
  await pad.context().close();

  const padApp = await open(ipad, { platform: 'MacIntel', points: 5, standalone: true });
  await config(padApp);
  check(!(await padApp.isVisible('#cfg-install')), 'iPad ya instalado: no ofrece instalar');
  await padApp.context().close();
  console.log('Todo OK');
} catch (e) {
  console.error('FALLÓ:', e.message);
  process.exitCode = 1;
} finally {
  if (browser) await browser.close();
  host.kill();
}
