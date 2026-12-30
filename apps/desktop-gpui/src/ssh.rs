//! Servidores Linux: SSH por el relay y comando de instalación del agente.
//!
//! SSH: el servidor abre una sesión de relay de tipo túnel y le pide al agente
//! que se una como host (conecta 127.0.0.1:22 del servidor). Acá escuchamos en
//! 127.0.0.1:<puerto libre>, nos unimos al relay como visor y abrimos la
//! terminal con `ssh -p <puerto> usuario@127.0.0.1`. Funciona detrás de NAT y
//! sin abrir puertos; el tráfico SSH ya va cifrado de punta a punta.

use crate::ai_config::{drop_btn, drop_float, drop_item, drop_list, field_label};
use crate::theme::Palette;
use crate::ui::*;
use crate::Client;
use agentdesk_protocol::{AgentInstallRequest, AgentInstallResponse, SshTunnelResponse};
use futures_util::{SinkExt, StreamExt};
use gpui_kit::assets::IconName;
use gpui_kit::base::StyledExt;
use gpui_kit::component::input::Input;
use gpui_kit::component::Icon;
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio_tungstenite::tungstenite::Message;
use uuid::Uuid;

fn ws_base(server: &str) -> String {
    if let Some(rest) = server.strip_prefix("https://") {
        format!("wss://{rest}")
    } else if let Some(rest) = server.strip_prefix("http://") {
        format!("ws://{rest}")
    } else {
        server.to_string()
    }
}

/// Usuario SSH válido (sin espacios ni caracteres de shell).
pub fn valid_ssh_user(u: &str) -> bool {
    !u.is_empty() && u.len() <= 32 && u.chars().all(|c| c.is_ascii_alphanumeric() || "._-".contains(c))
}

/// Escucha en 127.0.0.1:0 y, cuando el cliente SSH se conecta, lo une al relay.
/// Al terminar, `on_end` corre en el hilo del túnel.
fn spawn_tunnel(ws_url: String, on_end: impl FnOnce() + Send + 'static) -> anyhow::Result<u16> {
    let listener = std::net::TcpListener::bind("127.0.0.1:0")?;
    listener.set_nonblocking(true)?;
    let port = listener.local_addr()?.port();
    std::thread::Builder::new().name("ssh-tunnel".into()).spawn(move || {
        let rt = match tokio::runtime::Builder::new_current_thread().enable_all().build() {
            Ok(rt) => rt,
            Err(_) => return on_end(),
        };
        let _ = rt.block_on(async move {
            let l = tokio::net::TcpListener::from_std(listener)?;
            // La terminal tarda un poco en abrir; si nadie se conecta, se cierra.
            let (tcp, _) = tokio::time::timeout(Duration::from_secs(120), l.accept()).await??;
            drop(l);
            let _ = tcp.set_nodelay(true);
            let (ws, _) = agentdesk_transport::connect_ws(ws_url.as_str()).await?;
            let (mut wtx, mut wrx) = ws.split();
            let (mut tr, mut tw) = tcp.into_split();
            let up = async move {
                let mut buf = vec![0u8; 32 * 1024];
                loop {
                    let n = tr.read(&mut buf).await?;
                    if n == 0 {
                        break;
                    }
                    wtx.send(Message::Binary(buf[..n].to_vec().into())).await?;
                }
                let _ = wtx.send(Message::Close(None)).await;
                anyhow::Ok(())
            };
            let down = async move {
                while let Some(m) = wrx.next().await {
                    match m? {
                        Message::Binary(b) => tw.write_all(&b).await?,
                        Message::Close(_) => break,
                        _ => {}
                    }
                }
                let _ = tw.shutdown().await;
                anyhow::Ok(())
            };
            tokio::select! { r = up => r?, r = down => r? }
            anyhow::Ok(())
        });
        on_end();
    })?;
    Ok(port)
}

/// Abre una terminal con el cliente OpenSSH de Windows apuntando al túnel.
fn open_terminal(port: u16, user: &str, code: &str, title: &str) -> anyhow::Result<()> {
    let ssh_args = vec![
        "-p".to_string(),
        port.to_string(),
        "-o".into(),
        format!("HostKeyAlias=agentdesk-{code}"),
        "-o".into(),
        "ServerAliveInterval=30".into(),
        format!("{user}@127.0.0.1"),
    ];
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        let has = |exe: &str| {
            std::process::Command::new("where")
                .arg(exe)
                .creation_flags(CREATE_NO_WINDOW)
                .output()
                .is_ok_and(|o| o.status.success())
        };
        if !has("ssh") {
            anyhow::bail!("falta el cliente SSH de Windows (Configuración › Aplicaciones › Características opcionales › Cliente OpenSSH)");
        }
        // Preferimos WezTerm (GPU, copiar/pegar, pestañas) y si no Windows Terminal.
        if has("wezterm") {
            std::process::Command::new("wezterm")
                .args(["start", "--", "ssh"])
                .args(&ssh_args)
                .creation_flags(CREATE_NO_WINDOW)
                .spawn()?;
        } else if has("wt") {
            std::process::Command::new("wt")
                .args(["-w", "new", "--title", title, "ssh"])
                .args(&ssh_args)
                .creation_flags(CREATE_NO_WINDOW)
                .spawn()?;
        } else {
            std::process::Command::new("cmd")
                .args(["/C", "start", title, "ssh"])
                .args(&ssh_args)
                .creation_flags(CREATE_NO_WINDOW)
                .spawn()?;
        }
        Ok(())
    }
    #[cfg(target_os = "macos")]
    {
        let _ = title;
        let has_wezterm = std::process::Command::new("which")
            .arg("wezterm")
            .output()
            .is_ok_and(|o| o.status.success());
        if has_wezterm {
            std::process::Command::new("wezterm")
                .args(["start", "--", "ssh"])
                .args(&ssh_args)
                .spawn()?;
        } else {
            let sq = |s: &str| format!("'{}'", s.replace('\'', "'\\''"));
            let shell_cmd = std::iter::once("ssh".to_string())
                .chain(ssh_args.iter().map(|a| sq(a)))
                .collect::<Vec<_>>()
                .join(" ");
            let as_cmd = shell_cmd.replace('\\', "\\\\").replace('"', "\\\"");
            std::process::Command::new("osascript")
                .args([
                    "-e",
                    "tell application \"Terminal\"",
                    "-e",
                    &format!("do script \"{as_cmd}\""),
                    "-e",
                    "activate",
                    "-e",
                    "end tell",
                ])
                .spawn()?;
        }
        Ok(())
    }
    #[cfg(all(not(windows), not(target_os = "macos")))]
    {
        let _ = title;
        std::process::Command::new("x-terminal-emulator").arg("-e").arg("ssh").args(&ssh_args).spawn()?;
        Ok(())
    }
}

