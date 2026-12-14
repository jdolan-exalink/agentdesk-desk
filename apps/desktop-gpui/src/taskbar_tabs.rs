//! Windows: una miniatura por sesión al pasar el mouse sobre el ícono de AgentDesk en la
//! barra de tareas (como las pestañas de un navegador).
//!
//! Para cada pestaña de una ventana de conexiones con 2 o más pestañas se crea una ventana
//! "representante" invisible y se registra con `ITaskbarList3::RegisterTab`. La barra de
//! tareas muestra entonces una miniatura por pestaña (con la imagen de la pantalla remota)
//! en lugar de una sola por ventana. Al hacer clic en una, se trae la ventana y se activa
//! esa pestaña; la X de la miniatura desconecta esa sesión, igual que la X de la pestaña.
//!
//! Todo corre en un hilo propio con su bucle de mensajes: la UI (GPUI) sólo manda órdenes
//! y recibe pedidos por `session_switcher`, nunca se la toca desde acá.

use crate::session_switcher::{self, Request};
use std::collections::HashMap;
use std::sync::mpsc::{channel, Sender};
use std::sync::{Mutex, OnceLock};

use windows::core::{w, PCWSTR};
use windows::Win32::Foundation::{BOOL, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Dwm::{
    DwmInvalidateIconicBitmaps, DwmSetIconicLivePreviewBitmap, DwmSetIconicThumbnail, DwmSetWindowAttribute,
    DWMWA_FORCE_ICONIC_REPRESENTATION, DWMWA_HAS_ICONIC_BITMAP,
};
use windows::Win32::Graphics::Gdi::{
    ClientToScreen, CreateCompatibleDC, CreateDIBSection, CreateFontW, DeleteDC, DeleteObject, DrawTextW, ExtTextOutW,
    GdiFlush, GetTextExtentPoint32W, SelectObject, SetBkMode, SetTextColor, BITMAPINFO, BITMAPINFOHEADER,
    BI_RGB, DIB_RGB_COLORS, DT_CENTER, DT_END_ELLIPSIS, DT_SINGLELINE, DT_VCENTER, ETO_OPTIONS, HBITMAP,
    HGDIOBJ, TRANSPARENT,
};
use windows::Win32::Storage::Xps::{PrintWindow, PRINT_WINDOW_FLAGS};
use windows::Win32::System::Com::{CoCreateInstance, CoInitializeEx, CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Threading::GetCurrentThreadId;
use windows::Win32::UI::Shell::{ITaskbarList3, TaskbarList};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, KillTimer, SetTimer, WM_TIMER, DestroyWindow, DispatchMessageW, GetClientRect, GetMessageW,
    GetWindowLongPtrW, GetWindowPlacement, GetWindowRect, IsIconic, LoadImageW, PeekMessageW, PostMessageW, PostThreadMessageW, RegisterClassW,
    SendMessageW, SetForegroundWindow, SetWindowLongPtrW, SetWindowTextW, ShowWindow,
    TranslateMessage, GWLP_USERDATA, ICON_BIG, ICON_SMALL, IMAGE_ICON, LR_DEFAULTCOLOR, MSG,
    PM_NOREMOVE, SC_CLOSE, SW_RESTORE, WA_INACTIVE, WM_ACTIVATE, WM_APP, WM_CLOSE,
    WINDOWPLACEMENT, WM_DWMSENDICONICLIVEPREVIEWBITMAP, WM_DWMSENDICONICTHUMBNAIL, WM_NCDESTROY, WM_SETICON, WM_SYSCOMMAND, WNDCLASSW, WS_CAPTION,
    WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_POPUP, WS_SYSMENU,
};

/// Tamaño máximo con el que se guarda la imagen de cada sesión. La miniatura pide mucho
/// menos, pero la vista previa (apoyar el mouse sobre la miniatura) ocupa la ventana entera.
const THUMB_MAX_W: u32 = 1600;
const THUMB_MAX_H: u32 = 1000;

/// Al apoyar el mouse en una miniatura la ventana pasa a esa pestaña; se espera este tiempo
/// (ms) a que se redibuje antes de copiarla para la vista previa.
const PEEK_CAPTURE_MS: u32 = 150;
const PEEK_TIMER_ID: usize = 1;
/// PW_CLIENTONLY | PW_RENDERFULLCONTENT: sólo el área de la ventana, incluido lo que dibuja
/// la GPU (sin la segunda, una ventana DirectX sale negra).
const PW_CLIENT_FULL: PRINT_WINDOW_FLAGS = PRINT_WINDOW_FLAGS(0x1 | 0x2);

enum Cmd {
    Sync { main: isize, tabs: Vec<(u64, String)>, active: Option<u64> },
    Forget { main: isize },
    Thumb(u64),
}

struct Worker {
    tx: Sender<Cmd>,
    thread_id: u32,
}

static WORKER: OnceLock<Option<Worker>> = OnceLock::new();
/// Imagen reducida (BGRA) de cada sesión.
static THUMBS: Mutex<Option<HashMap<u64, (u32, u32, Vec<u8>)>>> = Mutex::new(None);
/// Último estado enviado por ventana, para no mandar órdenes repetidas.
static LAST: Mutex<Option<HashMap<isize, (Vec<(u64, String)>, Option<u64>)>>> = Mutex::new(None);
/// Pestaña visible de cada ventana, según la última orden que llegó al hilo de la barra.
static ACTIVE: Mutex<Option<HashMap<isize, u64>>> = Mutex::new(None);

/// HWND de una ventana GPUI.
pub fn hwnd_of(window: &gpui_kit::Window) -> Option<isize> {
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    let handle = HasWindowHandle::window_handle(window).ok()?;
    match handle.as_raw() {
        RawWindowHandle::Win32(h) => Some(h.hwnd.get()),
        _ => None,
    }
}

/// Publica las pestañas de la ventana `main`. Con menos de 2 pestañas se deja la miniatura
/// normal de la ventana (no se registra nada).
pub fn sync(main: isize, tabs: Vec<(u64, String)>, active: Option<u64>) {
    if tabs.len() < 2 {
        forget(main);
        return;
    }
    {
        let mut last = LAST.lock().unwrap_or_else(|e| e.into_inner());
        let map = last.get_or_insert_with(HashMap::new);
        let state = (tabs.clone(), active);
        if map.get(&main) == Some(&state) {
            return;
        }
        map.insert(main, state);
    }
    send(Cmd::Sync { main, tabs, active });
}

/// La ventana se cerró o le queda una sola pestaña: vuelve la miniatura normal.
pub fn forget(main: isize) {
    let had = {
        let mut last = LAST.lock().unwrap_or_else(|e| e.into_inner());
        last.get_or_insert_with(HashMap::new).remove(&main).is_some()
    };
    if had {
        send(Cmd::Forget { main });
    }
}

/// ¿La ventana `main` tiene sus pestañas en la barra de tareas? (sólo entonces vale la pena
/// preparar imágenes).
pub fn is_registered(main: isize) -> bool {
    LAST.lock().unwrap_or_else(|e| e.into_inner()).as_ref().is_some_and(|m| m.contains_key(&main))
}

/// Nueva imagen (BGRA, `w`×`h`) de la sesión `key`: se guarda reducida y se pide a la barra
/// que redibuje la miniatura.
pub fn set_frame(key: u64, w: u32, h: u32, bgra: &[u8]) {
    let Some((tw, th, small)) = downscale(w, h, bgra, THUMB_MAX_W, THUMB_MAX_H) else { return };
    THUMBS.lock().unwrap_or_else(|e| e.into_inner()).get_or_insert_with(HashMap::new).insert(key, (tw, th, small));
    send(Cmd::Thumb(key));
}

/// Un tramo de texto de una terminal: (texto, color de letra, color de fondo, negrita), con
/// colores `0xRRGGBB`.
pub type TermRun = (String, u32, u32, bool);

/// Pantalla de una terminal (SSH) de la sesión `key`: se dibuja como se ve en la pestaña
/// (letra monoespaciada, colores) y se guarda como su imagen, igual que la de un escritorio.
pub fn set_term_frame(key: u64, rows: &[Vec<TermRun>], bg: u32) {
    if let Some((w, h, bgra)) = unsafe { render_terminal(rows, bg) } {
        set_frame(key, w, h, &bgra);
    }
}

/// `0xRRGGBB` → COLORREF (`0x00BBGGRR`).
fn colorref(c: u32) -> windows::Win32::Foundation::COLORREF {
    windows::Win32::Foundation::COLORREF(((c & 0xFF) << 16) | (c & 0xFF00) | ((c >> 16) & 0xFF))
}

/// Dibuja las filas de una terminal en un mapa de bits BGRA del tamaño real de la pestaña
/// (Consolas 14 px, 19 px por renglón, margen de 8 px), con GDI en memoria.
unsafe fn render_terminal(rows: &[Vec<TermRun>], bg: u32) -> Option<(u32, u32, Vec<u8>)> {
    const FONT_PX: i32 = 14;
    const LINE_H: i32 = 19;
    const PAD: i32 = 8;
    let cols = rows.iter().map(|r| r.iter().map(|t| t.0.chars().count()).sum::<usize>()).max().unwrap_or(0).max(20);
    let nrows = rows.len().max(5);

    let dc = CreateCompatibleDC(None);
    if dc.is_invalid() {
        return None;
    }
    let mk_font = |weight: i32| {
        CreateFontW(-FONT_PX, 0, 0, 0, weight, 0, 0, 0, 0, 0, 0, 5 /* CLEARTYPE_QUALITY */, 0x31 /* FIXED_PITCH | FF_MODERN */, w!("Consolas"))
    };
    let font = mk_font(400);
    let bold = mk_font(700);
    let old_font = SelectObject(dc, HGDIOBJ(font.0));
    // Ancho de celda real de la fuente (Consolas a 14 px ≈ 8 px).
    let mut sz = windows::Win32::Foundation::SIZE::default();
    let m: Vec<u16> = "M".encode_utf16().collect();
    let cw = if GetTextExtentPoint32W(dc, &m, &mut sz).as_bool() && sz.cx > 0 { sz.cx } else { 8 };

    let w = (PAD * 2 + cw * cols as i32).clamp(64, 4096) as u32;
    let h = (PAD + LINE_H * nrows as i32 + PAD).clamp(48, 4096) as u32;
    let bmi = BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: w as i32,
            biHeight: -(h as i32),
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB.0,
            ..Default::default()
        },
        ..Default::default()
    };
    let mut bits: *mut core::ffi::c_void = std::ptr::null_mut();
    let Ok(bmp) = CreateDIBSection(None, &bmi, DIB_RGB_COLORS, &mut bits, None, 0) else {
        SelectObject(dc, old_font);
        let _ = DeleteObject(HGDIOBJ(font.0));
        let _ = DeleteObject(HGDIOBJ(bold.0));
        let _ = DeleteDC(dc);
        return None;
    };
    let mut out = None;
    if !bits.is_null() {
        let px = std::slice::from_raw_parts_mut(bits as *mut u8, (w * h * 4) as usize);
        let bgra = |c: u32| [(c & 0xFF) as u8, ((c >> 8) & 0xFF) as u8, ((c >> 16) & 0xFF) as u8, 0xFF];
        // Fondo general y fondos de cada tramo, pintados directo en los píxeles.
        let base = bgra(bg);
        for c in px.chunks_exact_mut(4) {
            c.copy_from_slice(&base);
        }
        for (ri, runs) in rows.iter().enumerate() {
            let y0 = PAD + ri as i32 * LINE_H;
            let mut col = 0i32;
            for (text, _, rbg, _) in runs {
                let n = text.chars().count() as i32;
                if *rbg != bg {
                    let c = bgra(*rbg);
                    for y in y0.max(0)..(y0 + LINE_H).min(h as i32) {
                        for x in (PAD + col * cw).max(0)..(PAD + (col + n) * cw).min(w as i32) {
                            let i = ((y as u32 * w + x as u32) * 4) as usize;
                            px[i..i + 4].copy_from_slice(&c);
                        }
                    }
                }
                col += n;
            }
        }
        let old_bmp = SelectObject(dc, HGDIOBJ(bmp.0));
        SetBkMode(dc, TRANSPARENT);
        for (ri, runs) in rows.iter().enumerate() {
            let y = PAD + ri as i32 * LINE_H + (LINE_H - FONT_PX) / 2 - 1;
            let mut col = 0i32;
            for (text, fg, _, is_bold) in runs {
                let n = text.chars().count() as i32;
                if !text.trim().is_empty() {
                    SelectObject(dc, HGDIOBJ(if *is_bold { bold.0 } else { font.0 }));
                    SetTextColor(dc, colorref(*fg));
                    // Cada carácter en su celda (así un glifo de otra fuente no corre el resto).
                    let mut s: Vec<u16> = Vec::with_capacity(text.len());
                    let mut dx: Vec<i32> = Vec::with_capacity(text.len());
                    for ch in text.chars() {
                        let mut buf = [0u16; 2];
                        let u = ch.encode_utf16(&mut buf);
                        for (k, unit) in u.iter().enumerate() {
                            s.push(*unit);
                            dx.push(if k == 0 && u.len() == 1 { cw } else if k == 0 { 0 } else { cw });
                        }
                    }
                    let _ = ExtTextOutW(dc, PAD + col * cw, y, ETO_OPTIONS(0), None, PCWSTR(s.as_ptr()), s.len() as u32, Some(dx.as_ptr()));
                }
                col += n;
            }
        }
        let _ = GdiFlush();
        SelectObject(dc, old_bmp);
        // GDI deja el alfa en 0 donde dibuja: todo opaco.
        let mut v = px.to_vec();
        for c in v.chunks_exact_mut(4) {
            c[3] = 255;
        }
        out = Some((w, h, v));
    }
    SelectObject(dc, old_font);
    let _ = DeleteObject(HGDIOBJ(font.0));
    let _ = DeleteObject(HGDIOBJ(bold.0));
    let _ = DeleteObject(HGDIOBJ(bmp.0));
    let _ = DeleteDC(dc);
    out
}

