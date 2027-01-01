// Service worker de AgentDesk Web: deja la app instalable y abre sin red la pantalla de
// conexión. Nunca guarda respuestas de la API ni del relay (solo los archivos de la app).
const VERSION = '__VERSION__';
const CACHE = 'agentdesk-web-' + VERSION;
const FILES = ['./', 'index.html', 'app.js', 'keys.js', 'theme.js', 'menu.js', 'add.js', 'devices.js', 'ssh.js', 'files.js', 'extras.js', 'audio.js', 'board.js', 'h264.js', 'touch.js', 'black.js', 'logon.js', 'install.js', 'pages.js', 'alerts.js', 'support.js', 'ia.js', 'reports.js', 'style.css', 'vendor/xterm.js', 'vendor/xterm.css', 'vendor/addon-fit.js', 'vendor/addon-webgl.js', 'vendor/csp-style.js', 'manifest.webmanifest',
  'pkg/agentdesk_web_core.js', 'pkg/agentdesk_web_core_bg.wasm',
  'icons/icon.svg', 'icons/icon-192.png', 'icons/icon-512.png', 'icons/maskable-512.png', 'icons/apple-touch-180.png'];

self.addEventListener('install', (e) => {
  e.waitUntil(caches.open(CACHE).then((c) => c.addAll(FILES)).then(() => self.skipWaiting()));
});
self.addEventListener('activate', (e) => {
  e.waitUntil(caches.keys()
    .then((keys) => Promise.all(keys.filter((k) => k.startsWith('agentdesk-web-') && k !== CACHE).map((k) => caches.delete(k))))
    .then(() => self.clients.claim()));
});
// Red primero: una versión nueva del servidor se ve al instante; la caché solo cubre
// la falta de red.
self.addEventListener('fetch', (e) => {
  const url = new URL(e.request.url);
  if (e.request.method !== 'GET' || url.origin !== location.origin || !url.pathname.startsWith('/app/cliente/')) return;
  e.respondWith(fetch(e.request).then((res) => {
    if (res.ok) { const copy = res.clone(); caches.open(CACHE).then((c) => c.put(e.request, copy)); }
    return res;
  }).catch(() => caches.match(e.request)));
});