/// Usuario SSH guardado en el servidor (la contraseña nunca viaja en la lista).
#[derive(Debug, Clone, serde::Deserialize)]
pub struct SshCred {
    pub username: String,
    #[serde(default)]
    pub has_password: bool,
}

impl Client {
    pub fn open_ssh_prompt(&mut self, device_id: Uuid, window: &mut Window, cx: &mut Context<Self>) {
        let Some(d) = self.devices.iter().find(|d| d.id == device_id).cloned() else { return };
        let user = self.cfg.ssh_users.get(&device_id.to_string()).cloned().unwrap_or_else(|| "root".into());
        self.ssh_user_in = cx.new(|cx| {
            gpui_kit::component::input::InputState::new(window, cx)
                .placeholder("usuario (ej. root)")
                .default_value(user)
        });
        self.ssh_status.clear();
        self.ssh_prompt = Some((device_id, d.hostname));
        self.load_ssh_creds(device_id, cx);
        cx.notify();
    }

    /// Trae los usuarios guardados de este servidor (de este técnico).
    pub fn load_ssh_creds(&mut self, device_id: Uuid, cx: &mut Context<Self>) {
        self.ssh_creds.clear();
        let Some(tok) = self.auth.as_ref().map(|a| a.token.clone()) else { return };
        let base = self.base_url(cx);
        cx.spawn(async move |this, cx| {
            let list = cx.background_executor().spawn(async move { fetch_ssh_creds(&base, &tok, device_id) }).await;
            this.update(cx, |this, cx| {
                if this.ssh_prompt.as_ref().is_some_and(|(id, _)| *id == device_id) {
                    this.ssh_creds = list.unwrap_or_default();
                    cx.notify();
                }
            })
            .ok();
        })
        .detach();
    }

    fn ssh_cred(&self, user: &str) -> Option<&SshCred> {
        self.ssh_creds.iter().find(|c| c.username == user)
    }

    fn forget_ssh_cred(&mut self, user: String, cx: &mut Context<Self>) {
        let Some((device_id, _)) = self.ssh_prompt.clone() else { return };
        let Some(tok) = self.auth.as_ref().map(|a| a.token.clone()) else { return };
        let base = self.base_url(cx);
        self.ssh_creds.retain(|c| c.username != user);
        cx.notify();
        std::thread::spawn(move || {
            let _ = reqwest::blocking::Client::new()
                .delete(format!("{base}/api/v1/devices/{device_id}/ssh-credentials/{user}"))
                .bearer_auth(tok)
                .send();
        });
    }
}

/// Usuarios SSH guardados de un servidor (sin las contraseñas). `None` si no se pudo consultar.
fn fetch_ssh_creds(base: &str, tok: &str, device_id: Uuid) -> Option<Vec<SshCred>> {
    reqwest::blocking::Client::builder()
        .timeout(Duration::from_secs(10))
        .build()
        .ok()?
        .get(format!("{base}/api/v1/devices/{device_id}/ssh-credentials"))
        .bearer_auth(tok)
        .send()
        .ok()
        .filter(|r| r.status().is_success())?
        .json::<Vec<SshCred>>()
        .ok()
}

/// Con qué usuario entrar directo: el último usado si tiene contraseña guardada o, si no, el
/// único que la tiene. Con varios para elegir (o ninguno) no se adivina: va el diálogo.
fn saved_ssh_user(last: Option<&str>, creds: &[SshCred]) -> Option<String> {
    let mut with_pw = creds.iter().filter(|c| c.has_password && valid_ssh_user(&c.username)).map(|c| c.username.as_str());
    if let Some(u) = last.filter(|u| with_pw.clone().any(|w| w == *u)) {
        return Some(u.to_string());
    }
    let only = with_pw.next()?;
    with_pw.next().is_none().then(|| only.to_string())
}

/// Guarda (o actualiza) un usuario SSH en el servidor; con contraseña, cifrada.
fn save_ssh_cred(base: &str, tok: &str, device_id: Uuid, user: &str, password: Option<&str>) {
    let _ = reqwest::blocking::Client::builder()
        .timeout(Duration::from_secs(15))
        .build()
        .and_then(|c| {
            c.put(format!("{base}/api/v1/devices/{device_id}/ssh-credentials"))
                .bearer_auth(tok)
                .json(&serde_json::json!({ "username": user, "password": password }))
                .send()
        });
}

/// Huellas SSH conocidas (código del equipo → SHA256), en su propio archivo.
fn known_hosts_path() -> std::path::PathBuf {
    crate::config::DesktopConfig::config_path().with_file_name("ssh_known_hosts.json")
}

pub fn known_fingerprint(code: &str) -> Option<String> {
    let raw = std::fs::read_to_string(known_hosts_path()).ok()?;
    let map: std::collections::HashMap<String, String> = serde_json::from_str(&raw).ok()?;
    map.get(code).cloned()
}

pub fn remember_fingerprint(code: &str, fp: &str) {
    let path = known_hosts_path();
    let mut map: std::collections::HashMap<String, String> = std::fs::read_to_string(&path)
        .ok()
        .and_then(|r| serde_json::from_str(&r).ok())
        .unwrap_or_default();
    map.insert(code.to_string(), fp.to_string());
    if let Ok(txt) = serde_json::to_string_pretty(&map) {
        let _ = std::fs::write(path, txt);
    }
}

impl Client {
    /// Contraseña de acceso de AgentDesk para abrir SSH en un servidor: la escrita en el
    /// diálogo (y se guarda cifrada si el túnel la acepta) o, vacía, la guardada.
    /// Devuelve la contraseña y si es nueva (escrita ahora).
    fn ssh_device_password(&self, device_id: Uuid, cx: &App) -> (Option<String>, bool) {
        let typed = self.ssh_pw_in.read(cx).value().trim().to_string();
        if typed.is_empty() {
            (self.cfg.device_password(device_id), false)
        } else {
            (Some(typed), true)
        }
    }