/// Olvida la imagen de sesiones que ya no existen.
pub fn retain_frames(alive: &[u64]) {
    if let Some(m) = THUMBS.lock().unwrap_or_else(|e| e.into_inner()).as_mut() {
        m.retain(|k, _| alive.contains(k));
    }
}

fn send(cmd: Cmd) {
    let Some(w) = WORKER.get_or_init(start_worker) else { return };
    if w.tx.send(cmd).is_ok() {
        unsafe {
            let _ = PostThreadMessageW(w.thread_id, WM_APP, WPARAM(0), LPARAM(0));
        }
    }
}

/// Reducción por promedio de bloques (se ve mucho mejor que tomar un píxel suelto).
fn downscale(w: u32, h: u32, bgra: &[u8], max_w: u32, max_h: u32) -> Option<(u32, u32, Vec<u8>)> {
    if w == 0 || h == 0 || bgra.len() < (w as usize) * (h as usize) * 4 {
        return None;
    }
    let scale = (max_w as f32 / w as f32).min(max_h as f32 / h as f32).min(1.0);
    let tw = ((w as f32 * scale).round() as u32).max(1);
    let th = ((h as f32 * scale).round() as u32).max(1);
    let mut out = vec![0u8; (tw * th * 4) as usize];
    for ty in 0..th {
        let y0 = ty * h / th;
        let y1 = ((ty + 1) * h / th).max(y0 + 1).min(h);
        for tx in 0..tw {
            let x0 = tx * w / tw;
            let x1 = ((tx + 1) * w / tw).max(x0 + 1).min(w);
            // Como mucho 4×4 muestras por bloque: suficiente y barato.
            let sy = ((y1 - y0) / 4).max(1);
            let sx = ((x1 - x0) / 4).max(1);
            let (mut b, mut g, mut r, mut n) = (0u32, 0u32, 0u32, 0u32);
            let mut y = y0;
            while y < y1 {
                let mut x = x0;
                while x < x1 {
                    let i = ((y * w + x) * 4) as usize;
                    b += bgra[i] as u32;
                    g += bgra[i + 1] as u32;
                    r += bgra[i + 2] as u32;
                    n += 1;
                    x += sx;
                }
                y += sy;
            }
            let o = ((ty * tw + tx) * 4) as usize;
            out[o] = (b / n) as u8;
            out[o + 1] = (g / n) as u8;
            out[o + 2] = (r / n) as u8;
            out[o + 3] = 255;
        }
    }
    Some((tw, th, out))
}

