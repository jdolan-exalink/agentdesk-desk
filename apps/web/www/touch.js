// Visor en celulares y tablets: gestos (los mismos de la app Android), zoom, puntero, teclado
// del teléfono y fila de teclas. En una PC con mouse nada de esto se usa.
//
// - Puntero (por defecto): el dedo mueve un puntero como un touchpad; toque = clic; doble toque
//   y arrastrar = arrastrar; mantener o tocar con dos dedos = clic derecho.
// - Táctil: el clic va donde se toca y arrastrar arrastra.
// - En los dos: dos dedos = zoom y mover la vista; tres dedos = rueda.
//
// El teclado se abre y se cierra solo con sus botones: tocar la imagen no le saca el foco.

import { VK } from './keys.js';

export const TOUCH = matchMedia('(pointer: coarse)').matches;

const $ = (id) => document.getElementById(id);
const clamp = (n, lo = 0, hi = 1) => Math.max(lo, Math.min(hi, n));
const MODE_KEY = 'agentdesk.touch-mode';
const MAX_ZOOM = 6, BUTTON_ZOOM = 2.5, TYPING_ZOOM = 2;
const TAP_SLOP = 6, DOUBLE_TAP_MS = 300, HOLD_MS = 600, WHEEL_STEP = 18;
const KEYBOARD_MIN = 120; // px que tiene que achicarse la pantalla para contar como teclado

const MODS = [['Ctrl', 0x11], ['Alt', 0x12], ['⇧', 0x10], ['⊞', 0x5b]];
const KEYS = [['Esc', 27], ['Tab', 9], ['←', 37], ['↑', 38], ['↓', 40], ['→', 39], ['Supr', 46], ['Inicio', 36], ['Fin', 35], ['RePág', 33], ['AvPág', 34],
  ...Array.from({ length: 12 }, (_, i) => [`F${i + 1}`, 112 + i])];

// Relleno invisible del campo: sin nada para borrar, los teclados de Android no avisan el borrado.
const PAD = '\u200b'.repeat(16);

export class TouchView {
  /** `s`: Session (canvas, core, send, control, ime, board, fit). */
  constructor(s) {
    this.s = s;
    this.zoom = 1;
    this.panX = this.panY = 0;
    this.cx = this.cy = 0.5;
    this.mouse = localStorage.getItem(MODE_KEY) !== 'tactil';
    this.mods = new Set();
    this.lastTap = 0;
    this.typing = false;
    $('viewer').classList.add('touch');
    this.buildKeys();
    this.showMode();
    this.bindGestures();
    if (s.control) this.bindKeyboard();
    this.bindViewport();
    $('btn-mode').onclick = () => this.setMode(!this.mouse);
    $('btn-zoom').onclick = () => this.toggleZoom();
    $('btn-kb').onclick = () => this.openKeyboard();
    $('btn-kb').disabled = $('btn-mode').disabled = !s.control;
  }

  // -------------------------------------------------------------- vista

  /** Tamaño y posición de la imagen; la llama `Session.fit`. */
  fit(stage, w, h) {
    const s = Math.min(stage.width / w, stage.height / h) * this.zoom;
    this.w = w * s;
    this.h = h * s;
    const mx = Math.max(0, (this.w - stage.width) / 2), my = Math.max(0, (this.h - stage.height) / 2);
    this.panX = clamp(this.panX, -mx, mx);
    this.panY = clamp(this.panY, -my, my);
    const st = this.s.canvas.style;
    st.width = this.w + 'px';
    st.height = this.h + 'px';
    st.transform = `translate(${this.panX}px, ${this.panY}px)`;
    this.left = (stage.width - this.w) / 2 + this.panX;
    this.top = (stage.height - this.h) / 2 + this.panY;
    this.stage = stage;
    this.drawCursor();
  }

  drawCursor() {
    const c = $('cursor');
    c.toggleAttribute('hidden', !(this.mouse && this.s.control && this.s.hasImage));
    c.style.transform = `translate(${this.left + this.cx * this.w}px, ${this.top + this.cy * this.h}px)`;
  }

  /** Cambia el zoom dejando quieto el punto (x, y) del escenario. */
  zoomAt(zoom, x, y) {
    const next = clamp(zoom, 1, MAX_ZOOM), k = next / this.zoom;
    const ox = x - this.stage.width / 2, oy = y - this.stage.height / 2;
    this.panX = ox + (this.panX - ox) * k;
    this.panY = oy + (this.panY - oy) * k;
    this.zoom = next;
    this.s.fit();
  }

  /** Acerca la imagen centrada en el puntero. */
  zoomToCursor(zoom) {
    this.zoom = clamp(zoom, 1, MAX_ZOOM);
    this.panX = this.panY = 0;
    this.s.fit();
    this.panX = (0.5 - this.cx) * this.w;
    this.panY = (0.5 - this.cy) * this.h;
    this.s.fit();
  }

