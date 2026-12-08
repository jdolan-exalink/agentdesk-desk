//! Captura e inyección Wayland vía XDG Desktop Portal (`RemoteDesktop` + `ScreenCast`) + PipeWire.

use super::keymap::{vk_to_evdev, vk_to_x11_keysym};
use crate::{CaptureBackend, CaptureError, RawFrame, ScreenCapturer};
use agentdesk_protocol::{CursorShape, InputEvent, MonitorInfo, MouseBtn};
use futures_util::StreamExt;
use std::collections::HashMap;
use std::ffi::c_void;
use std::os::unix::fs::PermissionsExt;
use std::os::unix::io::{AsRawFd, RawFd};
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use zbus::zvariant::{ObjectPath, OwnedFd, OwnedObjectPath, OwnedValue, Value};

extern "C" {
    fn ad_pw_stream_new(pw_fd: i32, node_id: u32) -> *mut c_void;
    fn ad_pw_stream_wait_frame(
        s: *mut c_void,
        timeout_ms: u32,
        last_seq: u64,
        out_buf: *mut u8,
        out_cap: usize,
        out_w: *mut u32,
        out_h: *mut u32,
        out_seq: *mut u64,
    ) -> i32;
    fn ad_pw_stream_cursor(s: *mut c_void, out_x: *mut i32, out_y: *mut i32) -> i32;
    fn ad_pw_stream_dims(s: *mut c_void, out_w: *mut u32, out_h: *mut u32);
    fn ad_pw_stream_free(s: *mut c_void);
}

#[derive(Debug, Clone)]
pub struct PortalStream {
    pub node_id: u32,
    pub x: i32,
    pub y: i32,
    pub width: u32,
    pub height: u32,
}

struct PortalSessionState {
    conn: zbus::Connection,
    session_handle: OwnedObjectPath,
    pw_fd: OwnedFd,
    streams: Vec<PortalStream>,
}

static PORTAL_STATE: OnceLock<Mutex<Option<Arc<PortalSessionState>>>> = OnceLock::new();
static TARGET_MONITOR: AtomicUsize = AtomicUsize::new(0);
static TOKEN_COUNTER: AtomicU64 = AtomicU64::new(1);

fn portal_mutex() -> &'static Mutex<Option<Arc<PortalSessionState>>> {
    PORTAL_STATE.get_or_init(|| Mutex::new(None))
}

fn rt() -> &'static tokio::runtime::Runtime {
    static RT: OnceLock<tokio::runtime::Runtime> = OnceLock::new();
    RT.get_or_init(|| {
        tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .build()
            .expect("tokio runtime for Wayland portal")
    })
}

fn restore_token_path() -> PathBuf {
    let base = std::env::var_os("XDG_DATA_HOME")
        .filter(|s| !s.is_empty())
        .map(PathBuf::from)
        .or_else(|| {
            std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".local").join("share"))
        })
        .unwrap_or_else(std::env::temp_dir);
    base.join("agentdesk").join("portal_restore.token")
}

fn load_restore_token() -> Option<String> {
    let s = std::fs::read_to_string(restore_token_path()).ok()?;
    let t = s.trim().to_string();
    (!t.is_empty()).then_some(t)
}

fn save_restore_token(token: &str) {
    let path = restore_token_path();
    if let Some(p) = path.parent() {
        let _ = std::fs::create_dir_all(p);
        let _ = std::fs::set_permissions(p, std::fs::Permissions::from_mode(0o700));
    }
    if std::fs::write(&path, token).is_ok() {
        let _ = std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600));
    }
}

fn next_handle_token() -> String {
    let n = TOKEN_COUNTER.fetch_add(1, Ordering::Relaxed);
    format!("agentdesk_{}_{}", std::process::id(), n)
}

fn request_path_for(conn: &zbus::Connection, token: &str) -> Result<OwnedObjectPath, String> {
    let unique = conn
        .unique_name()
        .ok_or_else(|| "DBus connection without unique name".to_string())?;
    let sender = unique.as_str().trim_start_matches(':').replace('.', "_");
    let path = format!("/org/freedesktop/portal/desktop/request/{sender}/{token}");
    OwnedObjectPath::try_from(path).map_err(|e| e.to_string())
}

