// Menú contextual con submenús, como el del cliente de escritorio.
//
// items: [{ icon, label, onClick, danger, disabled, title, sub: [...] | () => HTMLElement, check },
//         { sep: true }, { header: HTMLElement }]

const svg = (id) => `<svg><use href="#i-${id}"/></svg>`;
let current = null;

export function closeMenu() {
  if (current) { current.remove(); current = null; }
}

function build(items, level) {
  const box = document.createElement('div');
  box.className = 'menu';
  box.setAttribute('role', 'menu');
  box.dataset.level = level;
  for (const it of items) {
    if (!it) continue;
    if (it.sep) { box.appendChild(Object.assign(document.createElement('div'), { className: 'menu-sep' })); continue; }
    if (it.header) { it.header.classList.add('menu-header'); box.appendChild(it.header); continue; }
    const b = document.createElement('button');
    b.type = 'button';
    b.className = 'menu-item' + (it.danger ? ' danger' : '') + (it.sub ? ' has-sub' : '');
    b.setAttribute('role', 'menuitem');
    b.disabled = Boolean(it.disabled);
    if (it.title) b.title = it.title;
    b.innerHTML = `${svg(it.icon || 'dot')}<span></span>${it.check ? svg('check') : ''}${it.sub ? svg('chevron-right') : ''}`;
    b.querySelector('span').textContent = it.label;
    if (it.sub) {
      const open = () => openSub(b, it.sub, level + 1);
      b.addEventListener('mouseenter', open);
      b.addEventListener('click', open);
    } else {
      b.addEventListener('mouseenter', () => closeSubs(level + 1));
      b.addEventListener('click', () => { closeMenu(); it.onClick && it.onClick(); });
    }
    box.appendChild(b);
  }
  return box;
}

function closeSubs(fromLevel) {
  if (!current) return;
  for (const m of [...current.querySelectorAll('.menu')]) if (Number(m.dataset.level) >= fromLevel) m.remove();
  for (const b of current.querySelectorAll('.menu-item.open')) {
    if (Number(b.closest('.menu').dataset.level) >= fromLevel - 1) b.classList.remove('open');
  }
}

function openSub(anchor, sub, level) {
  closeSubs(level);
  anchor.classList.add('open');
  const box = typeof sub === 'function' ? wrap(sub(), level) : build(sub, level);
  current.appendChild(box);
  const r = anchor.getBoundingClientRect();
  place(box, r.right + 4, r.top - 5, r.left - 4);
}

function wrap(el, level) {
  const box = document.createElement('div');
  box.className = 'menu panel';
  box.dataset.level = level;
  box.appendChild(el);
  return box;
}

function place(box, x, y, flipX) {
  box.style.left = '0px';
  box.style.top = '0px';
  const w = box.offsetWidth, h = box.offsetHeight;
  const left = x + w > innerWidth - 8 ? Math.max(8, (flipX ?? x) - w) : x;
  const top = Math.max(8, Math.min(y, innerHeight - h - 8));
  box.style.left = left + 'px';
  box.style.top = top + 'px';
}

export function openMenu(x, y, items) {
  closeMenu();
  current = document.createElement('div');
  current.className = 'menu-layer';
  document.body.appendChild(current);
  const box = build(items, 0);
  current.appendChild(box);
  place(box, x, y);
  const first = box.querySelector('.menu-item:not(:disabled)');
  // Con pantalla táctil el foco se queda donde está: moverlo cerraría el teclado.
  if (first && !matchMedia('(pointer: coarse)').matches) first.focus({ preventScroll: true });
}

document.addEventListener('pointerdown', (e) => { if (current && !e.target.closest('.menu')) closeMenu(); }, true);
document.addEventListener('keydown', (e) => {
  if (!current) return;
  if (e.key === 'Escape') { closeMenu(); e.preventDefault(); return; }
  if (e.key === 'ArrowDown' || e.key === 'ArrowUp') {
    const menus = current.querySelectorAll('.menu');
    const box = document.activeElement.closest('.menu') || menus[menus.length - 1];
    const list = [...box.querySelectorAll(':scope > .menu-item:not(:disabled)')];
    const i = list.indexOf(document.activeElement);
    const next = list[(i + (e.key === 'ArrowDown' ? 1 : list.length - 1)) % list.length];
    if (next) next.focus();
    e.preventDefault();
  }
});
window.addEventListener('blur', closeMenu);
window.addEventListener('resize', closeMenu);