// ───────────────────────────── hilo de la barra de tareas ─────────────────────────────

/// Datos de cada ventana representante (apuntados desde GWLP_USERDATA).
struct Proxy {
    key: u64,
    main: isize,
    label: String,
}

struct Registered {
    hwnd: isize,
    key: u64,
}

fn start_worker() -> Option<Worker> {
    let (tx, rx) = channel::<Cmd>();
    let (id_tx, id_rx) = channel::<Option<u32>>();
    std::thread::Builder::new()
        .name("agentdesk-taskbar-tabs".into())
        .spawn(move || unsafe {
            let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
            let taskbar: Option<ITaskbarList3> = CoCreateInstance(&TaskbarList, None, CLSCTX_INPROC_SERVER).ok();
            let Some(taskbar) = taskbar.filter(|t| t.HrInit().is_ok()) else {
                crate::startup_log("taskbar-tabs: ITaskbarList3 no disponible");
                let _ = id_tx.send(None);
                return;
            };
            let Ok(hinst) = GetModuleHandleW(None) else {
                let _ = id_tx.send(None);
                return;
            };
            let class = w!("AgentDeskTabProxy");
            let wc = WNDCLASSW { lpfnWndProc: Some(proxy_wndproc), hInstance: hinst.into(), lpszClassName: class, ..Default::default() };
            RegisterClassW(&wc);
            // Crea la cola de mensajes del hilo antes de anunciar su id.
            let mut msg = MSG::default();
            let _ = PeekMessageW(&mut msg, None, 0, 0, PM_NOREMOVE);
            let _ = id_tx.send(Some(GetCurrentThreadId()));

            let mut windows: HashMap<isize, Vec<Registered>> = HashMap::new();
            while GetMessageW(&mut msg, None, 0, 0).as_bool() {
                if msg.hwnd.0.is_null() && msg.message == WM_APP {
                    while let Ok(cmd) = rx.try_recv() {
                        handle_cmd(&taskbar, &mut windows, hinst.0 as isize, class, cmd);
                    }
                    continue;
                }
                let _ = TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
        })
        .ok()?;
    let thread_id = id_rx.recv().ok().flatten()?;
    Some(Worker { tx, thread_id })
}

unsafe fn handle_cmd(
    taskbar: &ITaskbarList3,
    windows: &mut HashMap<isize, Vec<Registered>>,
    hinst: isize,
    class: PCWSTR,
    cmd: Cmd,
) {
    match cmd {
        Cmd::Forget { main } => {
            ACTIVE.lock().unwrap_or_else(|e| e.into_inner()).get_or_insert_with(HashMap::new).remove(&main);
            for r in windows.remove(&main).unwrap_or_default() {
                destroy_proxy(taskbar, r.hwnd);
            }
        }
        Cmd::Thumb(key) => {
            for r in windows.values().flatten().filter(|r| r.key == key) {
                let _ = DwmInvalidateIconicBitmaps(HWND(r.hwnd as *mut _));
            }
        }
        Cmd::Sync { main, tabs, active } => {
            let mainh = HWND(main as *mut _);
            let list = windows.entry(main).or_default();
            // Las que ya no están en esta ventana (cerradas o pasadas a otra).
            list.retain(|r| {
                let keep = tabs.iter().any(|(k, _)| *k == r.key);
                if !keep {
                    destroy_proxy(taskbar, r.hwnd);
                }
                keep
            });
            for (key, label) in &tabs {
                if let Some(r) = list.iter().find(|r| r.key == *key) {
                    let p = GetWindowLongPtrW(HWND(r.hwnd as *mut _), GWLP_USERDATA) as *mut Proxy;
                    if !p.is_null() && (*p).label != *label {
                        (*p).label = label.clone();
                        set_text(r.hwnd, label);
                        let _ = DwmInvalidateIconicBitmaps(HWND(r.hwnd as *mut _));
                    }
                    continue;
                }
                if let Some(h) = create_proxy(hinst, class, *key, main, label) {
                    if taskbar.RegisterTab(HWND(h as *mut _), mainh).is_ok() {
                        list.push(Registered { hwnd: h, key: *key });
                    } else {
                        let _ = DestroyWindow(HWND(h as *mut _));
                    }
                }
            }
            // Mismo orden que las pestañas: cada una va al final, en orden.
            for (key, _) in &tabs {
                if let Some(r) = list.iter().find(|r| r.key == *key) {
                    let _ = taskbar.SetTabOrder(HWND(r.hwnd as *mut _), HWND::default());
                }
            }
            if let Some(r) = active.and_then(|a| list.iter().find(|r| r.key == a)) {
                let _ = taskbar.SetTabActive(HWND(r.hwnd as *mut _), mainh, 0);
            }
            // Cambió la pestaña visible: las vistas previas guardadas de las otras ya no
            // sirven (mostraban la ventana con otra pestaña); Windows las vuelve a pedir.
            let prev = {
                let mut a = ACTIVE.lock().unwrap_or_else(|e| e.into_inner());
                let map = a.get_or_insert_with(HashMap::new);
                match active {
                    Some(k) => map.insert(main, k),
                    None => map.remove(&main),
                }
            };
            if prev.is_some() && prev != active {
                for r in list.iter().filter(|r| Some(r.key) != active) {
                    let _ = DwmInvalidateIconicBitmaps(HWND(r.hwnd as *mut _));
                }
            }
        }
    }
}

unsafe fn create_proxy(hinst: isize, class: PCWSTR, key: u64, main: isize, label: &str) -> Option<isize> {
    let title: Vec<u16> = label.encode_utf16().chain(std::iter::once(0)).collect();
    let hwnd = CreateWindowExW(
        WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
        class,
        PCWSTR(title.as_ptr()),
        WS_POPUP | WS_CAPTION | WS_SYSMENU,
        -32000,
        -32000,
        10,
        10,
        None,
        None,
        windows::Win32::Foundation::HINSTANCE(hinst as *mut _),
        None,
    )
    .ok()?;
    let proxy = Box::new(Proxy { key, main, label: label.to_string() });
    SetWindowLongPtrW(hwnd, GWLP_USERDATA, Box::into_raw(proxy) as isize);
    let on = BOOL(1);
    let sz = std::mem::size_of::<BOOL>() as u32;
    let p = &on as *const BOOL as *const core::ffi::c_void;
    let _ = DwmSetWindowAttribute(hwnd, DWMWA_FORCE_ICONIC_REPRESENTATION, p, sz);
    let _ = DwmSetWindowAttribute(hwnd, DWMWA_HAS_ICONIC_BITMAP, p, sz);
    // La vista previa al apoyar el mouse en la miniatura (Aero Peek) se arma con la imagen
    // de la sesión en WM_DWMSENDICONICLIVEPREVIEWBITMAP; sin eso Windows muestra la ventana
    // gris "cargando".
    let hmod = windows::Win32::Foundation::HINSTANCE(hinst as *mut _);
    if let Ok(big) = LoadImageW(hmod, PCWSTR(1 as *const u16), IMAGE_ICON, 32, 32, LR_DEFAULTCOLOR) {
        let _ = SendMessageW(hwnd, WM_SETICON, WPARAM(ICON_BIG as usize), LPARAM(big.0 as isize));
    }
    if let Ok(small) = LoadImageW(hmod, PCWSTR(1 as *const u16), IMAGE_ICON, 16, 16, LR_DEFAULTCOLOR) {
        let _ = SendMessageW(hwnd, WM_SETICON, WPARAM(ICON_SMALL as usize), LPARAM(small.0 as isize));
    }
    Some(hwnd.0 as isize)
}

unsafe fn destroy_proxy(taskbar: &ITaskbarList3, hwnd: isize) {
    let h = HWND(hwnd as *mut _);
    let _ = taskbar.UnregisterTab(h);
    let _ = DestroyWindow(h);
}

unsafe fn set_text(hwnd: isize, label: &str) {
    let t: Vec<u16> = label.encode_utf16().chain(std::iter::once(0)).collect();
    let _ = SetWindowTextW(HWND(hwnd as *mut _), PCWSTR(t.as_ptr()));
}

unsafe extern "system" fn proxy_wndproc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    let p = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut Proxy;
    if p.is_null() {
        return DefWindowProcW(hwnd, msg, wparam, lparam);
    }
    match msg {
        // Clic en la miniatura: traer la ventana y mostrar esa pestaña.
        WM_ACTIVATE => {
            if (wparam.0 & 0xFFFF) as u32 != WA_INACTIVE {
                let main = HWND((*p).main as *mut _);
                if IsIconic(main).as_bool() {
                    let _ = ShowWindow(main, SW_RESTORE);
                }
                let _ = SetForegroundWindow(main);
                session_switcher::request(Request::Focus((*p).key));
            }
            LRESULT(0)
        }
        // La X de la miniatura: desconectar esa sesión (como la X de la pestaña). La
        // ventana representante se destruye cuando la pestaña desaparece.
        WM_CLOSE => {
            session_switcher::request(Request::Close((*p).key));
            LRESULT(0)
        }
        // Minimizar/maximizar/restaurar desde el menú de la miniatura van a la ventana real.
        WM_SYSCOMMAND => {
            if (wparam.0 & 0xFFF0) as u32 == SC_CLOSE {
                session_switcher::request(Request::Close((*p).key));
            } else {
                let _ = PostMessageW(HWND((*p).main as *mut _), WM_SYSCOMMAND, wparam, lparam);
            }
            LRESULT(0)
        }
        WM_DWMSENDICONICTHUMBNAIL => {
            let max_w = ((lparam.0 as usize >> 16) & 0xFFFF) as u32;
            let max_h = (lparam.0 as usize & 0xFFFF) as u32;
            if let Some(bmp) = thumbnail_bitmap((*p).key, &(*p).label, max_w, max_h) {
                let _ = DwmSetIconicThumbnail(hwnd, bmp, 0);
                let _ = DeleteObject(HGDIOBJ(bmp.0));
            }
            LRESULT(0)
        }
        // Vista previa (mouse sobre la miniatura): la ventana real pasa a esa pestaña y se
        // muestra tal cual, con la pestaña elegida marcada arriba. Mientras se redibuja se
        // pone la imagen de la sesión en el lugar de su área; enseguida se reemplaza por la
        // copia de la ventana.
        WM_DWMSENDICONICLIVEPREVIEWBITMAP => {
            let key = (*p).key;
            let main = HWND((*p).main as *mut _);
            let shown = ACTIVE.lock().unwrap_or_else(|e| e.into_inner()).as_ref().and_then(|m| m.get(&(*p).main).copied());
            if shown == Some(key) && set_window_preview(hwnd, main) {
                return LRESULT(0);
            }
            session_switcher::request(Request::Show(key));
            let (w, h, off) = preview_geometry(main);
            if let Some(bmp) = session_bitmap(key, &(*p).label, w, h) {
                let _ = DwmSetIconicLivePreviewBitmap(hwnd, bmp, Some(&off as *const POINT), 0);
                let _ = DeleteObject(HGDIOBJ(bmp.0));
            }
            if !IsIconic(main).as_bool() {
                SetTimer(hwnd, PEEK_TIMER_ID, PEEK_CAPTURE_MS, None);
            }
            LRESULT(0)
        }
        WM_TIMER if wparam.0 == PEEK_TIMER_ID => {
            let _ = KillTimer(hwnd, PEEK_TIMER_ID);
            set_window_preview(hwnd, HWND((*p).main as *mut _));
            LRESULT(0)
        }
        WM_NCDESTROY => {
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
            drop(Box::from_raw(p));
            DefWindowProcW(hwnd, msg, wparam, lparam)
        }
        _ => DefWindowProcW(hwnd, msg, wparam, lparam),
    }
}