async fn portal_request<F, Fut>(
    conn: &zbus::Connection,
    token: &str,
    invoke: F,
) -> Result<HashMap<String, OwnedValue>, String>
where
    F: FnOnce() -> Fut,
    Fut: std::future::Future<Output = zbus::Result<OwnedObjectPath>>,
{
    let expected_path = request_path_for(conn, token)?;
    let req_proxy = zbus::Proxy::new(
        conn,
        "org.freedesktop.portal.Desktop",
        expected_path.as_ref(),
        "org.freedesktop.portal.Request",
    )
    .await
    .map_err(|e| e.to_string())?;
    let mut responses = req_proxy
        .receive_signal("Response")
        .await
        .map_err(|e| e.to_string())?;

    let _actual_path = invoke().await.map_err(|e| e.to_string())?;

    let msg = tokio::time::timeout(std::time::Duration::from_secs(60), responses.next())
        .await
        .map_err(|_| "Tiempo agotado esperando respuesta del portal Wayland".to_string())?
        .ok_or_else(|| "Canal de respuesta del portal cerrado".to_string())?;

    let (code, results): (u32, HashMap<String, OwnedValue>) =
        msg.body().deserialize().map_err(|e| e.to_string())?;
    if code != 0 {
        return Err(format!("Portal Wayland rechazado o cancelado (código {code})"));
    }
    Ok(results)
}

async fn open_portal_session_async() -> Result<Arc<PortalSessionState>, String> {
    let conn = zbus::Connection::session()
        .await
        .map_err(|e| format!("D-Bus session: {e}"))?;

    let rd_proxy = zbus::Proxy::new(
        &conn,
        "org.freedesktop.portal.Desktop",
        "/org/freedesktop/portal/desktop",
        "org.freedesktop.portal.RemoteDesktop",
    )
    .await
    .map_err(|e| e.to_string())?;

    let sc_proxy = zbus::Proxy::new(
        &conn,
        "org.freedesktop.portal.Desktop",
        "/org/freedesktop/portal/desktop",
        "org.freedesktop.portal.ScreenCast",
    )
    .await
    .map_err(|e| e.to_string())?;

    // 1. CreateSession
    let tok1 = next_handle_token();
    let sess_tok = format!("ad_sess_{}_{}", std::process::id(), TOKEN_COUNTER.fetch_add(1, Ordering::Relaxed));
    let res1 = portal_request(&conn, &tok1, || async {
        let mut opts: HashMap<&str, Value<'_>> = HashMap::new();
        opts.insert("handle_token", Value::from(tok1.as_str()));
        opts.insert("session_handle_token", Value::from(sess_tok.as_str()));
        rd_proxy.call("CreateSession", &(opts,)).await
    })
    .await?;

    let session_str: String = res1
        .get("session_handle")
        .and_then(|v| v.downcast_ref::<zbus::zvariant::Str>().ok().map(|s| s.to_string()))
        .ok_or_else(|| "Portal no devolvió session_handle".to_string())?;
    let session_handle = OwnedObjectPath::try_from(session_str).map_err(|e| e.to_string())?;

    // 2. SelectDevices (Keyboard=1 | Pointer=2 = 3, persist_mode=2)
    let tok2 = next_handle_token();
    let saved_tok = load_restore_token();
    let _ = portal_request(&conn, &tok2, || async {
        let mut opts: HashMap<&str, Value<'_>> = HashMap::new();
        opts.insert("handle_token", Value::from(tok2.as_str()));
        opts.insert("types", Value::from(3u32));
        opts.insert("persist_mode", Value::from(2u32));
        if let Some(rtok) = saved_tok.as_deref() {
            opts.insert("restore_token", Value::from(rtok));
        }
        rd_proxy.call("SelectDevices", &(session_handle.as_ref(), opts)).await
    })
    .await?;

    // 3. ScreenCast.SelectSources (Monitor=1, multiple=true, cursor_mode=4 Metadata fallback 2 Embedded)
    let tok3 = next_handle_token();
    let sc_res = portal_request(&conn, &tok3, || async {
        let mut opts: HashMap<&str, Value<'_>> = HashMap::new();
        opts.insert("handle_token", Value::from(tok3.as_str()));
        opts.insert("types", Value::from(1u32));
        opts.insert("multiple", Value::from(true));
        opts.insert("cursor_mode", Value::from(4u32));
        opts.insert("persist_mode", Value::from(2u32));
        sc_proxy.call("SelectSources", &(session_handle.as_ref(), opts)).await
    })
    .await;
    if sc_res.is_err() {
        let tok3b = next_handle_token();
        portal_request(&conn, &tok3b, || async {
            let mut opts: HashMap<&str, Value<'_>> = HashMap::new();
            opts.insert("handle_token", Value::from(tok3b.as_str()));
            opts.insert("types", Value::from(1u32));
            opts.insert("multiple", Value::from(true));
            opts.insert("cursor_mode", Value::from(2u32));
            opts.insert("persist_mode", Value::from(2u32));
            sc_proxy.call("SelectSources", &(session_handle.as_ref(), opts)).await
        })
        .await?;
    }

    // 4. RemoteDesktop.Start
    let tok4 = next_handle_token();
    let res4 = portal_request(&conn, &tok4, || async {
        let mut opts: HashMap<&str, Value<'_>> = HashMap::new();
        opts.insert("handle_token", Value::from(tok4.as_str()));
        rd_proxy.call("Start", &(session_handle.as_ref(), "", opts)).await
    })
    .await?;

    if let Some(new_tok) = res4
        .get("restore_token")
        .and_then(|v| v.downcast_ref::<zbus::zvariant::Str>().ok().map(|s| s.to_string()))
    {
        if !new_tok.is_empty() {
            save_restore_token(&new_tok);
        }
    }

    let mut streams = Vec::new();
    if let Some(raw_streams) = res4.get("streams") {
        if let Ok(parsed) =
            Vec::<(u32, HashMap<String, OwnedValue>)>::try_from(raw_streams.clone())
        {
            for (node_id, props) in parsed {
                let (x, y) = props
                    .get("position")
                    .and_then(|v| <(i32, i32)>::try_from(v.clone()).ok())
                    .unwrap_or((0, 0));
                let (w, h) = props
                    .get("size")
                    .and_then(|v| <(i32, i32)>::try_from(v.clone()).ok())
                    .unwrap_or((1920, 1080));
                streams.push(PortalStream {
                    node_id,
                    x,
                    y,
                    width: w.max(2) as u32,
                    height: h.max(2) as u32,
                });
            }
        }
    }
    if streams.is_empty() {
        return Err("El portal Wayland no devolvió ningún stream de pantalla".into());
    }

    // 5. OpenPipeWireRemote
    let empty_opts: HashMap<&str, Value<'_>> = HashMap::new();
    let pw_fd: OwnedFd = sc_proxy
        .call("OpenPipeWireRemote", &(session_handle.as_ref(), empty_opts))
        .await
        .map_err(|e| format!("OpenPipeWireRemote: {e}"))?;

    Ok(Arc::new(PortalSessionState {
        conn,
        session_handle,
        pw_fd,
        streams,
    }))
}