  toggleZoom() {
    this.autoZoom = false;
    this.zoomToCursor(this.zoom > 1.05 ? 1 : BUTTON_ZOOM);
  }

  /** Con zoom, la vista sigue al puntero cuando se acerca al borde. */
  follow() {
    const m = 48, x = this.left + this.cx * this.w, y = this.top + this.cy * this.h;
    const { width, height } = this.stage;
    if (x < m) this.panX += m - x; else if (x > width - m) this.panX -= x - (width - m);
    if (y < m) this.panY += m - y; else if (y > height - m) this.panY -= y - (height - m);
    this.s.fit();
  }

  setMode(mouse) {
    this.mouse = mouse;
    try { localStorage.setItem(MODE_KEY, mouse ? 'puntero' : 'tactil'); } catch { /* sin almacenamiento */ }
    this.showMode();
    this.drawCursor();
    this.s.ui.toast(mouse
      ? 'Puntero: arrastrá para moverlo, tocá para hacer clic. Dos dedos: zoom.'
      : 'Táctil: el clic va donde tocás. Dos dedos: zoom.');
  }

  showMode() {
    const b = $('btn-mode');
    b.querySelector('use').setAttribute('href', this.mouse ? '#i-mouse' : '#i-hand');
    b.title = this.mouse ? 'Modo puntero (tocá para pasar a táctil)' : 'Modo táctil (tocá para pasar a puntero)';
  }

  /** Posición del mouse que avisa el equipo (si lo mueve la persona de allá). */
  remoteCursor(x, y) {
    if (this.fingers || performance.now() - (this.movedAt || 0) < 1000) return;
    this.cx = clamp(x);
    this.cy = clamp(y);
    this.drawCursor();
  }

  // -------------------------------------------------------------- gestos

  move() {
    this.movedAt = performance.now();
    this.s.send(this.s.core.mouse_move(this.cx, this.cy));
  }

  button(n, down) { this.s.send(this.s.core.mouse_button(n, down)); }

  click(n = 0) {
    this.move();
    this.button(n, true);
    this.button(n, false);
    // El cursor de texto del equipo pudo cambiar de lugar: lo ya escrito no se corrige más.
    if (this.typing) this.resetText();
  }

  point(x, y) {
    this.cx = clamp((x - this.left) / this.w);
    this.cy = clamp((y - this.top) / this.h);
    this.drawCursor();
  }

  release() {
    clearTimeout(this.hold);
    if (this.dragging) this.button(0, false);
    this.dragging = false;
  }

  bindGestures() {
    const stage = $('stage');
    const xy = (t) => { const r = stage.getBoundingClientRect(); return [t.clientX - r.left, t.clientY - r.top]; };
    const wants = (e) => this.s.hasImage && !(this.s.board && this.s.board.active) && !e.target.closest('button');
    const passive = { passive: false };
    this.s.on(stage, 'touchstart', (e) => {
      if (!wants(e)) return;
      e.preventDefault(); // sin clics ni cambios de foco del navegador
      const p = [...e.touches].map(xy);
      this.fingers = p.length;
      if (p.length === 1) this.startOne(p[0], e.timeStamp); else this.startMany(p);
    }, passive);
    this.s.on(stage, 'touchmove', (e) => {
      if (!this.fingers) return;
      e.preventDefault();
      const p = [...e.touches].map(xy);
      if (this.multi) this.moveMany(p); else this.moveOne(p[0]);
    }, passive);
    const end = (e) => {
      if (!this.fingers) return;
      e.preventDefault();
      const left = e.touches.length, canceled = e.type === 'touchcancel';
      if (this.multi) {
        if (!left) this.endMany(canceled, e.timeStamp); else this.base = null;
      } else this.endOne(canceled, e.timeStamp);
      this.fingers = left;
    };
    this.s.on(stage, 'touchend', end, passive);
    this.s.on(stage, 'touchcancel', end, passive);
    // Los botones no le sacan el foco al teclado; los campos de texto sí.
    this.s.on(document, 'mousedown', (e) => {
      if (this.typing && !e.target.closest('input, select, textarea, dialog')) e.preventDefault();
    });
  }

  startOne([x, y], time) {
    this.multi = this.moved = this.dragging = false;
    this.start = this.last = [x, y];
    this.startAt = time;
    this.double = this.mouse && time - this.lastTap < DOUBLE_TAP_MS;
    if (!this.s.control) return;
    if (!this.mouse && !this.inside(x, y)) { this.moved = true; this.outside = true; return; }
    this.outside = false;
    if (!this.double) {
      this.hold = setTimeout(() => {
        if (!this.mouse) this.point(x, y);
        this.click(2);
        this.moved = this.outside = true;
      }, HOLD_MS);
    }
  }