/// Copia el área de la ventana real (como se ve ahora) y la pone como vista previa de la
/// representante `proxy`. Falla si está minimizada o la copia sale vacía (toda de un color).
unsafe fn set_window_preview(proxy: HWND, main: HWND) -> bool {
    if IsIconic(main).as_bool() {
        return false;
    }
    let (w, h, off) = preview_geometry(main);
    let Some(bmp) = capture_client(main, w, h) else { return false };
    let ok = DwmSetIconicLivePreviewBitmap(proxy, bmp, Some(&off as *const POINT), 0).is_ok();
    let _ = DeleteObject(HGDIOBJ(bmp.0));
    ok
}

/// El área de la ventana `main` (`w`×`h`) en un mapa de bits, con `PrintWindow`.
unsafe fn capture_client(main: HWND, w: u32, h: u32) -> Option<HBITMAP> {
    let bmi = BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: w as i32,
            biHeight: -(h as i32),
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB.0,
            ..Default::default()
        },
        ..Default::default()
    };
    let mut bits: *mut core::ffi::c_void = std::ptr::null_mut();
    let bmp = CreateDIBSection(None, &bmi, DIB_RGB_COLORS, &mut bits, None, 0).ok()?;
    let dc = CreateCompatibleDC(None);
    if bits.is_null() || dc.is_invalid() {
        let _ = DeleteObject(HGDIOBJ(bmp.0));
        return None;
    }
    let old = SelectObject(dc, HGDIOBJ(bmp.0));
    let printed = PrintWindow(main, dc, PW_CLIENT_FULL).as_bool();
    let _ = GdiFlush();
    SelectObject(dc, old);
    let _ = DeleteDC(dc);
    let px = std::slice::from_raw_parts_mut(bits as *mut u8, (w * h * 4) as usize);
    if !printed || is_flat(px) {
        let _ = DeleteObject(HGDIOBJ(bmp.0));
        return None;
    }
    // GDI/DWM pueden dejar el alfa en 0: la vista previa tiene que ser opaca.
    for c in px.chunks_exact_mut(4) {
        c[3] = 255;
    }
    Some(bmp)
}