fn ensure_portal_session() -> Result<Arc<PortalSessionState>, String> {
    {
        let g = portal_mutex().lock().unwrap_or_else(|e| e.into_inner());
        if let Some(s) = g.as_ref() {
            return Ok(s.clone());
        }
    }
    let st = rt().block_on(open_portal_session_async())?;
    let mut g = portal_mutex().lock().unwrap_or_else(|e| e.into_inner());
    *g = Some(st.clone());
    Ok(st)
}

pub fn enumerate_monitors() -> Vec<MonitorInfo> {
    let g = portal_mutex().lock().unwrap_or_else(|e| e.into_inner());
    if let Some(st) = g.as_ref() {
        return st
            .streams
            .iter()
            .enumerate()
            .map(|(i, s)| MonitorInfo {
                index: i,
                name: format!("Wayland {}", i + 1),
                width: s.width,
                height: s.height,
                is_primary: i == 0,
            })
            .collect();
    }
    vec![MonitorInfo {
        index: 0,
        name: "Wayland 1".into(),
        width: 1920,
        height: 1080,
        is_primary: true,
    }]
}

pub fn monitor_desktop_rect(index: usize) -> Option<(i32, i32, i32, i32)> {
    let g = portal_mutex().lock().unwrap_or_else(|e| e.into_inner());
    let st = g.as_ref()?;
    let s = st.streams.get(index).or_else(|| st.streams.first())?;
    Some((s.x, s.y, s.width as i32, s.height as i32))
}

pub fn set_input_target_monitor(index: usize) {
    TARGET_MONITOR.store(index, Ordering::Relaxed);
}