    /// Abre la terminal SSH integrada como pestaña (la opción por defecto).
    fn start_ssh_tab(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some((device_id, hostname)) = self.ssh_prompt.clone() else { return };
        let Some(auth) = &self.auth else { return };
        let token = auth.token.clone();
        let user = self.ssh_user_in.read(cx).value().trim().to_string();
        if !valid_ssh_user(&user) {
            self.ssh_status = "Usuario inválido (solo letras, números, punto, guion y guion bajo).".into();
            cx.notify();
            return;
        }
        self.cfg.ssh_users.insert(device_id.to_string(), user.clone());
        let _ = self.cfg.save(&self.config_path);
        let base = self.base_url(cx);
        let code = self.devices.iter().find(|d| d.id == device_id).map(|d| d.public_code.clone()).unwrap_or_default();
        let typed = self.ssh_linux_pw_in.read(cx).value().to_string();
        let saved = self.ssh_cred(&user).is_some_and(|c| c.has_password);
        let remember = self.ssh_remember;
        let (b2, t2) = (base.clone(), token.clone());
        let on_ok: std::sync::Arc<dyn Fn(String, String) + Send + Sync> = std::sync::Arc::new(move |u: String, pw: String| {
            let (b, t) = (b2.clone(), t2.clone());
            std::thread::spawn(move || save_ssh_cred(&b, &t, device_id, &u, Some(&pw)));
        });
        let (dev_pw, dev_pw_new) = self.ssh_device_password(device_id, cx);
        self.ssh_pw_in.update(cx, |st, cx| st.set_value("", window, cx));
        let mut launch = crate::ssh_term::SshLaunch {
            device_id,
            tab_label: self.ssh_tab_name(device_id, &hostname),
            hostname: self.agenda_alias(device_id).unwrap_or(hostname),
            public_code: code.clone(),
            user: user.clone(),
            device_password: dev_pw,
            save_device_password: dev_pw_new,
            server_url: base.clone(),
            auth_token: token.clone(),
            dark: self.dark,
            known_fingerprint: known_fingerprint(&code),
            on_fingerprint: std::sync::Arc::new(|code: String, fp: String| remember_fingerprint(&code, &fp)),
            password: None,
            remember,
            on_password_ok: Some(on_ok),
            direct_addr: None,
            persist_key: None,
            persist: Default::default(),
            client: Some(cx.entity().downgrade()),
            initial_services: Vec::new(),
            open_files: false,
            command: None,
            sftp_command: None,
            pve_guest: None,
        };
        // El diálogo se cierra ya y la contraseña de la cuenta no queda en memoria del formulario.
        self.ssh_prompt = None;
        self.ssh_status.clear();
        self.ssh_linux_pw_in.update(cx, |st, cx| st.set_value("", window, cx));
        // El usuario queda en la lista del servidor aunque no se guarde la contraseña.
        if self.ssh_cred(&user).is_none() {
            let (b, t, u) = (base.clone(), token.clone(), user.clone());
            std::thread::spawn(move || save_ssh_cred(&b, &t, device_id, &u, None));
        }
        if !typed.is_empty() {
            launch.password = Some(typed);
            self.open_ssh_tab(launch, cx);
        } else if saved {
            // Contraseña guardada: se pide al servidor y se abre la pestaña con ella.
            self.connect_status = format!("Abriendo SSH como {user}…");
            cx.spawn(async move |this, cx| {
                let pw = cx
                    .background_executor()
                    .spawn(async move {
                        reqwest::blocking::Client::builder()
                            .timeout(Duration::from_secs(15))
                            .build()
                            .ok()?
                            .post(format!("{base}/api/v1/devices/{device_id}/ssh-credentials/reveal"))
                            .bearer_auth(token)
                            .json(&serde_json::json!({ "username": user }))
                            .send()
                            .ok()
                            .filter(|r| r.status().is_success())?
                            .json::<serde_json::Value>()
                            .ok()?
                            .get("password")?
                            .as_str()
                            .map(str::to_string)
                    })
                    .await;
                this.update(cx, |this, cx| {
                    // La guardada no se vuelve a guardar; si no se pudo leer, la pestaña la pide.
                    launch.remember = pw.is_none();
                    launch.password = pw;
                    this.connect_status.clear();
                    this.open_ssh_tab(launch, cx);
                    cx.notify();
                })
                .ok();
            })
            .detach();
        } else {
            self.open_ssh_tab(launch, cx);
        }
        cx.notify();
    }
}

impl Client {
    /// Abre la terminal de un servidor según cómo se configuró en Propiedades: directo con el
    /// usuario y la contraseña guardados, o con el login de la terminal. `false` si no tiene
    /// nada configurado (y entonces va el diálogo de siempre).
    pub fn try_quick_ssh(&mut self, device_id: Uuid, cx: &mut Context<Self>) -> bool {
        use crate::config::SshOpenMode;
        let Some(mode) = self.cfg.ssh_mode(device_id) else { return false };
        let user = match mode {
            SshOpenMode::Login => String::new(),
            SshOpenMode::Direct => match self.cfg.ssh_users.get(&device_id.to_string()) {
                Some(u) if valid_ssh_user(u) => u.clone(),
                _ => return false,
            },
        };
        self.open_agent_ssh(device_id, user, None, cx)
    }

