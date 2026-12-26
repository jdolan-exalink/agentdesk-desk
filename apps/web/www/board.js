// Pizarra sobre la pantalla del equipo, como la del escritorio: lápiz, resaltador, flecha y
// rectángulo en 5 colores. Cada trazo terminado viaja como `WhiteboardStroke` (puntos
// normalizados 0..1) y el equipo lo dibuja encima de su pantalla para la persona; acá se
// dibuja en un canvas sobre la imagen.

const $ = (id) => document.getElementById(id);
const COLORS = [0xEF4444FF, 0xFACC15FF, 0x22C55EFF, 0x38BDF8FF, 0xFFFFFFFF];
const TOOLS = [['Pen', 'pencil', 'Lápiz'], ['Highlighter', 'highlighter', 'Resaltador'], ['Arrow', 'arrow', 'Flecha'], ['Rect', 'square', 'Rectángulo']];
const THICKNESS = 3.5;

const css = (rgba, alpha) => `rgba(${rgba >>> 24},${(rgba >>> 16) & 255},${(rgba >>> 8) & 255},${alpha ?? (rgba & 255) / 255})`;

export class Board {
  constructor(session) {
    this.s = session;
    this.active = false;
    this.tool = 'Pen';
    this.color = COLORS[0];
    this.strokes = [];
    this.cur = null;
    this.nextId = 1;
    this.canvas = $('board');
    this.ctx = this.canvas.getContext('2d');
    this.buildPalette();
    $('btn-board').onclick = () => this.toggle();
    $('btn-board').disabled = !session.control;
    const c = this.canvas;
    session.on(c, 'pointerdown', (e) => this.down(e));
    session.on(c, 'pointermove', (e) => this.move(e));
    session.on(c, 'pointerup', () => this.up());
    session.on(c, 'pointercancel', () => this.up());
  }

  buildPalette() {
    const pal = $('board-palette');
    pal.innerHTML = '';
    for (const [tool, icon, label] of TOOLS) {
      const b = Object.assign(document.createElement('button'), { type: 'button', className: 'icon', title: label });
      b.dataset.tool = tool;
      b.innerHTML = `<svg><use href="#i-${icon}"/></svg>`;
      b.onclick = () => { this.tool = tool; this.marks(); };
      pal.appendChild(b);
    }
    pal.appendChild(Object.assign(document.createElement('span'), { className: 'sep' }));
    for (const color of COLORS) {
      const b = Object.assign(document.createElement('button'), { type: 'button', className: 'swatch', title: 'Color' });
      b.dataset.color = color;
      b.style.setProperty('--c', css(color));
      b.onclick = () => { this.color = color; this.marks(); };
      pal.appendChild(b);
    }
    pal.appendChild(Object.assign(document.createElement('span'), { className: 'sep' }));
    const btn = (icon, label, fn) => {
      const b = Object.assign(document.createElement('button'), { type: 'button', className: 'icon', title: label });
      b.innerHTML = `<svg><use href="#i-${icon}"/></svg>`;
      b.onclick = fn;
      pal.appendChild(b);
      return b;
    };
    btn('undo', 'Deshacer', () => this.undo()).id = 'board-undo';
    btn('trash', 'Limpiar', () => this.clear(true)).id = 'board-clear';
    btn('x', 'Cerrar la pizarra', () => this.toggle(false)).id = 'board-close';
    this.marks();
  }

  marks() {
    for (const b of $('board-palette').querySelectorAll('[data-tool]')) b.classList.toggle('on', b.dataset.tool === this.tool);
    for (const b of $('board-palette').querySelectorAll('[data-color]')) b.classList.toggle('on', Number(b.dataset.color) === this.color);
  }

  send(msg) { this.s.send(this.s.core.control(JSON.stringify(msg))); }

  toggle(open = !this.active) {
    this.active = open;
    this.canvas.classList.toggle('on', open);
    $('board-palette').hidden = !open;
    $('btn-board').classList.toggle('on', open);
    // Igual que el escritorio: la capa del equipo queda visible mientras haya trazos.
    this.send({ WhiteboardToggle: { active: open || this.strokes.length > 0 } });
    this.fit();
    if (!open) this.s.focusInput();
  }