  inside(x, y) { return x >= this.left && y >= this.top && x <= this.left + this.w && y <= this.top + this.h; }

  moveOne([x, y]) {
    if (!this.s.control) return;
    if (!this.moved) {
      if (Math.hypot(x - this.start[0], y - this.start[1]) <= TAP_SLOP) return;
      clearTimeout(this.hold);
      this.moved = true;
      if (!this.mouse) this.point(...this.start);
      if (this.double || !this.mouse) {
        this.move();
        this.button(0, true);
        this.dragging = true;
      }
    }
    if (this.outside) return;
    if (this.mouse) {
      this.cx = clamp(this.cx + (x - this.last[0]) / this.w);
      this.cy = clamp(this.cy + (y - this.last[1]) / this.h);
      this.follow();
    } else this.point(x, y);
    this.last = [x, y];
    if (this.frame) return;
    this.frame = requestAnimationFrame(() => { this.frame = 0; if (!this.s.closed) this.move(); });
  }

  endOne(canceled, time) {
    clearTimeout(this.hold);
    if (this.dragging) { this.move(); this.release(); this.lastTap = 0; return; }
    this.lastTap = 0;
    if (canceled || this.moved || !this.s.control) return;
    if (!this.mouse) this.point(...this.start);
    this.click();
    if (!this.double) this.lastTap = time;
  }

  measure(p) {
    const n = Math.min(p.length, 3), avg = (i) => p.slice(0, n).reduce((a, q) => a + q[i], 0) / n;
    return { n, x: avg(0), y: avg(1), span: n === 2 ? Math.hypot(p[0][0] - p[1][0], p[0][1] - p[1][1]) : 0 };
  }

  startMany(p) {
    this.release();
    this.base = this.measure(p);
    if (!this.multi) { this.multi = true; this.maxFingers = 0; this.travel = 0; this.wheel = 0; }
    this.maxFingers = Math.max(this.maxFingers, p.length);
  }

  moveMany(p) {
    const m = this.measure(p), b = this.base;
    this.base = m;
    if (!b || b.n !== m.n) return;
    this.travel += Math.hypot(m.x - b.x, m.y - b.y) + Math.abs(m.span - b.span);
    if (m.n === 3) {
      if (!this.s.control) return;
      this.wheel += m.y - b.y;
      while (Math.abs(this.wheel) >= WHEEL_STEP) {
        const up = this.wheel > 0;
        this.s.send(this.s.core.wheel(up ? 120 : -120));
        this.wheel -= up ? WHEEL_STEP : -WHEEL_STEP;
      }
    } else if (m.n === 2 && this.maxFingers === 2 && b.span > 1) {
      this.autoZoom = false;
      this.panX += m.x - b.x;
      this.panY += m.y - b.y;
      this.zoomAt(this.zoom * m.span / b.span, m.x, m.y);
    }
  }

  endMany(canceled, time) {
    this.multi = false;
    this.lastTap = 0;
    if (canceled || !this.s.control || this.maxFingers !== 2 || this.travel > 12 || time - this.startAt > DOUBLE_TAP_MS) return;
    if (!this.mouse && this.base) this.point(this.base.x, this.base.y);
    this.click(2);
  }

  // -------------------------------------------------------------- teclado del teléfono

  buildKeys() {
    const bar = $('keybar');
    bar.innerHTML = '';
    const add = (label, title) => {
      const b = Object.assign(document.createElement('button'), { type: 'button', title: title || label });
      b.textContent = label;
      bar.appendChild(b);
      return b;
    };
    const close = add('', 'Cerrar el teclado');
    close.innerHTML = '<svg><use href="#i-keyboard-off"/></svg>';
    close.dataset.closeKb = '';
    close.onclick = () => this.closeKeyboard();
    for (const [label, vk] of MODS) {
      const b = add(label, `${label} para la próxima tecla`);
      b.dataset.mod = vk;
      b.onclick = () => { if (!this.mods.delete(vk)) this.mods.add(vk); this.showMods(); };
    }
    for (const [label, vk] of KEYS) {
      const b = add(label);
      b.dataset.vk = vk;
      b.onclick = () => { this.press(vk); this.resetText(); };
    }
  }

  showMods() {
    for (const b of $('keybar').querySelectorAll('[data-mod]')) b.classList.toggle('on', this.mods.has(Number(b.dataset.mod)));
  }

  key(vk, down) { this.s.send(this.s.core.key(vk, down)); }

  /** Tecla con los modificadores marcados en la fila, que después se sueltan. */
  press(vk) {
    const mods = [...this.mods];
    for (const m of mods) this.key(m, true);
    this.key(vk, true);
    this.key(vk, false);
    for (const m of mods.reverse()) this.key(m, false);
    this.mods.clear();
    this.showMods();
  }