    /// Abre la terminal de un servidor con este usuario (vacío = la terminal lo pide) y la
    /// contraseña guardada si hay. `persist_key` vuelve a la misma sesión persistente.
    pub fn open_agent_ssh(&mut self, device_id: Uuid, user: String, persist_key: Option<String>, cx: &mut Context<Self>) -> bool {
        let Some(d) = self.devices.iter().find(|d| d.id == device_id).cloned() else { return false };
        let Some(token) = self.auth.as_ref().map(|a| a.token.clone()) else { return false };
        if !user.is_empty() && !valid_ssh_user(&user) {
            return false;
        }
        let base = self.base_url(cx);
        let (b2, t2) = (base.clone(), token.clone());
        let on_ok: std::sync::Arc<dyn Fn(String, String) + Send + Sync> = std::sync::Arc::new(move |u: String, pw: String| {
            let (b, t) = (b2.clone(), t2.clone());
            std::thread::spawn(move || save_ssh_cred(&b, &t, device_id, &u, Some(&pw)));
        });
        let mut launch = crate::ssh_term::SshLaunch {
            device_id,
            hostname: self.agenda_alias(device_id).unwrap_or_else(|| d.hostname.clone()),
            tab_label: self.ssh_tab_name(device_id, &d.hostname),
            public_code: d.public_code.clone(),
            user: user.clone(),
            device_password: self.cfg.device_password(device_id),
            save_device_password: false,
            server_url: base.clone(),
            auth_token: token.clone(),
            dark: self.dark,
            known_fingerprint: known_fingerprint(&d.public_code),
            on_fingerprint: std::sync::Arc::new(|code: String, fp: String| remember_fingerprint(&code, &fp)),
            password: None,
            remember: false,
            on_password_ok: Some(on_ok),
            direct_addr: None,
            persist_key,
            persist: Default::default(),
            client: Some(cx.entity().downgrade()),
            initial_services: Vec::new(),
            open_files: false,
            command: None,
            sftp_command: None,
            pve_guest: None,
        };
        if user.is_empty() {
            self.open_ssh_tab(launch, cx);
            return true;
        }
        self.connect_status = format!("Abriendo SSH como {user}…");
        cx.notify();
        cx.spawn(async move |this, cx| {
            let pw = cx
                .background_executor()
                .spawn(async move { reveal_ssh_password(&base, &token, device_id, &user) })
                .await;
            this.update(cx, |this, cx| {
                // Si la guardada falta o ya no sirve, la pestaña pide otra y la recuerda.
                launch.remember = true;
                launch.password = pw;
                this.connect_status.clear();
                this.open_ssh_tab(launch, cx);
                cx.notify();
            })
            .ok();
        })
        .detach();
        true
    }

    /// Conectar a un servidor Linux (doble clic, botón Conectar…): terminal directa si está
    /// configurada o si hay una contraseña guardada; si no, el diálogo.
    pub fn ssh_connect(&mut self, device_id: Uuid, cx: &mut Context<Self>) {
        if let Some(name) = self.devices.iter().find(|d| d.id == device_id).map(|d| d.hostname.clone()) {
            self.remember_recent_device(device_id, &name);
        }
        if self.try_quick_ssh(device_id, cx) {
            return;
        }
        let Some(d) = self.devices.iter().find(|d| d.id == device_id) else { return };
        let hostname = d.hostname.clone();
        let Some(tok) = self.auth.as_ref().map(|a| a.token.clone()) else {
            self.show_ssh_dialog(device_id, hostname, Vec::new(), cx);
            return;
        };
        // Otro doble clic mientras se consulta no abre una segunda terminal.
        let key = format!("ssh:{device_id}");
        if self.connect_pending(key.clone(), true) {
            return;
        }
        let base = self.base_url(cx);
        self.connect_status = format!("Abriendo SSH en {hostname}…");
        cx.notify();
        cx.spawn(async move |this, cx| {
            let creds = cx
                .background_executor()
                .spawn(async move { fetch_ssh_creds(&base, &tok, device_id) })
                .await
                .unwrap_or_default();
            this.update(cx, |this, cx| {
                this.connects_in_flight.remove(&key);
                this.connect_status.clear();
                let last = this.cfg.ssh_users.get(&device_id.to_string()).cloned();
                if let Some(user) = saved_ssh_user(last.as_deref(), &creds) {
                    if this.open_agent_ssh(device_id, user, None, cx) {
                        return;
                    }
                }
                this.show_ssh_dialog(device_id, hostname, creds, cx);
            })
            .ok();
        })
        .detach();
    }

    /// Muestra el diálogo de SSH con los usuarios guardados que ya se consultaron.
    fn show_ssh_dialog(&mut self, device_id: Uuid, hostname: String, creds: Vec<SshCred>, cx: &mut Context<Self>) {
        // El campo se rellena al dibujar (hace falta la ventana).
        self.ssh_user_fill = Some(self.cfg.ssh_users.get(&device_id.to_string()).cloned().unwrap_or_else(|| "root".into()));
        self.ssh_status.clear();
        self.ssh_creds = creds;
        self.ssh_prompt = Some((device_id, hostname));
        cx.notify();
    }

    /// Abre una conexión SSH directa guardada (host:puerto, sin agente).
    pub fn open_direct_ssh(&mut self, id: Uuid, cx: &mut Context<Self>) {
        self.open_direct_ssh_with(id, None, cx);
    }

    /// Igual, volviendo a la sesión persistente `persist_key` (al reabrir las pestañas).
    /// Abre una conexión SSH directa guardada y, al entrar, el explorador de archivos (SFTP).
    pub fn open_direct_ssh_files(&mut self, id: Uuid, cx: &mut Context<Self>) {
        self.ssh_open_files = Some((id, std::time::Instant::now()));
        self.open_direct_ssh_with(id, None, cx);
    }

    pub fn open_direct_ssh_with(&mut self, id: Uuid, persist_key: Option<String>, cx: &mut Context<Self>) {
        if !self.ensure_logged_in_for_outgoing(cx) {
            return;
        }
        let Some(e) = self.cfg.direct_ssh.iter().find(|e| e.id == id).cloned() else { return };
        if persist_key.is_none() {
            let name = if e.name.trim().is_empty() { e.host.clone() } else { e.name.clone() };
            self.remember_recent(crate::config::RecentTarget::Ssh { id }, name);
        }
        let addr = if e.host.contains(':') && !e.host.starts_with('[') {
            format!("[{}]:{}", e.host, e.port)
        } else {
            format!("{}:{}", e.host, e.port)
        };
        let label = format!("{}:{}", e.host, e.port);
        let tx = self.direct_ssh_save_tx.clone();
        let key = e.secret_key();
        let on_ok: std::sync::Arc<dyn Fn(String, String) + Send + Sync> = std::sync::Arc::new(move |u: String, pw: String| {
            let _ = tx.send((key.clone(), u, pw));
        });
        let password = if e.user.is_empty() { None } else { self.cfg.secret(&e.secret_key()) };
        let launch = crate::ssh_term::SshLaunch {
            device_id: e.id,
            hostname: if e.name.trim().is_empty() { e.host.clone() } else { e.name.clone() },
            // Guardada con nombre = agendada; si no, el host (IP) al que se conecta.
            tab_label: if e.name.trim().is_empty() { e.host.clone() } else { e.name.clone() },
            public_code: label.clone(),
            user: e.user.clone(),
            device_password: None,
            save_device_password: false,
            server_url: self.base_url(cx),
            auth_token: String::new(),
            dark: self.dark,
            known_fingerprint: known_fingerprint(&label),
            on_fingerprint: std::sync::Arc::new(|code: String, fp: String| remember_fingerprint(&code, &fp)),
            remember: password.is_none(),
            password,
            on_password_ok: Some(on_ok),
            direct_addr: Some(addr),
            persist_key,
            persist: Default::default(),
            client: Some(cx.entity().downgrade()),
            initial_services: e.services.iter().map(crate::service_proxy::ServiceItem::from).collect(),
            open_files: false,
            command: None,
            sftp_command: None,
            pve_guest: None,
        };
        self.open_ssh_tab(launch, cx);
    }

