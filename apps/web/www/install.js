// Instalar el cliente como app. Chrome y Edge avisan con `beforeinstallprompt`; en iPad y iPhone
// ningún navegador lo hace (tampoco Chrome), así que se muestran los pasos para agregarlo a mano.
// Los demás navegadores tampoco avisan: desde Configuración general se explican los suyos.
const $ = (id) => document.getElementById(id);

const UA = navigator.userAgent;
// El iPad se presenta como una Mac; ninguna Mac tiene pantalla táctil.
const IOS = /iPad|iPhone|iPod/.test(UA)
  || (navigator.platform === 'MacIntel' && navigator.maxTouchPoints > 1);
const INSTALLED = navigator.standalone === true
  || matchMedia('(display-mode: standalone), (display-mode: window-controls-overlay)').matches;

/** App instalada en iPad o iPhone: no abre ventanas, todo pasa en la misma pantalla. */
export const IOS_APP = IOS && INSTALLED;

/** Pasos para navegadores que no dejan abrir la instalación desde la página: [ícono, texto]. */
function manualSteps() {
  const android = /Android/.test(UA);
  if (/Firefox\//.test(UA) && !android) {
    return [['i-globe', 'Este navegador no siempre permite instalar apps web. Abrí esta página en Chrome o Edge.'],
      ['i-download', 'Volvé a Configuración general y tocá Instalar.']];
  }
  if (/Version\/.*Safari/.test(UA) && !android) {
    return [['i-share', 'En el menú de Safari abrí Archivo.'], ['i-add-home', 'Elegí Agregar al Dock y confirmá.']];
  }
  return [['i-more', 'Abrí el menú del navegador, arriba a la derecha.'],
    ['i-add-home', android ? 'Elegí Instalar app o Agregar a la pantalla principal.' : 'Buscá la opción para instalar AgentDesk como app.'],
    ['i-check', 'Si no aparece, es posible que ya esté instalada: buscala entre tus apps.']];
}

function showSteps() {
  $('steps-ios').hidden = !IOS;
  const list = $('steps-other');
  list.hidden = IOS;
  if (!IOS) {
    list.replaceChildren(...manualSteps().map(([icon, text]) => {
      const li = document.createElement('li');
      li.innerHTML = `<svg><use href="#${icon}"/></svg><span></span>`;
      li.lastChild.textContent = text;
      return li;
    }));
  }
  $('install-dialog').showModal();
}

export function setupInstall() {
  const btn = $('btn-install');
  const cfg = $('cfg-install');
  let prompt = null;
  let installed = INSTALLED;
  const paint = () => {
    btn.hidden = installed || !(prompt || IOS);
    cfg.hidden = installed;
    $('cfg-install-text').textContent = installed
      ? 'Ya está instalado.'
      : 'Se abre en su propia ventana, con su ícono.';
  };
  window.addEventListener('beforeinstallprompt', (e) => { e.preventDefault(); prompt = e; paint(); });
  window.addEventListener('appinstalled', () => { installed = true; prompt = null; paint(); });
  btn.onclick = cfg.onclick = () => {
    if (!prompt) return showSteps();
    // Cada aviso sirve una sola vez; si la persona cancela, el navegador puede mandar otro.
    prompt.prompt();
    prompt = null;
    paint();
  };
  paint();
}
