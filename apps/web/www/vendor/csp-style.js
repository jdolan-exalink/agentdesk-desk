// La política de seguridad del cliente web no deja usar <style> en línea (style-src 'self').
// xterm.js arma sus estilos con elementos <style>: acá esos elementos escriben en una hoja de
// estilos construida (CSSStyleSheet), que sí está permitida. Se carga antes que xterm.js.
(() => {
  if (window.__agentdeskCspStyle || typeof CSSStyleSheet === 'undefined' || !('adoptedStyleSheets' in Document.prototype)) return;
  window.__agentdeskCspStyle = true;
  const create = Document.prototype.createElement;
  Document.prototype.createElement = function (tag, opts) {
    const el = create.call(this, tag, opts);
    if (String(tag).toLowerCase() !== 'style') return el;
    const sheet = new CSSStyleSheet();
    let text = '';
    document.adoptedStyleSheets = [...document.adoptedStyleSheets, sheet];
    Object.defineProperty(el, 'textContent', {
      configurable: true,
      get() { return text; },
      set(v) { text = String(v ?? ''); try { sheet.replaceSync(text); } catch { /* regla inválida */ } },
    });
    const remove = el.remove.bind(el);
    el.remove = () => { document.adoptedStyleSheets = document.adoptedStyleSheets.filter((s) => s !== sheet); remove(); };
    return el;
  };
})();
