// Prueba del explorador de archivos del cliente web: Chrome real -> fake_host, que atiende
// con el motor de archivos real de los hosts (crates/transport fs.rs) sobre una carpeta temporal.
// Uso: node apps/web/e2e/files.mjs <dist/web>
import { spawn } from 'node:child_process';
import { fileURLToPath } from 'node:url';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { chromium } from 'playwright';

const dist = path.resolve(process.argv[2] || 'dist/web');
const core = path.join(path.dirname(fileURLToPath(import.meta.url)), '..', 'core');
const port = 8000 + Math.floor(Math.random() * 900);
// Video H.264 de prueba (si hay ffmpeg con libx264): el equipo lo manda si el visor lo pide.
const h264File = path.join(os.tmpdir(), 'agentdesk-prueba.h264');
let h264Env = {};
try {
  (await import('node:child_process')).execFileSync('ffmpeg', ['-hide_banner', '-loglevel', 'error', '-y', '-f', 'lavfi', '-i', 'testsrc=size=320x200:rate=15', '-t', '4',
    '-c:v', 'libx264', '-profile:v', 'baseline', '-pix_fmt', 'yuv420p', '-x264-params', 'aud=1:repeat-headers=1:keyint=15', '-bsf:v', 'h264_mp4toannexb', '-f', 'h264', h264File]);
  h264Env = { FAKE_H264: h264File };
} catch { console.log('(sin ffmpeg/libx264: se salta la prueba de H.264)'); }
const host = spawn('cargo', ['run', '-q', '--example', 'fake_host', '--', dist, String(port)], { cwd: core, env: { ...process.env, ...h264Env } });
let log = '';
host.stdout.on('data', (d) => { log += d; if (process.env.DBG) process.stdout.write(d); });
host.stderr.on('data', (d) => process.stderr.write(d));
const check = (ok, msg) => { if (!ok) throw new Error(msg); console.log('✓', msg); };
const SRV = '0b6f3f2a-6d2b-4b8e-9a51-6f7c2d0e9a12';

// Carpeta "del equipo remoto".
const remote = fs.mkdtempSync(path.join(os.tmpdir(), 'agentdesk-fs-'));
fs.writeFileSync(path.join(remote, 'hola.txt'), 'hola desde el equipo\n');
fs.mkdirSync(path.join(remote, 'docs', 'sub'), { recursive: true });
fs.writeFileSync(path.join(remote, 'docs', 'a.txt'), 'A');
fs.writeFileSync(path.join(remote, 'docs', 'sub', 'b.txt'), 'BB');
const big = Buffer.alloc(3 * 1024 * 1024 + 123);
for (let i = 0; i < big.length; i++) big[i] = (i * 31) & 0xff;
fs.writeFileSync(path.join(remote, 'grande.bin'), big);
// Archivos "del PC" para subir.
const local = fs.mkdtempSync(path.join(os.tmpdir(), 'agentdesk-pc-'));
fs.writeFileSync(path.join(local, 'subida.txt'), 'subido desde el navegador');
fs.writeFileSync(path.join(local, 'subida-grande.bin'), big);