    /// Contraseñas de SSH directo que entraron bien con «Recordar»: se guardan cifradas acá.
    pub fn drain_direct_ssh_saves(&mut self, mut rx: tokio::sync::mpsc::UnboundedReceiver<(String, String, String)>, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            while let Some((key, user, pw)) = rx.recv().await {
                let ok = this
                    .update(cx, |this, _| {
                        if let Some(e) = this.cfg.direct_ssh.iter_mut().find(|e| e.secret_key() == key) {
                            if e.user.is_empty() {
                                e.user = user;
                            }
                        }
                        this.cfg.set_secret(&key, Some(&pw));
                        let _ = this.cfg.save(&this.config_path);
                    })
                    .is_ok();
                if !ok {
                    break;
                }
            }
        })
        .detach();
    }
}

/// Contraseña SSH guardada en el servidor para ese usuario (si hay).
pub fn reveal_ssh_password(base: &str, tok: &str, device_id: Uuid, user: &str) -> Option<String> {
    reqwest::blocking::Client::builder()
        .timeout(Duration::from_secs(15))
        .build()
        .ok()?
        .post(format!("{base}/api/v1/devices/{device_id}/ssh-credentials/reveal"))
        .bearer_auth(tok)
        .json(&serde_json::json!({ "username": user }))
        .send()
        .ok()
        .filter(|r| r.status().is_success())?
        .json::<serde_json::Value>()
        .ok()?
        .get("password")?
        .as_str()
        .map(str::to_string)
}

/// Guarda o borra (`forget`) la contraseña SSH de un usuario (Propiedades del servidor).
pub fn store_ssh_password(base: &str, tok: &str, device_id: Uuid, user: &str, password: Option<&str>, forget: bool) {
    let _ = reqwest::blocking::Client::builder()
        .timeout(Duration::from_secs(15))
        .build()
        .and_then(|c| {
            c.put(format!("{base}/api/v1/devices/{device_id}/ssh-credentials"))
                .bearer_auth(tok)
                .json(&serde_json::json!({ "username": user, "password": password, "forget_password": forget }))
                .send()
        });
}

