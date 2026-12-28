// Entrar a Windows con el usuario y la contraseña guardados en la cuenta para este equipo.
//
// El equipo avisa cuando está en la pantalla de bloqueo o de inicio de sesión (`winlogon-state`)
// y es él quien escribe: acá solo se muestra el botón 🔑 y se le mandan los datos por el canal
// cifrado cuando se toca. Un toque es un intento: nunca se reintenta solo, porque una contraseña
// vieja repetida puede bloquear la cuenta de Windows.

const $ = (id) => document.getElementById(id);
const FAILED = {
  not_logon: 'El equipo ya no está en la pantalla de inicio de sesión: no se escribió nada.',
  not_allowed: 'En este momento AgentDesk no puede escribir en esa pantalla: no se escribió nada.',
  no_secure_attention: 'Windows pide Ctrl+Alt+Supr y no lo aceptó por software: no se escribió nada. Puede bloquearlo una directiva del dominio.',
  busy: 'Ya se está intentando entrar.',
};
// El equipo espera hasta 25 s a que Windows abra la sesión; pasado esto, la respuesta se perdió.
const WAIT_MS = 40000;

export class Logon {
  /** `s`: Session. `deviceId`: null si se conectó por ID (sin equipo de la cuenta no hay dónde guardar). */
  constructor(s, { api, toast, deviceId, confirm }) {
    Object.assign(this, { s, api, toast, confirm });
    this.path = deviceId && s.control ? `devices/${deviceId}/windows-credential` : null;
    this.state = null;
    this.saved = null;
    this.available = false;
    this.busy = false;
    // «Entrar solo al conectar»: un intento por conexión, solo si Windows ya pedía la contraseña al llegar.
    this.arriving = true;
    this.auto = false; // el intento en curso lo hizo solo
    $('logon').onclick = () => (this.saved ? this.signIn() : this.edit());
    $('logon-edit').onclick = () => this.edit();
    this.render();
    if (this.path) this.load();
  }

  async load() {
    try {
      this.saved = await this.api(this.path);
      this.available = true;
    } catch { this.available = false; } // servidor viejo o sin permiso: no se ofrece
    this.render();
    this.arrive();
  }

  /** Al llegar: entra solo si está elegido. Si después bloquean la sesión, ya no. */
  arrive() {
    if (!this.arriving || !this.state) return;
    if (this.state.screen === 'desktop') { this.arriving = false; return; }
    if (!this.available || !this.waiting) return;
    this.arriving = false;
    if (!this.saved || !this.saved.auto_sign_in) return;
    if (this.saved.auto_paused) return this.toast('Entrar solo está en pausa: la última vez Windows no abrió la sesión. Entrá con 🔑 o corregí la contraseña.', true);
    this.signIn(false, true);
  }

  /** Windows abrió la sesión o no se escribió nada: la próxima conexión puede volver a entrar sola. */
  async rearm() {
    try {
      await this.api(`${this.path}/rearm`, { method: 'POST' });
      if (this.saved) this.saved.auto_paused = false;
    } catch { /* queda en pausa: es lo seguro */ }
  }

  hello() { if (this.path) this.send('winlogon-hello'); }

  send(action, data = null) {
    this.s.send(this.s.core.control(JSON.stringify({ SessionAction: { action, target_user: data && JSON.stringify(data), delay_secs: null } })));
  }

  onMessage(action, json) {
    let v;
    try { v = JSON.parse(json); } catch { return; }
    if (action === 'winlogon-state') {
      this.state = v;
      this.s.black.locked = v.screen !== 'desktop';
      this.render();
      this.arrive();
    } else if (action === 'winlogon-result') this.result(v);
  }

  get waiting() { return Boolean(this.state && this.state.screen !== 'desktop' && this.state.can_type); }

  render() {
    $('logon-bar').hidden = !(this.available && this.waiting);
    $('logon').disabled = this.busy;
    $('logon-edit').hidden = !this.saved;
    $('logon-text').textContent = this.busy ? 'Entrando…' : this.saved ? `Entrar como ${this.saved.username}` : 'Guardar usuario de Windows';
  }

  setBusy(on) {
    this.busy = on;
    clearTimeout(this.timer);
    if (on) this.timer = setTimeout(() => { this.setBusy(false); this.toast('El equipo no contestó. Mirá la pantalla antes de probar de nuevo.', true); }, WAIT_MS);
    this.render();
  }