/// ¿Todos los píxeles (BGRA) del mismo color? (una copia que salió vacía).
fn is_flat(px: &[u8]) -> bool {
    let mut it = px.chunks_exact(4);
    let Some(first) = it.next() else { return true };
    it.all(|c| c[..3] == first[..3])
}

/// Tamaño del área de la ventana real y su desplazamiento dentro del marco, para la vista
/// previa. Minimizada, se usa el tamaño que tenía antes de minimizarse.
unsafe fn preview_geometry(main: HWND) -> (u32, u32, POINT) {
    let mut cr = RECT::default();
    let mut wr = RECT::default();
    let _ = GetClientRect(main, &mut cr);
    let _ = GetWindowRect(main, &mut wr);
    let mut pt = POINT { x: 0, y: 0 };
    let _ = ClientToScreen(main, &mut pt);
    let (mut w, mut h) = ((cr.right - cr.left).max(0) as u32, (cr.bottom - cr.top).max(0) as u32);
    let mut off = POINT { x: (pt.x - wr.left).max(0), y: (pt.y - wr.top).max(0) };
    if IsIconic(main).as_bool() || w < 32 || h < 32 {
        let mut wp = WINDOWPLACEMENT { length: std::mem::size_of::<WINDOWPLACEMENT>() as u32, ..Default::default() };
        if GetWindowPlacement(main, &mut wp).is_ok() {
            let r = wp.rcNormalPosition;
            w = (r.right - r.left).max(0) as u32;
            h = (r.bottom - r.top).max(0) as u32;
        }
        off = POINT { x: 0, y: 0 };
    }
    (w.clamp(64, 7680), h.clamp(64, 4320), off)
}