pub fn inject_input_event(ev: &InputEvent) -> bool {
    let st = {
        let g = portal_mutex().lock().unwrap_or_else(|e| e.into_inner());
        g.clone()
    };
    let Some(st) = st else {
        return false;
    };
    let mon_idx = TARGET_MONITOR.load(Ordering::Relaxed);
    let stream = st
        .streams
        .get(mon_idx)
        .or_else(|| st.streams.first())
        .cloned();
    let Some(stream) = stream else {
        return false;
    };

    let ev = ev.clone();
    rt().block_on(async move {
        let Ok(proxy) = zbus::Proxy::new(
            &st.conn,
            "org.freedesktop.portal.Desktop",
            "/org/freedesktop/portal/desktop",
            "org.freedesktop.portal.RemoteDesktop",
        )
        .await
        else {
            return false;
        };
        let opts: HashMap<&str, Value<'_>> = HashMap::new();
        let sh: ObjectPath<'_> = st.session_handle.as_ref();
        let res: zbus::Result<()> = match ev {
            InputEvent::MouseMoveNorm { x, y } => {
                let px = x.clamp(0.0, 1.0) as f64 * (stream.width.saturating_sub(1)) as f64;
                let py = y.clamp(0.0, 1.0) as f64 * (stream.height.saturating_sub(1)) as f64;
                proxy
                    .call("NotifyPointerMotionAbsolute", &(sh, opts, stream.node_id, px, py))
                    .await
            }
            InputEvent::MouseButton { button, pressed } => {
                let code = match button {
                    MouseBtn::Left => 0x110i32,
                    MouseBtn::Right => 0x111i32,
                    MouseBtn::Middle => 0x112i32,
                };
                proxy
                    .call("NotifyPointerButton", &(sh, opts, code, u32::from(pressed)))
                    .await
            }
            InputEvent::MouseWheel { delta_y } => {
                if delta_y == 0 {
                    return true;
                }
                let dy = -(delta_y as f64) / 12.0;
                proxy.call("NotifyPointerAxis", &(sh, opts, 0.0f64, dy)).await
            }
            InputEvent::Key { vk, pressed } => {
                let Some(kc) = vk_to_evdev(vk) else {
                    return false;
                };
                proxy
                    .call("NotifyKeyboardKeycode", &(sh, opts, kc as i32, u32::from(pressed)))
                    .await
            }
            InputEvent::UnicodeChar { ch } => {
                let ks = if (ch as u32) < 0x100 {
                    ch as i32
                } else {
                    (0x0100_0000 | (ch as u32)) as i32
                };
                let _ = proxy
                    .call::<_, _, ()>("NotifyKeyboardKeysym", &(sh.clone(), opts.clone(), ks, 1u32))
                    .await;
                proxy
                    .call("NotifyKeyboardKeysym", &(sh, opts, ks, 0u32))
                    .await
            }
        };
        res.is_ok()
    })
}

pub fn inject_special_combo(combo: &str) -> bool {
    let key = |vk: u16, pressed: bool| inject_input_event(&InputEvent::Key { vk, pressed });
    match combo {
        "Win" => key(0x5B, true) && key(0x5B, false),
        "Alt+Tab" => key(0x12, true) && key(0x09, true) && key(0x09, false) && key(0x12, false),
        "Ctrl+Alt+Tab" | "Ctrl+Alt+Del" => {
            let vk = if combo == "Ctrl+Alt+Tab" { 0x09 } else { 0x2E };
            key(0x11, true)
                & key(0x12, true)
                & key(vk, true)
                & key(vk, false)
                & key(0x12, false)
                & key(0x11, false)
        }
        "Lock" => {
            super::lock_session();
            true
        }
        "Ctrl+Shift+Esc" => {
            key(0x11, true)
                && key(0x10, true)
                && key(0x1B, true)
                && key(0x1B, false)
                && key(0x10, false)
                && key(0x11, false)
        }
        _ => false,
    }
}

pub struct WaylandCapturer {
    session: Arc<PortalSessionState>,
    pw_stream: *mut c_void,
    monitor_idx: usize,
    last_seq: u64,
    width: u32,
    height: u32,
}

unsafe impl Send for WaylandCapturer {}

impl Drop for WaylandCapturer {
    fn drop(&mut self) {
        if !self.pw_stream.is_null() {
            unsafe { ad_pw_stream_free(self.pw_stream) };
            self.pw_stream = std::ptr::null_mut();
        }
    }
}

impl WaylandCapturer {
    pub fn try_new(monitor_idx: usize) -> Result<Self, String> {
        let session = ensure_portal_session()?;
        let idx = monitor_idx.min(session.streams.len().saturating_sub(1));
        let (node_id, width, height) = {
            let stream_info = &session.streams[idx];
            (stream_info.node_id, stream_info.width, stream_info.height)
        };
        let fd: RawFd = session.pw_fd.as_raw_fd();
        let pw_stream = unsafe { ad_pw_stream_new(fd, node_id) };
        if pw_stream.is_null() {
            return Err("No se pudo abrir el stream PipeWire".into());
        }
        Ok(Self {
            session,
            pw_stream,
            monitor_idx: idx,
            last_seq: 0,
            width,
            height,
        })
    }

