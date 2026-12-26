// Teclado del navegador → teclas virtuales de Windows (VK_*), que es lo que entiende
// `InputEvent::Key` en todos los equipos (agent-host las traduce en macOS y Linux).
//
// Regla: el texto imprimible viaja como carácter Unicode (respeta acentos, AltGr y la
// distribución local). Las combinaciones (Ctrl+C, Alt+F4, flechas, F1...) viajan como
// teclas, con sus modificadores. Los modificadores se mandan recién cuando hacen falta,
// así AltGr+Q (@) no llega al remoto como Ctrl+Alt+@.

export const VK = {
  Backspace: 0x08, Tab: 0x09, Enter: 0x0d, NumpadEnter: 0x0d, Pause: 0x13, CapsLock: 0x14,
  Escape: 0x1b, Space: 0x20, PageUp: 0x21, PageDown: 0x22, End: 0x23, Home: 0x24,
  ArrowLeft: 0x25, ArrowUp: 0x26, ArrowRight: 0x27, ArrowDown: 0x28, PrintScreen: 0x2c,
  Insert: 0x2d, Delete: 0x2e, MetaLeft: 0x5b, MetaRight: 0x5c, ContextMenu: 0x5d,
  NumpadMultiply: 0x6a, NumpadAdd: 0x6b, NumpadSubtract: 0x6d, NumpadDecimal: 0x6e,
  NumpadDivide: 0x6f, NumLock: 0x90, ScrollLock: 0x91, Semicolon: 0xba, Equal: 0xbb,
  Comma: 0xbc, Minus: 0xbd, Period: 0xbe, Slash: 0xbf, Backquote: 0xc0, BracketLeft: 0xdb,
  Backslash: 0xdc, BracketRight: 0xdd, Quote: 0xde, IntlBackslash: 0xe2,
  ShiftLeft: 0x10, ShiftRight: 0x10, ControlLeft: 0x11, ControlRight: 0x11,
  AltLeft: 0x12, AltRight: 0x12,
};
for (let i = 0; i < 26; i++) VK['Key' + String.fromCharCode(65 + i)] = 0x41 + i;
for (let i = 0; i < 10; i++) { VK['Digit' + i] = 0x30 + i; VK['Numpad' + i] = 0x60 + i; }
for (let i = 1; i <= 24; i++) VK['F' + i] = 0x6f + i;

const MODS = { Shift: 0x10, Control: 0x11, Alt: 0x12, Meta: 0x5b };
const MOD_CODES = {
  ShiftLeft: 'Shift', ShiftRight: 'Shift', ControlLeft: 'Control', ControlRight: 'Control',
  AltLeft: 'Alt', AltRight: 'Alt', MetaLeft: 'Meta', MetaRight: 'Meta',
};

export class Keyboard {
  /** `send(kind, value, pressed)`: kind = 'key' (vk) o 'text' (string). */
  constructor(send) {
    this.send = send;
    this.held = new Map();      // code -> vk enviado (tecla no modificadora)
    this.sentMods = new Set();  // modificadores que el remoto tiene apretados
    this.metaAlone = false;
  }

  syncMods(e) {
    const altGr = e.getModifierState && e.getModifierState('AltGraph');
    const want = new Set();
    if (e.shiftKey) want.add('Shift');
    if (e.ctrlKey && !altGr) want.add('Control');
    if (e.altKey && !altGr) want.add('Alt');
    if (e.metaKey) want.add('Meta');
    for (const m of [...this.sentMods]) if (!want.has(m)) { this.send('key', MODS[m], false); this.sentMods.delete(m); }
    for (const m of want) if (!this.sentMods.has(m)) { this.send('key', MODS[m], true); this.sentMods.add(m); }
  }

  down(e) {
    const mod = MOD_CODES[e.code];
    if (mod) { this.metaAlone = mod === 'Meta'; return true; }
    this.metaAlone = false;
    const altGr = e.getModifierState && e.getModifierState('AltGraph');
    const combo = (e.ctrlKey || e.altKey || e.metaKey) && !altGr;
    if (e.key && [...e.key].length === 1 && !combo) {
      // Texto: el remoto escribe el carácter tal cual, sin importar su distribución.
      for (const m of [...this.sentMods]) { this.send('key', MODS[m], false); this.sentMods.delete(m); }
      this.send('text', e.key);
      return true;
    }
    if (e.key === 'Dead') return false; // acento a medio componer: llega en el próximo carácter
    const vk = VK[e.code];
    if (!vk) return false;
    this.syncMods(e);
    this.held.set(e.code, vk);
    this.send('key', vk, true);
    return true;
  }

  up(e) {
    const mod = MOD_CODES[e.code];
    if (mod) {
      if (mod === 'Meta' && this.metaAlone && !this.sentMods.has('Meta')) {
        // Tecla Windows sola: abre el menú Inicio del remoto.
        this.send('key', MODS.Meta, true);
        this.send('key', MODS.Meta, false);
      } else if (this.sentMods.has(mod)) {
        this.send('key', MODS[mod], false);
        this.sentMods.delete(mod);
      }
      this.metaAlone = false;
      return true;
    }
    const vk = this.held.get(e.code);
    if (vk === undefined) return false;
    this.held.delete(e.code);
    this.send('key', vk, false);
    return true;
  }

  /** Suelta todo en el remoto (la ventana perdió el foco con teclas apretadas). */
  releaseAll() {
    for (const vk of this.held.values()) this.send('key', vk, false);
    this.held.clear();
    for (const m of this.sentMods) this.send('key', MODS[m], false);
    this.sentMods.clear();
    this.metaAlone = false;
  }
}
