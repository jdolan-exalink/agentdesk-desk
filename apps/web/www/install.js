// Instalar el cliente como app. Chrome y Edge avisan con `beforeinstallprompt`; en iPad y iPhone
// ningún navegador lo hace (tampoco Chrome), así que se muestran los pasos para agregarlo a mano.
const $ = (id) => document.getElementById(id);

// El iPad se presenta como una Mac; ninguna Mac tiene pantalla táctil.
const IOS = /iPad|iPhone|iPod/.test(navigator.userAgent)
  || (navigator.platform === 'MacIntel' && navigator.maxTouchPoints > 1);
const INSTALLED = navigator.standalone === true || matchMedia('(display-mode: standalone)').matches;

/** App instalada en iPad o iPhone: no abre ventanas, todo pasa en la misma pantalla. */
export const IOS_APP = IOS && INSTALLED;

export function setupInstall() {
  const btn = $('btn-install');
  let prompt = null;
  window.addEventListener('beforeinstallprompt', (e) => { e.preventDefault(); prompt = e; btn.hidden = false; });
  window.addEventListener('appinstalled', () => { btn.hidden = true; });
  if (IOS && !INSTALLED) btn.hidden = false;
  btn.onclick = () => {
    if (!prompt) return $('install-dialog').showModal();
    prompt.prompt();
    prompt = null;
    btn.hidden = true;
  };
}