  /** Texto nuevo. Devuelve true si salió como tecla y no como texto. */
  type(text) {
    let special = false;
    for (const ch of text) {
      if (ch === '\n') { this.press(VK.Enter); special = true; continue; }
      const vk = /^[a-z0-9]$/i.test(ch) ? ch.toUpperCase().charCodeAt(0) : 0;
      const chord = this.mods.has(0x11) || this.mods.has(0x12) || this.mods.has(0x5b);
      if (chord && vk) { this.press(vk); special = true; continue; }
      for (const m of this.s.core.text(ch)) this.s.send(m);
      if (this.mods.size) { this.mods.clear(); this.showMods(); }
    }
    return special;
  }

  resetText() {
    const ime = this.s.ime;
    ime.value = this.text = PAD;
    ime.setSelectionRange(PAD.length, PAD.length);
  }

  /**
   * Los teclados del teléfono componen y corrigen palabras enteras: en lugar de esperar a que
   * terminen, se compara el campo con lo ya enviado y se manda la diferencia.
   */
  onInput(composing) {
    const before = [...this.text], now = [...this.s.ime.value];
    let same = 0;
    while (same < before.length && same < now.length && before[same] === now[same]) same++;
    this.text = this.s.ime.value;
    for (let i = same; i < before.length; i++) this.press(VK.Backspace);
    const special = this.type(now.slice(same).filter((c) => c !== '\u200b').join(''));
    const pad = now.findIndex((c) => c !== '\u200b');
    if (special || (!composing && ((pad < 0 ? now.length : pad) < 8 || now.length > 300))) this.resetText();
  }

  bindKeyboard() {
    const ime = this.s.ime, on = this.s.on.bind(this.s);
    this.resetText();
    on(ime, 'input', (e) => this.onInput(e.isComposing));
    on(ime, 'keydown', (e) => {
      if (e.isComposing || e.keyCode === 229) return;
      if (e.ctrlKey || e.altKey || e.metaKey) { // teclado físico (Bluetooth)
        if (this.s.keyboard.down(e)) e.preventDefault();
        return;
      }
      if (e.key.length === 1) return; // llega por `input`
      const vk = VK[e.code] || VK[e.key];
      if (!vk || vk === VK.ShiftLeft) return;
      e.preventDefault();
      this.press(vk);
      this.resetText();
    });
    on(ime, 'keyup', (e) => { if (this.s.keyboard.up(e)) e.preventDefault(); });
    on(ime, 'focus', () => this.setTyping(true));
    on(ime, 'blur', () => { this.s.keyboard.releaseAll(); this.setTyping(false); });
  }

  openKeyboard() {
    if (!this.s.control) return;
    this.s.ime.blur(); // con el foco puesto y el teclado oculto, `focus` solo no lo muestra
    this.s.ime.focus({ preventScroll: true });
  }

  closeKeyboard() { this.s.ime.blur(); }

  setTyping(on) {
    if (this.typing === on || this.s.closed) return;
    this.typing = on;
    this.shown = false;
    $('viewer').classList.toggle('typing', on);
    if (on) {
      this.resetText();
      if (this.zoom <= 1.05) { this.autoZoom = true; this.zoomToCursor(TYPING_ZOOM); }
    } else {
      this.mods.clear();
      this.showMods();
      if (this.autoZoom) { this.autoZoom = false; this.zoomToCursor(1); }
    }
    this.s.fit();
  }

  /** El visor ocupa solo lo que queda a la vista arriba del teclado del teléfono. */
  bindViewport() {
    const vv = window.visualViewport;
    if (!vv) return;
    const st = $('viewer').style;
    let width = 0, full = 0;
    const update = () => {
      if (Math.abs(vv.width - width) > 1) { width = vv.width; full = 0; } // giró el teléfono
      full = Math.max(full, vv.height);
      st.setProperty('--vv-top', vv.offsetTop + 'px');
      st.setProperty('--vv-height', vv.height + 'px');
      if (!this.typing) return;
      const visible = full - vv.height > KEYBOARD_MIN;
      if (visible) this.shown = true;
      else if (this.shown) this.closeKeyboard(); // lo cerraron con «atrás»
    };
    this.s.on(vv, 'resize', update);
    this.s.on(vv, 'scroll', update);
    update();
  }

  close() {
    clearTimeout(this.hold);
    cancelAnimationFrame(this.frame);
    this.s.ime.value = '';
    this.s.ime.blur();
    this.s.canvas.style.transform = '';
    $('cursor').setAttribute('hidden', '');
    $('viewer').classList.remove('touch', 'typing');
  }
}