  async signIn(force = false, auto = false) {
    if (this.busy) return;
    this.arriving = false;
    this.auto = auto;
    this.changed = false;
    this.setBusy(true);
    try {
      const { username, password } = await this.api(`${this.path}/use`, { method: 'POST', body: { auto } });
      if (auto) this.saved.auto_paused = true;
      if (!this.s.closed) this.send('winlogon-signin', { username, password, force });
    } catch (e) {
      this.setBusy(false);
      this.toast(`No se pudo leer la contraseña guardada: ${e.message}`, true);
    }
    this.s.focusInput();
  }

  result({ outcome, user }) {
    this.setBusy(false);
    const auto = this.auto;
    this.auto = false;
    if (outcome === 'ok' ? auto || (this.saved && this.saved.auto_paused) : auto && outcome !== 'rejected') this.rearm();
    if (outcome === 'ok') return this.toast('Sesión de Windows iniciada.');
    if (outcome === 'rejected') {
      if (this.changed) return this.toast('Ya podés probar con la nueva contraseña.');
      // No se tapa lo que se está escribiendo para corregirla.
      if ($('logon-dialog').open) return this.toast('Windows no abrió la sesión con la contraseña guardada.', true);
      return this.confirm('Windows no abrió la sesión',
        'Mirá qué dice la pantalla antes de probar de nuevo. Si guardaste mal la contraseña o cambió, corregila.' + (auto ? ' Entrar solo queda en pausa hasta entonces.' : ''),
        'Cambiar contraseña', () => this.edit());
    }
    if (outcome !== 'other_user') return this.toast(FAILED[outcome] || 'No se pudo entrar.', true);
    const mine = this.saved ? this.saved.username : 'el usuario guardado';
    this.confirm('La pantalla muestra a otro usuario',
      `Windows está pidiendo la contraseña de ${user || 'un usuario que no se pudo leer'} y guardaste la de ${mine}. Si no son la misma cuenta, cancelá y elegí «Otro usuario» en la pantalla.`,
      'Escribir igual', () => this.signIn(true));
  }

  /** Agregar, cambiar o borrar lo guardado. La contraseña guardada nunca se muestra. */
  edit() {
    const dlg = $('logon-dialog'), had = this.saved;
    this.arriving = false;
    // Un servidor anterior no conoce la opción: con algo guardado se nota porque no la informa.
    const knowsAuto = !had || had.auto_sign_in !== undefined;
    $('logon-auto-row').hidden = !knowsAuto;
    $('logon-auto').checked = Boolean(had && had.auto_sign_in);
    $('logon-user').value = had ? had.username : (this.state && this.state.user) || '';
    $('logon-pass').value = '';
    $('logon-pass').placeholder = had ? '●●●●●●●● guardada' : '';
    $('logon-pass').required = !had;
    $('logon-forget').hidden = !had;
    $('logon-ok').textContent = this.waiting && !this.busy ? 'Guardar y entrar' : 'Guardar';
    dlg.returnValue = '';
    dlg.onclose = async () => {
      const username = $('logon-user').value.trim(), password = $('logon-pass').value;
      $('logon-pass').value = '';
      try {
        if (dlg.returnValue === 'forget') {
          await this.api(this.path, { method: 'DELETE' });
          this.saved = null;
          this.toast('Usuario y contraseña de Windows borrados.');
        } else if (dlg.returnValue === 'ok') {
          this.saved = await this.api(this.path, { method: 'PUT', body: { username, password: password || null, ...(knowsAuto && { auto_sign_in: $('logon-auto').checked }) } });
          if (this.busy) {
            this.changed = true;
            this.toast('Guardada. Cuando termine el intento anterior, tocá «Entrar».');
          } else if (this.waiting) this.signIn();
          else this.toast('Guardados en tu cuenta. El botón 🔑 aparece cuando Windows pida la contraseña.');
        }
      } catch (e) { this.toast(`No se guardó: ${e.message}`, true); }
      this.render();
      if (!this.s.closed) this.s.focusInput();
    };
    dlg.showModal();
    (had || $('logon-user').value ? $('logon-pass') : $('logon-user')).focus();
  }

  close() {
    clearTimeout(this.timer);
    $('logon-bar').hidden = true;
    if ($('logon-dialog').open) $('logon-dialog').close('cancel');
  }
}
