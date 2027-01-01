// La lista de dispositivos ocupa toda la ventana: sin marco ni márgenes, y desplaza solo la lista.
// Uso: node apps/web/e2e/fullscreen.mjs <dist/web>   (necesita playwright y Chrome)
import { spawn } from 'node:child_process';
import { fileURLToPath } from 'node:url';
import path from 'node:path';
import { chromium, devices } from 'playwright';

const dist = path.resolve(process.argv[2] || 'dist/web');
const core = path.join(path.dirname(fileURLToPath(import.meta.url)), '..', 'core');
let failed = 0;
const check = (ok, msg) => { if (!ok) failed++; console.log(ok ? '✓' : '✗', msg); };
const port = 8000 + Math.floor(Math.random() * 900);
const base = `http://127.0.0.1:${port}`;
const host = spawn('cargo', ['run', '-q', '--example', 'fake_host', '--', dist, String(port)], { cwd: core });
let log = '';
host.stdout.on('data', (d) => { log += d; });

const SCREENS = {
  escritorio: { viewport: { width: 1600, height: 900 } },
  ipad: devices['iPad Pro 11'],
  'ipad-horizontal': devices['iPad Pro 11 landscape'],
  celular: devices['Pixel 7'],
  'celular-horizontal': devices['Pixel 7 landscape'],
};

let browser;
try {
  while (!log.includes('LISTO')) await new Promise((r) => setTimeout(r, 100));
  browser = await chromium.launch({ executablePath: process.env.CHROME || undefined, args: ['--no-sandbox'] });
  for (const [name, device] of Object.entries(SCREENS)) {
    const ctx = await browser.newContext({ ...device });
    await ctx.addCookies([{ name: 'prueba_sesion', value: '1', url: base }]);
    const page = await ctx.newPage();
    await page.goto(`${base}/app/cliente/#dispositivos`);
    await page.waitForSelector('.trow.dev');
    if (process.env.SHOTS) await page.screenshot({ path: path.join(process.env.SHOTS, `${name}.png`) });
    const r = await page.evaluate(() => {
      const box = (s) => document.querySelector(s).getBoundingClientRect();
      const d = box('#devices'); const rail = box('#rail'); const top = box('.top');
      const bottomRail = rail.width > rail.height;
      const css = getComputedStyle(document.getElementById('devices'));
      return {
        top: top.top,
        gaps: [d.left - (bottomRail ? 0 : rail.right), d.top - top.bottom, innerWidth - d.right, (bottomRail ? rail.top : innerHeight) - d.bottom],
        frame: [css.borderTopWidth, css.borderLeftWidth, css.borderTopLeftRadius, css.boxShadow],
      };
    });
    check(r.gaps.every((g) => Math.abs(g) < 1), `${name}: la lista llega a los bordes (${r.gaps.map(Math.round)})`);
    check(r.top === 0, `${name}: la barra de arriba se ve entera (${r.top})`);
    check(r.frame.join() === '0px,0px,0px,none', `${name}: sin recuadro (${r.frame})`);
    // Con muchos equipos se mueve la lista, no la página, y se llega al último.
    const s = await page.evaluate(() => {
      const rows = document.getElementById('tree-rows');
      const row = rows.querySelector('.trow.dev');
      for (let i = 0; i < 80; i++) rows.append(row.cloneNode(true));
      rows.scrollTop = 1e6;
      const main = document.querySelector('#home .main');
      const last = rows.lastElementChild.getBoundingClientRect();
      const rail = document.getElementById('rail').getBoundingClientRect();
      const end = rail.width > rail.height ? rail.top : innerHeight;
      return { page: main.scrollHeight - main.clientHeight, side: document.documentElement.scrollWidth - innerWidth, last: last.bottom <= end + 1, height: rows.clientHeight };
    });
    check(s.page <= 1 && s.side <= 0 && s.last && s.height > 100, `${name}: con muchos equipos desplaza solo la lista (${JSON.stringify(s)})`);
    await page.reload();
    await page.waitForSelector('.trow.dev');
    await page.evaluate(() => { location.hash = '#inicio'; });
    await page.waitForSelector('#inicio:not([hidden])');
    const pad = await page.evaluate(() => parseFloat(getComputedStyle(document.querySelector('.home-grid')).paddingLeft));
    check(pad >= 14, `${name}: Inicio conserva sus tarjetas y márgenes`);
    // Soporte, IA e Informes: también de borde a borde y sin desplazamiento horizontal.
    await page.route(/\/api\/v1\/(tickets|kb|sessions|scripts|script-runs|script-schedules|alerts\/feed|automation\/brief)(\?|$)/, (r) => r.fulfill({ json: r.request().url().includes('brief') ? { items: [], ai_summary: '' } : [] }));
    for (const id of ['soporte', 'ia', 'informes']) {
      await page.click(`.rail-btn[data-page="${id}"]`);
      await page.waitForSelector(`#${id} .tab.on`);
      const g = await page.evaluate((sel) => {
        const d = document.getElementById(sel).getBoundingClientRect(); const rail = document.getElementById('rail').getBoundingClientRect();
        const bottom = rail.width > rail.height;
        return [d.left - (bottom ? 0 : rail.right), d.top - document.querySelector('.top').getBoundingClientRect().bottom, innerWidth - d.right, (bottom ? rail.top : innerHeight) - d.bottom, document.documentElement.scrollWidth - innerWidth];
      }, id);
      check(g.every((x) => Math.abs(x) < 1), `${name}: ${id} llega a los bordes (${g.map(Math.round)})`);
    }
    // La contraseña mala de un equipo (401) se avisa ahí: no es una sesión vencida.
    await page.route('**/devices/*/report', (r) => r.fulfill({ status: 403, json: { error: 'device_locked: ingresá su contraseña' } }));
    await page.route('**/devices/*/unlock', (r) => r.fulfill({ status: 401, json: { error: 'Contraseña del equipo incorrecta' } }));
    await page.click('#rep-list .item');
    await page.fill('.lock [type=password]', 'mala');
    await page.click('.lock .btn');
    await page.waitForSelector('.lock .bad-note:not([hidden])');
    check((await page.textContent('.lock .bad-note')) === 'Contraseña del equipo incorrecta', `${name}: la contraseña mala de un equipo se avisa sin cerrar la sesión`);
    await ctx.close();
  }
} catch (e) {
  failed++; console.error(e);
} finally {
  await browser?.close();
  host.kill();
}
process.exit(failed ? 1 : 0);