impl Client {
    fn start_ssh(&mut self, cx: &mut Context<Self>) {
        let Some((device_id, hostname)) = self.ssh_prompt.clone() else { return };
        let Some(auth) = &self.auth else { return };
        let user = self.ssh_user_in.read(cx).value().trim().to_string();
        if !valid_ssh_user(&user) {
            self.ssh_status = "Usuario inválido (solo letras, números, punto, guion y guion bajo).".into();
            cx.notify();
            return;
        }
        self.cfg.ssh_users.insert(device_id.to_string(), user.clone());
        let _ = self.cfg.save(&self.config_path);
        let (device_password, dev_pw_new) = self.ssh_device_password(device_id, cx);
        let pw_to_save = device_password.clone().filter(|_| dev_pw_new);
        let base = self.base_url(cx);
        let tok = auth.token.clone();
        self.ssh_status = "Abriendo el túnel…".into();
        cx.notify();
        cx.spawn(async move |this, cx| {
            let res = cx
                .background_executor()
                .spawn(async move {
                    let r = reqwest::blocking::Client::builder()
                        .timeout(Duration::from_secs(20))
                        .build()
                        .map_err(|e| e.to_string())?
                        .post(format!("{base}/api/v1/devices/{device_id}/ssh"))
                        .bearer_auth(&tok)
                        .json(&serde_json::json!({ "device_password": device_password }))
                        .send()
                        .map_err(|e| e.to_string())?;
                    if !r.status().is_success() {
                        let t = r.text().unwrap_or_default();
                        let msg = serde_json::from_str::<serde_json::Value>(&t)
                            .ok()
                            .and_then(|v| v.get("error").and_then(|e| e.as_str()).map(str::to_string))
                            .unwrap_or(t);
                        if msg.contains("device_password_required") {
                            return Err("este servidor tiene contraseña de acceso: escribila abajo".into());
                        }
                        return Err(msg);
                    }
                    let t: SshTunnelResponse = r.json().map_err(|e| e.to_string())?;
                    let url = format!("{}{}?role=viewer&token={}", ws_base(&base), t.relay_path, t.viewer_relay_token);
                    let sid = t.session_id;
                    let (b2, tok2) = (base.clone(), tok.clone());
                    let port = spawn_tunnel(url, move || {
                        let _ = reqwest::blocking::Client::new()
                            .post(format!("{b2}/api/v1/sessions/{sid}/terminate"))
                            .bearer_auth(tok2)
                            .send();
                    })
                    .map_err(|e| e.to_string())?;
                    open_terminal(port, &user, &t.public_code, &format!("SSH · {hostname}")).map_err(|e| e.to_string())?;
                    Ok::<_, String>(())
                })
                .await;
            this.update(cx, |this, cx| {
                match res {
                    Ok(()) => {
                        if let Some(pw) = &pw_to_save {
                            // Entró con la contraseña de acceso escrita: queda guardada (cifrada).
                            this.cfg.set_device_password(device_id, Some(pw));
                            let _ = this.cfg.save(&this.config_path);
                        }
                        this.ssh_prompt = None;
                        this.connect_status = "SSH abierto en una terminal nueva".into();
                        this.load_sessions(cx);
                    }
                    Err(e) => this.ssh_status = format!("No se pudo abrir SSH: {e}"),
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// Usuarios guardados de este servidor: clic para elegirlo, × para olvidarlo.
    fn render_ssh_user_chips(&self, cur: &str, p: Palette, cx: &mut Context<Self>) -> Div {
        let mut row = div().flex().flex_wrap().gap(px(6.));
        for (i, c) in self.ssh_creds.iter().enumerate() {
            let on = c.username == cur;
            let (u1, u2) = (c.username.clone(), c.username.clone());
            row = row.child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(4.))
                    .pl(px(9.))
                    .pr(px(3.))
                    .h(px(26.))
                    .rounded(px(13.))
                    .border_1()
                    .border_color(rgb(if on { p.accent } else { p.border }))
                    .bg(rgb(if on { p.active } else { p.canvas }))
                    .text_xs()
                    .child(
                        div()
                            .id(("ssh-u", i))
                            .flex()
                            .items_center()
                            .gap(px(4.))
                            .cursor_pointer()
                            .text_color(rgb(if on { p.accent } else { p.text }))
                            .when(c.has_password, |d| d.child(Icon::new(IconName::KeyRound).size(px(12.))))
                            .child(c.username.clone())
                            .on_click(cx.listener(move |this, _, window, cx| {
                                let u = u1.clone();
                                this.ssh_user_in.update(cx, |st, cx| st.set_value(u, window, cx));
                                this.ssh_linux_pw_in.update(cx, |st, cx| st.set_value("", window, cx));
                                cx.notify();
                            })),
                    )
                    .child(
                        div()
                            .id(("ssh-ux", i))
                            .size(px(18.))
                            .flex()
                            .items_center()
                            .justify_center()
                            .rounded(px(9.))
                            .cursor_pointer()
                            .text_color(rgb(p.faint))
                            .hover(|s| s.bg(rgb(p.raised)).text_color(rgb(p.danger)))
                            .child(Icon::new(IconName::X).size(px(11.)))
                            .tooltip(tip("Olvidar este usuario y su contraseña"))
                            .on_click(cx.listener(move |this, _, _, cx| this.forget_ssh_cred(u2.clone(), cx))),
                    ),
            );
        }
        row
    }

    pub fn render_ssh_popup(&mut self, p: Palette, cx: &mut Context<Self>) -> Option<Div> {
        let (device_id, hostname) = self.ssh_prompt.clone()?;
        let cur_user = self.ssh_user_in.read(cx).value().trim().to_string();
        let saved_pw = self.ssh_cred(&cur_user).is_some_and(|c| c.has_password);
        let needs_device_pw = self.devices.iter().find(|d| d.id == device_id).is_none_or(|d| d.has_personal_password);
        let device_pw_saved = self.cfg.has_device_password(device_id);
        Some(
            div()
                .absolute()
                .inset_0()
                .flex()
                .items_center()
                .justify_center()
                .bg(rgba(0x0000_0066))
                .child(
                    div()
                        .id("ssh-popup")
                        .flex()
                        .flex_col()
                        .gap_3()
                        .w(px(400.))
                        .p(px(20.))
                        .rounded(px(14.))
                        .border_1()
                        .border_color(rgb(p.border))
                        .bg(rgb(p.panel))
                        .shadow_lg()
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap_2()
                                .child(Icon::new(IconName::SquareTerminal).size(px(18.)).text_color(rgb(p.accent)))
                                .child(div().flex_1().min_w_0().truncate().text_base().font_semibold().child(format!("SSH · {hostname}")))
                                .child(icon_btn_sm("ssh-close", IconName::X, "Cerrar", false, p).on_click(cx.listener(
                                    |this, _, _, cx| {
                                        this.ssh_prompt = None;
                                        cx.notify();
                                    },
                                ))),
                        )
                        .child(
                            div()
                                .text_xs()
                                .text_color(rgb(p.muted))
                                .child("Se abre una terminal conectada por el relay de AgentDesk; no hace falta abrir puertos."),
                        )
                        .child(div().flex().flex_col().gap(px(5.)).child(field_label("Usuario", p)).child(Input::new(&self.ssh_user_in).w_full()))
                        .when(!self.ssh_creds.is_empty(), |d| d.child(self.render_ssh_user_chips(&cur_user, p, cx)))
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .gap(px(5.))
                                .child(field_label(
                                    if saved_pw { format!("Contraseña de {cur_user} · ●●●●●●●● guardada") } else { format!("Contraseña de {cur_user} en el servidor") },
                                    p,
                                ))
                                .child(Input::new(&self.ssh_linux_pw_in).w_full().mask_toggle())
                                .when(saved_pw, |d| {
                                    d.child(div().text_xs().text_color(rgb(p.faint)).child(
                                        "Dejala vacía para usar la guardada, o escribí otra para reemplazarla.",
                                    ))
                                }),
                        )
                        .child(
                            check_row(
                                "ssh-remember-dlg",
                                "Recordar la contraseña (se guarda cifrada, solo para vos)",
                                self.ssh_remember,
                                p,
                            )
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.ssh_remember = !this.ssh_remember;
                                cx.notify();
                            })),
                        )
                        .when(needs_device_pw, |d| {
                            d.child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .gap(px(5.))
                                    .child(field_label(
                                        if device_pw_saved {
                                            "Contraseña de acceso de AgentDesk · ●●●●●●●● guardada"
                                        } else {
                                            "Contraseña de acceso de AgentDesk (la que se fijó al instalar el agente)"
                                        },
                                        p,
                                    ))
                                    .child(Input::new(&self.ssh_pw_in).w_full().mask_toggle())
                                    .when(device_pw_saved, |d| {
                                        d.child(div().text_xs().text_color(rgb(p.faint)).child(
                                            "Dejala vacía para usar la guardada, o escribí otra para reemplazarla.",
                                        ))
                                    }),
                            )
                        })
                        .when(!self.ssh_status.is_empty(), |d| {
                            d.child(div().text_xs().text_color(rgb(p.muted)).child(self.ssh_status.clone()))
                        })
                        .child(
                            div()
                                .flex()
                                .justify_end()
                                .gap_2()
                                .child(ghost_btn("ssh-cancel", None, "Cancelar", p).on_click(cx.listener(|this, _, _, cx| {
                                    this.ssh_prompt = None;
                                    cx.notify();
                                })))
                                .child(
                                    ghost_btn("ssh-ext", Some(IconName::ExternalLink), "En WezTerm", p)
                                        .tooltip(tip("Abrir con la terminal del sistema (WezTerm o Windows Terminal)"))
                                        .on_click(cx.listener(|this, _, _, cx| this.start_ssh(cx))),
                                )
                                .child(
                                    primary_btn("ssh-go", Some(IconName::SquareTerminal), "Abrir terminal", p)
                                        .on_click(cx.listener(|this, _, window, cx| this.start_ssh_tab(window, cx))),
                                ),
                        ),
                ),
        )
    }

    /// Abre el popup del comando de instalación (grupo destino opcional).
    pub fn open_agent_install(&mut self, group_id: Option<Uuid>, window: &mut Window, cx: &mut Context<Self>) {
        self.assign_pw = crate::add_password::new_password_input(window, cx);
        self.agent_install_open = true;
        self.agent_install = None;
        self.agent_install_status.clear();
        self.agent_install_group = group_id;
        self.agent_install_known = self.devices.iter().filter(|d| d.kind == "server").map(|d| d.id).collect();
        self.request_agent_install(cx);
        self.poll_new_servers(cx);
    }

    /// Mientras el popup está abierto, refresca equipos cada 4 s para mostrar
    /// el servidor apenas termina la instalación.
    fn poll_new_servers(&mut self, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| loop {
            cx.background_executor().timer(Duration::from_secs(4)).await;
            let open = this
                .update(cx, |this, cx| {
                    if this.agent_install_open {
                        this.load_devices(cx);
                    }
                    this.agent_install_open
                })
                .unwrap_or(false);
            if !open {
                break;
            }
        })
        .detach();
    }

    /// Agrega a la carpeta elegida un servidor que ya tiene el agente (por su ID).
    fn assign_linux_by_id(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(auth) = &self.auth else { return };
        let cid = self.agent_assign_id_in.read(cx).value().trim().to_string();
        if cid.is_empty() {
            self.agent_install_status = "Escribí el ID que muestra el servidor (agentdesk-agent id).".into();
            cx.notify();
            return;
        }
        if let Some(s) = self.saved_as(&cid) {
            self.agent_install_status = s.message();
            cx.notify();
            return;
        }
        if self.assign_busy {
            return;
        }
        let pw = self.assign_pw.read(cx).value().trim().to_string();
        let local = self.local_target(&cid);
        if let Some(e) = Self::check_new_password(local.is_some(), &pw) {
            self.agent_install_status = e;
            cx.notify();
            return;
        }
        let gid = self.agent_install_group;
        let base = self.base_url(cx);
        let tok = auth.token.clone();
        self.agent_install_status = "Agregando…".into();
        self.assign_busy = true;
        cx.notify();
        cx.spawn_in(window, async move |this, cx| {
            let target = local.clone();
            let res = cx
                .background_executor()
                .spawn(async move {
                    let body = serde_json::json!({ "connection_id": cid, "group_id": gid });
                    crate::add_password::add_device(&base, &tok, &body, target.as_ref(), &pw)
                })
                .await;
            this.update_in(cx, |this, window, cx| {
                this.assign_busy = false;
                match res {
                    Ok(added) => {
                        this.agent_install_status = "Servidor agregado a la carpeta.".into();
                        if let Some(g) = gid {
                            this.expanded_groups.insert(g);
                        }
                        this.finish_add_password(added, local, window, cx);
                        this.load_devices(cx);
                    }
                    Err(e) => this.agent_install_status = format!("No se pudo agregar: {e}"),
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn new_servers(&self) -> Vec<agentdesk_protocol::DeviceDto> {
        self.devices
            .iter()
            .filter(|d| d.kind == "server" && !self.agent_install_known.contains(&d.id))
            .cloned()
            .collect()
    }

    fn request_agent_install(&mut self, cx: &mut Context<Self>) {
        let Some(auth) = &self.auth else { return };
        let base = self.base_url(cx);
        let tok = auth.token.clone();
        let group_id = self.agent_install_group;
        self.agent_install_status = "Generando comando…".into();
        cx.notify();
        cx.spawn(async move |this, cx| {
            let res = cx
                .background_executor()
                .spawn(async move {
                    let r = reqwest::blocking::Client::new()
                        .post(format!("{base}/api/v1/agent-install"))
                        .bearer_auth(tok)
                        .json(&AgentInstallRequest { group_id })
                        .send()
                        .map_err(|e| e.to_string())?;
                    if !r.status().is_success() {
                        return Err(r.text().unwrap_or_default());
                    }
                    r.json::<AgentInstallResponse>().map_err(|e| e.to_string())
                })
                .await;
            this.update(cx, |this, cx| {
                match res {
                    Ok(r) => {
                        this.agent_install_status = if r.available {
                            format!("Vale {} h y sirve para hasta {} servidores.", r.expires_hours, r.max_uses)
                        } else {
                            "El servidor todavía no tiene publicado el agente Linux.".into()
                        };
                        this.agent_install = Some(r);
                    }
                    Err(e) => this.agent_install_status = format!("No se pudo generar: {e}"),
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    pub fn render_agent_install_popup(&mut self, p: Palette, cx: &mut Context<Self>) -> Option<Div> {
        if !self.agent_install_open {
            return None;
        }
        let cmd = self.agent_install.as_ref().map(|r| r.curl.clone());
        let group_name = self
            .agent_install_group
            .and_then(|g| self.groups.iter().find(|x| x.id == g))
            .map(|g| g.name.clone())
            .unwrap_or_else(|| "Sin grupo".into());
        let new_servers = self.new_servers();
        let waiting = new_servers.is_empty() && self.agent_install.as_ref().is_some_and(|r| r.available);
        let drop_open = self.agent_install_group_drop;
        let mut groups_list = None;
        if drop_open {
            let mut l = drop_list("ai-grp-list", 180., p).child(
                drop_item("ai-grp-none", "Sin grupo", self.agent_install_group.is_none(), p).on_click(cx.listener(
                    |this, _, _, cx| {
                        this.agent_install_group = None;
                        this.agent_install_group_drop = false;
                        this.request_agent_install(cx);
                    },
                )),
            );
            for g in self.groups.clone() {
                let gid = g.id;
                l = l.child(
                    drop_item(SharedString::from(format!("ai-grp-{gid}")), g.name.clone(), self.agent_install_group == Some(gid), p)
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.agent_install_group = Some(gid);
                            this.agent_install_group_drop = false;
                            this.request_agent_install(cx);
                        })),
                );
            }
            groups_list = Some(l);
        }
        Some(
            div()
                .absolute()
                .inset_0()
                .flex()
                .items_center()
                .justify_center()
                .bg(rgba(0x0000_0066))
                .on_mouse_down(MouseButton::Left, cx.listener(|this, _, _, cx| this.close_group_list(cx)))
                .child(
                    div()
                        .id("agent-install-popup")
                        .flex()
                        .flex_col()
                        .gap_3()
                        .w(px(560.))
                        .p(px(20.))
                        .rounded(px(14.))
                        .border_1()
                        .border_color(rgb(p.border))
                        .bg(rgb(p.panel))
                        .shadow_lg()
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap_2()
                                .child(Icon::new(IconName::SquareTerminal).size(px(18.)).text_color(rgb(p.accent)))
                                .child(div().flex_1().text_base().font_semibold().child("Agregar servidor Linux"))
                                .child(icon_btn_sm("agi-close", IconName::X, "Cerrar", false, p).on_click(cx.listener(
                                    |this, _, _, cx| {
                                        this.agent_install_open = false;
                                        cx.notify();
                                    },
                                ))),
                        )
                        .child(div().text_xs().text_color(rgb(p.muted)).child(
                            "Pegá este comando en el servidor (Debian, Ubuntu, RHEL, Rocky, Alpine con systemd…). Instala el agente como servicio: estado, métricas, logs con IA, comandos y SSH sin abrir puertos.",
                        ))
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .gap(px(5.))
                                .child(field_label("Grupo", p))
                                .child(
                                    div()
                                        .relative()
                                        .child(
                                            drop_btn("agi-group", IconName::Folder, group_name, drop_open, p)
                                                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                                                .on_click(cx.listener(|this, _, _, cx| {
                                                    this.agent_install_group_drop = !this.agent_install_group_drop;
                                                    cx.notify();
                                                })),
                                        )
                                        .children(groups_list.map(drop_float)),
                                ),
                        )
                        .child(
                            div()
                                .flex()
                                .items_start()
                                .gap_2()
                                .p(px(12.))
                                .rounded(px(10.))
                                .bg(rgb(p.raised))
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .font_family(MONO)
                                        .text_xs()
                                        .text_color(rgb(p.text))
                                        .child(cmd.clone().unwrap_or_else(|| "…".into())),
                                )
                                .when_some(cmd, |d, c| {
                                    d.child(icon_btn_sm("agi-copy", IconName::Copy, "Copiar comando", false, p).on_click(
                                        cx.listener(move |this, _, _, cx| {
                                            cx.write_to_clipboard(ClipboardItem::new_string(c.clone()));
                                            this.agent_install_status = "Comando copiado".into();
                                            cx.notify();
                                        }),
                                    ))
                                }),
                        )
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .gap(px(5.))
                                .child(field_label("¿Ya está instalado? Agregalo por su ID a la carpeta elegida", p))
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap_2()
                                        .child(Input::new(&self.agent_assign_id_in).flex_1().min_w_0())
                                        .child(ghost_btn("agi-assign", Some(IconName::FolderInput), "Agregar", p).on_click(
                                            cx.listener(|this, _, window, cx| this.assign_linux_by_id(window, cx)),
                                        )),
                                )
                                .child(Input::new(&self.assign_pw).mask_toggle())
                                .child(div().text_xs().text_color(rgb(p.muted)).child(
                                    "La contraseña de acceso del servidor (la que pide el instalador). Queda guardada en tu cuenta.",
                                )),
                        )
                        .children(new_servers.into_iter().map(|d| {
                            let did = d.id;
                            div()
                                .flex()
                                .items_center()
                                .gap_2()
                                .p(px(10.))
                                .rounded(px(10.))
                                .bg(rgb(p.badge_ok_bg))
                                .child(Icon::new(IconName::CircleCheck).size(px(16.)).text_color(rgb(p.success)))
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .text_sm()
                                        .child(format!("{} se conectó · ID {} · {}", d.hostname, d.public_code, d.os_name)),
                                )
                                .child(ghost_btn(SharedString::from(format!("agi-see-{did}")), Some(IconName::ArrowRight), "Ver", p).on_click(
                                    cx.listener(move |this, _, _, cx| {
                                        this.agent_install_open = false;
                                        this.selected_device_id = Some(did);
                                        this.devices_filter = crate::shell::DevFilter::All;
                                        this.go(crate::Page::Devices, cx);
                                    }),
                                ))
                        }))
                        .when(waiting, |d| {
                            d.child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap_2()
                                    .text_xs()
                                    .text_color(rgb(p.muted))
                                    .child(Icon::new(IconName::LoaderCircle).size(px(14.)))
                                    .child("Esperando que el servidor se conecte… aparece acá solo cuando termine el comando."),
                            )
                        })
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap_2()
                                .child(div().flex_1().text_xs().text_color(rgb(p.faint)).child(self.agent_install_status.clone()))
                                .child(primary_btn("agi-done", Some(IconName::Check), "Listo", p).on_click(cx.listener(
                                    |this, _, _, cx| {
                                        this.agent_install_open = false;
                                        this.load_devices(cx);
                                        cx.notify();
                                    },
                                ))),
                        ),
                ),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[::core::prelude::v1::test]
    fn ssh_users() {
        assert!(valid_ssh_user("root"));
        assert!(valid_ssh_user("juan.dolan-2"));
        assert!(!valid_ssh_user("root; rm"));
        assert!(!valid_ssh_user(""));
        assert_eq!(ws_base("http://h:8080"), "ws://h:8080");
    }

    #[::core::prelude::v1::test]
    fn usuario_para_entrar_directo() {
        let c = |u: &str, has_password: bool| SshCred { username: u.into(), has_password };
        // El último usado, si tiene contraseña guardada (aunque haya otros).
        assert_eq!(saved_ssh_user(Some("deploy"), &[c("root", true), c("deploy", true)]).as_deref(), Some("deploy"));
        // Sin último usado en esta PC, o sin contraseña: el único que la tiene.
        assert_eq!(saved_ssh_user(None, &[c("root", true), c("deploy", false)]).as_deref(), Some("root"));
        assert_eq!(saved_ssh_user(Some("deploy"), &[c("root", true), c("deploy", false)]).as_deref(), Some("root"));
        // Varios para elegir, ninguno con contraseña o un usuario inválido: el diálogo.
        assert_eq!(saved_ssh_user(None, &[c("root", true), c("deploy", true)]), None);
        assert_eq!(saved_ssh_user(Some("root"), &[c("root", false)]), None);
        assert_eq!(saved_ssh_user(None, &[]), None);
        assert_eq!(saved_ssh_user(None, &[c("root; rm", true)]), None);
    }
}
