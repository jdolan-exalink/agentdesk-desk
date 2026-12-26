// Aviso de pantalla negra: el equipo está bloqueado, con el monitor apagado o no pudo capturar.
// En lugar de dejar el visor en negro dice qué pasa y ofrece despertarlo o reconectar.

const $ = (id) => document.getElementById(id);
const EVERY_MS = 1500, DARK = 12;

/** Aviso técnico del agente cuando Windows está en la pantalla de bloqueo o de inicio de sesión. */
export const isLockNotice = (sender, text) => sender === 'AgentDesk' && /«Winlogon»|pantalla bloqueada/i.test(text);

export class BlackWatch {
  /** `s`: Session. `reconnect`: función o null si no se puede reconectar sola. */
  constructor(s, { reconnect }) {
    this.s = s;
    this.locked = false;
    this.count = 0;
    this.small = Object.assign(document.createElement('canvas'), { width: 48, height: 27 });
    this.ctx = this.small.getContext('2d', { willReadFrequently: true });
    this.timer = setInterval(() => this.check(), EVERY_MS);
    $('black-wake').onclick = () => this.wake();
    $('black-wake').hidden = !s.control;
    $('black-reconnect').onclick = reconnect;
    $('black-reconnect').hidden = !reconnect;
    $('black-close').onclick = () => { this.dismissed = true; this.show(false); };
  }

  lockNotice() {
    this.locked = true;
    if (this.s.hasImage && !this.isBlack()) this.s.ui.toast('🔒 Windows está bloqueado: entrá con la contraseña de Windows.');
  }

  isBlack() {
    this.ctx.drawImage(this.s.canvas, 0, 0, this.small.width, this.small.height);
    const d = this.ctx.getImageData(0, 0, this.small.width, this.small.height).data;
    for (let i = 0; i < d.length; i += 4) if (d[i] > DARK || d[i + 1] > DARK || d[i + 2] > DARK) return false;
    return true;
  }

  check() {
    if (!this.s.hasImage || document.hidden) return;
    if (!this.isBlack()) {
      this.count = 0;
      this.dismissed = false;
      this.show(false);
      return;
    }
    this.count++;
    if (this.count === 1) this.s.send(this.s.core.keyframe());
    if (this.count >= 2 && !this.dismissed) this.show(true);
  }

  show(on) {
    $('black').hidden = !on;
    if (!on) return;
    $('black-title').textContent = this.locked ? 'Windows está bloqueado' : 'La pantalla del equipo está en negro';
    $('black-text').textContent = this.locked
      ? 'Despertá la pantalla y entrá con la contraseña de Windows.'
      : 'Puede tener el monitor apagado o estar bloqueado.';
  }

  /** Mueve el mouse y toca Shift: prende el monitor y levanta la pantalla de bloqueo sin escribir nada. */
  wake() {
    const { core } = this.s;
    for (const x of [0.4, 0.6, 0.5]) this.s.send(core.mouse_move(x, 0.5));
    this.s.send(core.key(0x10, true));
    this.s.send(core.key(0x10, false));
    this.s.send(core.keyframe());
  }

  close() {
    clearInterval(this.timer);
    $('black').hidden = true;
  }
}