/// Mapa de bits para la miniatura: la imagen de la sesión ajustada a lo que pide la barra,
/// o (todavía sin imagen) un cartel oscuro con el nombre del equipo.
unsafe fn thumbnail_bitmap(key: u64, label: &str, max_w: u32, max_h: u32) -> Option<HBITMAP> {
    if max_w == 0 || max_h == 0 {
        return None;
    }
    let dims = THUMBS.lock().unwrap_or_else(|e| e.into_inner()).as_ref().and_then(|m| m.get(&key).map(|f| (f.0, f.1)));
    let (w, h) = match dims {
        Some((fw, fh)) => {
            let s = (max_w as f32 / fw as f32).min(max_h as f32 / fh as f32);
            (((fw as f32 * s) as u32).clamp(1, max_w), ((fh as f32 * s) as u32).clamp(1, max_h))
        }
        None => (max_w.min(max_h * 16 / 10).max(1), max_h.min(max_w * 10 / 16).max(1)),
    };
    session_bitmap(key, label, w, h)
}

/// Mapa de bits `w`×`h` con la imagen de la sesión centrada y ajustada (fondo oscuro en lo
/// que sobra), o el cartel con el nombre si todavía no hay imagen.
unsafe fn session_bitmap(key: u64, label: &str, w: u32, h: u32) -> Option<HBITMAP> {
    if w == 0 || h == 0 {
        return None;
    }
    let frame = THUMBS.lock().unwrap_or_else(|e| e.into_inner()).as_ref().and_then(|m| m.get(&key).cloned());
    let bmi = BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: w as i32,
            biHeight: -(h as i32), // de arriba hacia abajo
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB.0,
            ..Default::default()
        },
        ..Default::default()
    };
    let mut bits: *mut core::ffi::c_void = std::ptr::null_mut();
    let bmp = CreateDIBSection(None, &bmi, DIB_RGB_COLORS, &mut bits, None, 0).ok()?;
    if bits.is_null() {
        let _ = DeleteObject(HGDIOBJ(bmp.0));
        return None;
    }
    let px = std::slice::from_raw_parts_mut(bits as *mut u8, (w * h * 4) as usize);
    for c in px.chunks_exact_mut(4) {
        c.copy_from_slice(&[0x14, 0x0E, 0x0B, 0xFF]); // #0B0E14 en BGRA
    }
    match frame {
        Some((fw, fh, src)) => blit_fit(px, w, h, fw, fh, &src),
        None => {
            let dc = CreateCompatibleDC(None);
            if !dc.is_invalid() {
                let old = SelectObject(dc, HGDIOBJ(bmp.0));
                let font = CreateFontW(
                    -((h as i32 / 7).clamp(12, 28)),
                    0,
                    0,
                    0,
                    600,
                    0,
                    0,
                    0,
                    0,
                    0,
                    0,
                    5, // CLEARTYPE_QUALITY
                    0,
                    w!("Segoe UI"),
                );
                let old_font = SelectObject(dc, HGDIOBJ(font.0));
                SetBkMode(dc, TRANSPARENT);
                SetTextColor(dc, windows::Win32::Foundation::COLORREF(0x00F2ECE9));
                let mut text: Vec<u16> = label.encode_utf16().collect();
                let mut rc = RECT { left: 8, top: 0, right: w as i32 - 8, bottom: h as i32 };
                DrawTextW(dc, &mut text, &mut rc, DT_CENTER | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS);
                let _ = GdiFlush();
                SelectObject(dc, old_font);
                let _ = DeleteObject(HGDIOBJ(font.0));
                SelectObject(dc, old);
                let _ = DeleteDC(dc);
            }
            // GDI deja el alfa en 0 donde dibuja: DWM necesita todo opaco.
            for c in px.chunks_exact_mut(4) {
                c[3] = 255;
            }
        }
    }
    Some(bmp)
}