    pub fn switch_monitor(&mut self, monitor_idx: usize) -> bool {
        let Some(stream_info) = self.session.streams.get(monitor_idx) else {
            return false;
        };
        let fd: RawFd = self.session.pw_fd.as_raw_fd();
        let next = unsafe { ad_pw_stream_new(fd, stream_info.node_id) };
        if next.is_null() {
            return false;
        }
        if !self.pw_stream.is_null() {
            unsafe { ad_pw_stream_free(self.pw_stream) };
        }
        self.pw_stream = next;
        self.monitor_idx = monitor_idx;
        self.last_seq = 0;
        self.width = stream_info.width;
        self.height = stream_info.height;
        true
    }

    pub fn capture_bgra_if_changed(
        &mut self,
        timeout_ms: u32,
        out_bgra: &mut Vec<u8>,
    ) -> Result<Option<(u32, u32)>, CaptureError> {
        let need_min = (self.width.max(2) as usize) * (self.height.max(2) as usize) * 4;
        if out_bgra.len() < need_min {
            out_bgra.resize(need_min, 0);
        }
        let mut w: u32 = 0;
        let mut h: u32 = 0;
        let mut seq: u64 = self.last_seq;
        let mut rc = unsafe {
            ad_pw_stream_wait_frame(
                self.pw_stream,
                timeout_ms,
                self.last_seq,
                out_bgra.as_mut_ptr(),
                out_bgra.len(),
                &mut w,
                &mut h,
                &mut seq,
            )
        };
        if rc == 2 && w > 0 && h > 0 {
            let need = (w as usize) * (h as usize) * 4;
            out_bgra.resize(need, 0);
            rc = unsafe {
                ad_pw_stream_wait_frame(
                    self.pw_stream,
                    0,
                    self.last_seq,
                    out_bgra.as_mut_ptr(),
                    out_bgra.len(),
                    &mut w,
                    &mut h,
                    &mut seq,
                )
            };
        }
        match rc {
            1 => {
                self.width = w;
                self.height = h;
                self.last_seq = seq;
                out_bgra.truncate((w as usize) * (h as usize) * 4);
                Ok(Some((w, h)))
            }
            0 => Ok(None),
            _ => Err(CaptureError::Backend("Stream PipeWire cerrado".into())),
        }
    }

    pub fn capture_cursor_state(&self) -> Option<(f32, f32, bool, CursorShape)> {
        let mut cx: i32 = 0;
        let mut cy: i32 = 0;
        if unsafe { ad_pw_stream_cursor(self.pw_stream, &mut cx, &mut cy) } != 1 {
            return None;
        }
        let (w, h) = self.dimensions();
        let nx = (cx as f32 / w.max(1) as f32).clamp(0.0, 1.0);
        let ny = (cy as f32 / h.max(1) as f32).clamp(0.0, 1.0);
        Some((nx, ny, true, CursorShape::Arrow))
    }

    pub fn dimensions(&self) -> (u32, u32) {
        let mut w = 0u32;
        let mut h = 0u32;
        unsafe { ad_pw_stream_dims(self.pw_stream, &mut w, &mut h) };
        if w > 0 && h > 0 {
            (w, h)
        } else {
            (self.width, self.height)
        }
    }
}

impl ScreenCapturer for WaylandCapturer {
    fn capture_rgba(&mut self) -> Result<RawFrame, CaptureError> {
        let mut buf = Vec::new();
        match self.capture_bgra_if_changed(500, &mut buf)? {
            Some((w, h)) => {
                for px in buf.chunks_exact_mut(4) {
                    px.swap(0, 2);
                }
                Ok(RawFrame {
                    width: w,
                    height: h,
                    rgba: buf,
                    backend: CaptureBackend::Wayland,
                })
            }
            None => Err(CaptureError::WouldBlock),
        }
    }

    fn dimensions(&self) -> (u32, u32) {
        self.dimensions()
    }

    fn backend(&self) -> CaptureBackend {
        CaptureBackend::Wayland
    }
}

#[allow(dead_code)]
fn _unused_keymap_check() {
    let _ = vk_to_x11_keysym(0x41);
}