  /** El canvas de la pizarra copia la posición y el tamaño de la imagen del equipo. */
  fit() {
    const r = this.s.canvas.getBoundingClientRect();
    const stage = $('stage').getBoundingClientRect();
    const c = this.canvas;
    c.style.left = `${r.left - stage.left}px`;
    c.style.top = `${r.top - stage.top}px`;
    c.style.width = `${r.width}px`;
    c.style.height = `${r.height}px`;
    const dpr = devicePixelRatio || 1;
    if (c.width !== Math.round(r.width * dpr) || c.height !== Math.round(r.height * dpr)) {
      c.width = Math.round(r.width * dpr);
      c.height = Math.round(r.height * dpr);
    }
    this.draw();
  }

  norm(e) {
    const r = this.canvas.getBoundingClientRect();
    return [Math.min(1, Math.max(0, (e.clientX - r.left) / r.width)), Math.min(1, Math.max(0, (e.clientY - r.top) / r.height))];
  }

  down(e) {
    if (!this.active || e.button !== 0) return;
    this.canvas.setPointerCapture(e.pointerId);
    this.cur = { id: this.nextId++, tool: this.tool, color_rgba: this.color, thickness: THICKNESS, points: [this.norm(e)] };
    e.preventDefault();
  }

  move(e) {
    const st = this.cur;
    if (!st) return;
    const [x, y] = this.norm(e);
    if (st.tool === 'Pen' || st.tool === 'Highlighter') {
      const [px, py] = st.points[st.points.length - 1];
      if (Math.abs(px - x) > 0.003 || Math.abs(py - y) > 0.003) st.points.push([x, y]);
    } else st.points[1] = [x, y];
    this.draw();
  }

  up() {
    const st = this.cur;
    this.cur = null;
    if (!st || !st.points.length) return;
    if ((st.tool === 'Arrow' || st.tool === 'Rect') && st.points.length < 2) { this.draw(); return; }
    this.strokes.push(st);
    this.send({ WhiteboardStroke: st });
    this.draw();
  }

  undo() {
    if (!this.strokes.length) return;
    this.strokes.pop();
    this.send('WhiteboardUndo');
    this.draw();
  }

  clear(tell) {
    this.strokes = [];
    this.cur = null;
    if (tell) this.send('WhiteboardClear');
    this.draw();
  }

  draw() {
    const { ctx, canvas: c } = this;
    ctx.clearRect(0, 0, c.width, c.height);
    const dpr = devicePixelRatio || 1;
    for (const st of this.cur ? [...this.strokes, this.cur] : this.strokes) {
      const P = st.points.map(([x, y]) => [x * c.width, y * c.height]);
      const hl = st.tool === 'Highlighter';
      ctx.lineWidth = (hl ? Math.max(12, st.thickness * 2.8) : Math.max(2.5, st.thickness)) * dpr;
      ctx.strokeStyle = css(st.color_rgba, hl ? 0x6e / 255 : undefined);
      ctx.lineCap = 'round';
      ctx.lineJoin = 'round';
      ctx.beginPath();
      if (st.tool === 'Rect' && P.length > 1) {
        const [[x0, y0], [x1, y1]] = [P[0], P[P.length - 1]];
        ctx.rect(Math.min(x0, x1), Math.min(y0, y1), Math.abs(x1 - x0), Math.abs(y1 - y0));
      } else if (st.tool === 'Arrow' && P.length > 1) {
        const [[x0, y0], [x1, y1]] = [P[0], P[P.length - 1]];
        ctx.moveTo(x0, y0);
        ctx.lineTo(x1, y1);
        const ang = Math.atan2(y1 - y0, x1 - x0), head = Math.max(16 * dpr, ctx.lineWidth * 4.5);
        for (const sgn of [-1, 1]) {
          const ha = ang + Math.PI - sgn * 0.52;
          ctx.moveTo(x1, y1);
          ctx.lineTo(x1 + Math.cos(ha) * head, y1 + Math.sin(ha) * head);
        }
      } else {
        ctx.moveTo(...P[0]);
        if (P.length === 1) ctx.lineTo(P[0][0] + 0.1, P[0][1]);
        for (const p of P.slice(1)) ctx.lineTo(...p);
      }
      ctx.stroke();
    }
  }

  close() {
    this.active = false;
    this.strokes = [];
    this.canvas.classList.remove('on');
    $('board-palette').hidden = true;
    $('btn-board').classList.remove('on');
    this.draw();
  }
}