/// Copia `src` (`fw`×`fh`) en `dst` (`w`×`h`), centrada y ajustada sin deformar. Al achicar
/// se promedia (se lee mejor el texto de una consola); al agrandar, vecino más cercano.
fn blit_fit(dst: &mut [u8], w: u32, h: u32, fw: u32, fh: u32, src: &[u8]) {
    if fw == 0 || fh == 0 || w == 0 || h == 0 {
        return;
    }
    let s = (w as f32 / fw as f32).min(h as f32 / fh as f32);
    let tw = ((fw as f32 * s).round() as u32).clamp(1, w);
    let th = ((fh as f32 * s).round() as u32).clamp(1, h);
    let small;
    let (sw, sh, img): (u32, u32, &[u8]) = if tw < fw {
        match downscale(fw, fh, src, tw, th) {
            Some((a, b, v)) => {
                small = v;
                (a, b, &small)
            }
            None => return,
        }
    } else {
        (fw, fh, src)
    };
    let (x0, y0) = ((w - tw) / 2, (h - th) / 2);
    for y in 0..th {
        let sy = (y * sh / th).min(sh - 1);
        for x in 0..tw {
            let sx = (x * sw / tw).min(sw - 1);
            let si = ((sy * sw + sx) * 4) as usize;
            let di = (((y0 + y) * w + x0 + x) * 4) as usize;
            dst[di..di + 3].copy_from_slice(&img[si..si + 3]);
            dst[di + 3] = 255;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{blit_fit, downscale, is_flat};

    #[::core::prelude::v1::test]
    fn flat_capture_is_detected() {
        assert!(is_flat(&[0, 0, 0, 0, 0, 0, 0, 255]));
        assert!(!is_flat(&[0, 0, 0, 0, 9, 0, 0, 0]));
    }

    #[::core::prelude::v1::test]
    fn blit_fit_centers_and_letterboxes() {
        // 4×2 blanca en un lienzo 4×4: franjas arriba y abajo sin tocar.
        let src = vec![255u8; 4 * 2 * 4];
        let mut dst = vec![7u8; 4 * 4 * 4];
        blit_fit(&mut dst, 4, 4, 4, 2, &src);
        assert_eq!(&dst[0..4], &[7, 7, 7, 7]);
        assert_eq!(&dst[(4 * 4)..(4 * 4 + 4)], &[255, 255, 255, 255]);
        assert_eq!(&dst[(3 * 4 * 4)..(3 * 4 * 4 + 4)], &[7, 7, 7, 7]);
        // Achicar 8×4 → 4×4: queda 4×2 centrada.
        let big = vec![200u8; 8 * 4 * 4];
        let mut d2 = vec![0u8; 4 * 4 * 4];
        blit_fit(&mut d2, 4, 4, 8, 4, &big);
        assert_eq!(&d2[(4 * 4)..(4 * 4 + 4)], &[200, 200, 200, 255]);
        assert_eq!(&d2[0..4], &[0, 0, 0, 0]);
    }

    #[::core::prelude::v1::test]
    fn downscale_keeps_aspect_and_averages() {
        // 8×4 mitad negra / mitad blanca → 4×2 sigue partida al medio.
        let mut img = vec![0u8; 8 * 4 * 4];
        for y in 0..4 {
            for x in 4..8 {
                let i = (y * 8 + x) * 4;
                img[i..i + 4].copy_from_slice(&[255, 255, 255, 0]);
            }
        }
        let (w, h, out) = downscale(8, 4, &img, 4, 4).unwrap();
        assert_eq!((w, h), (4, 2));
        assert_eq!(&out[0..4], &[0, 0, 0, 255]);
        assert_eq!(&out[(3 * 4)..(3 * 4 + 4)], &[255, 255, 255, 255]);
        assert!(downscale(0, 4, &img, 4, 4).is_none());
    }
}