let browser;
try {
  while (!log.includes('LISTO')) await new Promise((r) => setTimeout(r, 100));
  browser = await chromium.launch({ executablePath: process.env.CHROME || '/usr/bin/google-chrome', args: ['--no-sandbox'] });
  const ctx = await browser.newContext({ viewport: { width: 1200, height: 760 }, acceptDownloads: true });
  await ctx.addCookies([{ name: 'prueba_sesion', value: '1', url: `http://127.0.0.1:${port}` }]);
  await ctx.addInitScript(() => { delete window.showSaveFilePicker; });
  if (process.env.NO_OPUS) await ctx.addInitScript(() => { delete window.AudioDecoder; });
  if (process.env.NO_H264) await ctx.addInitScript(() => { delete window.VideoDecoder; });
  const win = await ctx.newPage();
  win.on('pageerror', (e) => console.error('pageerror', e));
  await win.goto(`http://127.0.0.1:${port}/app/cliente/?device=${SRV}&name=Servidor`);
  await win.waitForSelector('#pw-dialog[open]');
  await win.fill('#pw-input', 'buena');
  await win.click('#pw-dialog button[value=ok]');
  await win.waitForSelector('#viewer:not([hidden])');
  await win.waitForFunction(() => !document.getElementById('btn-files').disabled, null, { timeout: 15000 });
  check(log.includes('FS hello'), 'el visor saluda al explorador y el equipo contesta');
  if (h264Env.FAKE_H264 && !process.env.NO_H264) {
    await win.waitForFunction(() => {
      const c = document.getElementById('screen');
      const [r, g, b] = c.getContext('2d').getImageData(c.width - 20, 20, 1, 1).data;
      return c.width === 320 && !(Math.abs(r - 37) < 12 && Math.abs(g - 99) < 12 && Math.abs(b - 235) < 12);
    }, null, { timeout: 15000 });
    check(log.includes('VIDEO Auto h264=true'), 'video H.264 decodificado con WebCodecs');
    await win.screenshot({ path: process.env.SHOT_H264 || '/tmp/h264.png' });
  }

  // Sonido del equipo (Opus por WebCodecs si el navegador lo tiene; si no, IMA-ADPCM).
  await win.click('#screen');
  await win.waitForFunction(() => (window.agentdeskSession.audio.played || 0) > 48000, null, { timeout: 15000 });
  const opus = await win.evaluate(async () => 'AudioDecoder' in window && (await AudioDecoder.isConfigSupported({ codec: 'opus', sampleRate: 48000, numberOfChannels: 2 })).supported);
  check(!opus || log.includes('AUDIO opus'), `reproduce el sonido del equipo (${opus ? 'Opus' : 'IMA-ADPCM'})`);
  await win.click('#btn-audio');
  await win.waitForTimeout(300);
  check(log.includes('AUDIO enabled=false'), 'silenciar le pide al equipo que deje de mandar audio');
  await win.click('#btn-audio');

  await win.click('#btn-files');
  await win.waitForSelector('#files:not([hidden]) .fs-row');
  check(await win.locator('.fs-row').count() > 0, 'muestra unidades y lugares del equipo');

  await win.fill('#fs-path', remote);
  await win.press('#fs-path', 'Enter');
  await win.waitForSelector('.fs-row[data-path$="hola.txt"]');
  const names = await win.locator('.fs-row .fs-name').allTextContents();
  check(names[0] === 'docs' && names.includes('grande.bin'), 'lista la carpeta (carpetas primero)');

  // Bajar un archivo tal cual.
  let [dl] = await Promise.all([win.waitForEvent('download'), win.dblclick('.fs-row[data-path$="hola.txt"]')]);
  check(dl.suggestedFilename() === 'hola.txt' && fs.readFileSync(await dl.path(), 'utf8') === 'hola desde el equipo\n', 'baja un archivo');

  // Archivo grande (varios bloques, > 1 MiB).
  [dl] = await Promise.all([win.waitForEvent('download', { timeout: 60000 }), win.dblclick('.fs-row[data-path$="grande.bin"]')]);
  check(Buffer.compare(fs.readFileSync(await dl.path()), big) === 0, 'baja un archivo grande sin errores');

  // Carpeta + archivo en un zip.
  await win.click('.fs-row[data-path$="docs"]');
  await win.click('.fs-row[data-path$="hola.txt"]', { modifiers: ['Control'] });
  [dl] = await Promise.all([win.waitForEvent('download'), win.click('#fs-download')]);
  const zipPath = path.join(local, 'bajada.zip');
  fs.copyFileSync(await dl.path(), zipPath);
  const unz = fs.mkdtempSync(path.join(os.tmpdir(), 'agentdesk-unzip-'));
  const { execFileSync } = await import('node:child_process');
  execFileSync('python3', ['-c', 'import zipfile,sys; z=zipfile.ZipFile(sys.argv[1]); assert z.testzip() is None; z.extractall(sys.argv[2])', zipPath, unz]);
  check(fs.readFileSync(path.join(unz, 'docs', 'sub', 'b.txt'), 'utf8') === 'BB' && fs.existsSync(path.join(unz, 'hola.txt')),
    'baja carpetas y varios archivos en un .zip válido');

  // Subir con el botón.
  await win.setInputFiles('#fs-pick', [path.join(local, 'subida.txt'), path.join(local, 'subida-grande.bin')]);
  await win.waitForSelector('.fs-row[data-path$="subida-grande.bin"]', { timeout: 60000 });
  check(fs.readFileSync(path.join(remote, 'subida.txt'), 'utf8') === 'subido desde el navegador'
    && Buffer.compare(fs.readFileSync(path.join(remote, 'subida-grande.bin')), big) === 0, 'sube archivos al equipo');

  // Nueva carpeta, renombrar y borrar.
  await win.click('#fs-mkdir');
  await win.fill('#form-dialog [name=v]', 'nueva');
  await win.click('#form-ok');
  await win.waitForSelector('.fs-row[data-path$="nueva"]');
  check(fs.statSync(path.join(remote, 'nueva')).isDirectory(), 'crea una carpeta');
  await win.click('.fs-row[data-path$="nueva"]');
  await win.click('#fs-rename');
  await win.fill('#form-dialog [name=v]', 'renombrada');
  await win.click('#form-ok');
  await win.waitForSelector('.fs-row[data-path$="renombrada"]');
  check(fs.existsSync(path.join(remote, 'renombrada')), 'renombra');
  await win.click('.fs-row[data-path$="renombrada"]');
  await win.click('#fs-delete');
  await win.click('#confirm-ok');
  await win.waitForSelector('.fs-row[data-path$="renombrada"]', { state: 'detached' });
  check(!fs.existsSync(path.join(remote, 'renombrada')), 'borra');

  // Subir con la ruta de una carpeta que no existe: el equipo rechaza y se avisa.
  await win.screenshot({ path: process.env.SHOT || '/tmp/files.png' });
  await win.fill('#fs-path', path.join(remote, 'no-existe'));
  await win.press('#fs-path', 'Enter');
  await win.evaluate(() => { document.getElementById('toast').textContent = ''; });
  await win.waitForFunction(() => document.getElementById('toast').textContent.length > 0);
  check(true, `una carpeta inexistente muestra el error del equipo (${await win.textContent('#toast')})`);

  // Soltar un archivo sobre la pantalla: va al portapapeles del equipo.
  await win.click('#fs-close');
  await win.evaluate(() => {
    const dt = new DataTransfer();
    dt.items.add(new File(['para pegar'], 'pegame.txt', { type: 'text/plain' }));
    const stage = document.getElementById('stage');
    stage.dispatchEvent(new DragEvent('dragover', { dataTransfer: dt, bubbles: true, cancelable: true }));
    stage.dispatchEvent(new DragEvent('drop', { dataTransfer: dt, bubbles: true, cancelable: true }));
  });
  await win.waitForFunction(() => document.getElementById('toast').textContent.includes('Ctrl+V'), null, { timeout: 15000 });
  const clipJob = /FsJobStart \{ job: ([0-9a-f-]+), dest: Clipboard/.exec(log);
  check(clipJob && fs.readFileSync(path.join(os.tmpdir(), 'AgentDesk', 'Clipboard', clipJob[1], 'pegame.txt'), 'utf8') === 'para pegar',
    'soltar archivos sobre la pantalla los deja en el portapapeles del equipo');

  // Portapapeles de texto: al volver a la ventana se manda lo copiado en el PC.
  await ctx.grantPermissions(['clipboard-read', 'clipboard-write'], { origin: `http://127.0.0.1:${port}` });
  await win.evaluate(() => navigator.clipboard.writeText('copiado en el PC'));
  await win.evaluate(() => window.dispatchEvent(new Event('focus')));
  await new Promise((r) => setTimeout(r, 600));
  check(log.includes('ClipboardText { text: "copiado en el PC" }'), 'manda el portapapeles de texto al equipo');

  // Pizarra: un trazo y una flecha viajan normalizados; deshacer y cerrar.
  await win.click('#btn-board');
  const box = await win.locator('#board').boundingBox();
  await win.mouse.move(box.x + box.width * 0.2, box.y + box.height * 0.2);
  await win.mouse.down();
  for (let i = 1; i <= 10; i++) await win.mouse.move(box.x + box.width * (0.2 + i * 0.03), box.y + box.height * 0.3);
  await win.mouse.up();
  await win.click('#board-palette [data-tool=Arrow]');
  await win.mouse.move(box.x + box.width * 0.6, box.y + box.height * 0.6);
  await win.mouse.down();
  await win.mouse.move(box.x + box.width * 0.8, box.y + box.height * 0.7, { steps: 4 });
  await win.mouse.up();
  await win.screenshot({ path: process.env.SHOT_BOARD || '/tmp/board.png' });
  await win.click('#board-undo');
  await win.click('#board-close');
  await win.waitForTimeout(400);
  check(/WhiteboardToggle \{ active: true \}/.test(log) && /WhiteboardStroke\(WhiteboardStroke \{ id: 1, tool: Pen/.test(log)
    && /tool: Arrow, color_rgba: 4014228735/.test(log) && log.includes('CONTROL WhiteboardUndo'), 'pizarra: lápiz, flecha y deshacer llegan al equipo');

  // Chat con la persona del equipo.
  await win.click('#btn-chat');
  await win.fill('#chat-input', 'hola Vero');
  await win.press('#chat-input', 'Enter');
  await win.waitForSelector('.chat-msg:not(.mine) >> text=recibido: hola Vero');
  check(log.includes('CHAT '), 'chat: manda el mensaje y muestra la respuesta del equipo');
  await win.click('#chat-close');

  // Información del equipo y acciones.
  await win.click('#btn-more');
  await win.locator('.menu-item', { hasText: 'Información del equipo' }).click();
  await win.waitForSelector('#info-body .info-grid');
  const info = await win.textContent('#info-body');
  check(info.includes('PC-PRUEBA') && info.includes('Disco C:') && info.includes('vero'), 'información del equipo: CPU, RAM, discos y sesiones');
  await win.screenshot({ path: process.env.SHOT_INFO || '/tmp/info.png' });
  await win.click('[data-signout="1"]');
  await win.waitForTimeout(400);
  check(/SessionAction \{ action: "signout", target_user: Some\("1"\)/.test(log), 'cierra una sesión de Windows elegida');
  await win.click('#info-dialog button[value=cancel]');
  await win.click('#btn-more');
  await win.locator('.menu-item', { hasText: 'Bloquear' }).click();
  await win.waitForTimeout(400);
  check(log.includes('SessionAction { action: "lock"'), 'bloquea el equipo');
  await win.click('#btn-more');
  await win.locator('.menu-item', { hasText: 'Reiniciar' }).click();
  await win.click('#confirm-ok');
  await win.waitForTimeout(400);
  check(log.includes('SessionAction { action: "reboot", target_user: None, delay_secs: Some(5) }'), 'reinicia con aviso de 5 s');
  console.log('Todo OK');
} catch (e) {
  console.error('FALLÓ:', e.message);
  console.error(log.split('\n').filter((l) => /^(FS|CONTROL)/.test(l)).slice(-12).join('\n'));
  process.exitCode = 1;
} finally {
  if (browser) await browser.close();
  host.kill();
}
