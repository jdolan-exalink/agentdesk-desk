//! Arrastrar archivos del equipo remoto al local (Windows).
//!
//! Sin implementar interfaces OLE propias: del lado remoto se leen los elementos seleccionados
//! en la ventana del Explorador (o el escritorio) que está arrastrando, y del lado local la
//! carpeta del Explorador (o el escritorio) donde la persona soltó el botón. Ambos lados usan
//! el modelo de automatización del shell (`IShellWindows`), que debe correr con el usuario de
//! la sesión: un proceso de SYSTEM no ve las ventanas del Explorador del usuario.

use std::path::PathBuf;

use windows::core::{Interface, BSTR, VARIANT};
use windows::Win32::Foundation::{HWND, POINT};
use windows::Win32::System::Com::{
    CoCreateInstance, CoInitializeEx, CoTaskMemFree, CoUninitialize, IDispatch, IServiceProvider,
    CLSCTX_ALL, COINIT_APARTMENTTHREADED,
};
use windows::Win32::UI::Shell::{
    FolderItem, FolderItems, Folder2, IShellBrowser, IShellFolderViewDual, IShellWindows,
    SHGetKnownFolderPath, ShellWindows, FOLDERID_Desktop, KF_FLAG_DEFAULT, SID_STopLevelBrowser,
    SVGIO_BACKGROUND, SWC_DESKTOP, SWFO_NEEDDISPATCH,
};
use windows::Win32::UI::WindowsAndMessaging::{
    GetAncestor, GetClassNameW, GetForegroundWindow, IsWindowVisible, WindowFromPoint, GA_ROOT,
};

const CSIDL_DESKTOP: i32 = 0;

/// COM en un hilo propio (STA), para no depender del estado del hilo que llama.
fn with_com<T: Send + 'static>(f: impl FnOnce() -> T + Send + 'static) -> Option<T> {
    std::thread::spawn(move || unsafe {
        let init = CoInitializeEx(None, COINIT_APARTMENTTHREADED).is_ok();
        let out = f();
        if init {
            CoUninitialize();
        }
        out
    })
    .join()
    .ok()
}

fn class_name(hwnd: HWND) -> String {
    let mut buf = [0u16; 128];
    let n = unsafe { GetClassNameW(hwnd, &mut buf) };
    String::from_utf16_lossy(&buf[..n.max(0) as usize])
}

enum Surface {
    Desktop,
    Explorer(HWND),
}

fn surface_of(hwnd: HWND) -> Option<Surface> {
    if hwnd.0.is_null() {
        return None;
    }
    let root = unsafe { GetAncestor(hwnd, GA_ROOT) };
    let root = if root.0.is_null() { hwnd } else { root };
    match class_name(root).as_str() {
        "Progman" | "WorkerW" => Some(Surface::Desktop),
        "CabinetWClass" | "ExploreWClass" => Some(Surface::Explorer(root)),
        _ => None,
    }
}

/// Vista de carpeta (`IShellFolderViewDual`) de una ventana del shell (`IWebBrowserApp`).
unsafe fn folder_view(browser: &IDispatch) -> Option<(IShellFolderViewDual, HWND)> {
    let sp: IServiceProvider = browser.cast().ok()?;
    let sb: IShellBrowser = sp.QueryService(&SID_STopLevelBrowser).ok()?;
    let view = sb.QueryActiveShellView().ok()?;
    let tab = view.GetWindow().unwrap_or_default();
    let dual: IShellFolderViewDual = view.GetItemObject(SVGIO_BACKGROUND).ok()?;
    Some((dual, tab))
}

unsafe fn view_for(surface: &Surface) -> Option<IShellFolderViewDual> {
    let windows: IShellWindows = CoCreateInstance(&ShellWindows, None, CLSCTX_ALL).ok()?;
    match surface {
        Surface::Desktop => {
            let loc = VARIANT::from(CSIDL_DESKTOP);
            let empty = VARIANT::default();
            let mut hwnd = 0i32;
            let disp = windows.FindWindowSW(&loc, &empty, SWC_DESKTOP, &mut hwnd, SWFO_NEEDDISPATCH).ok()?;
            folder_view(&disp).map(|(v, _)| v)
        }
        Surface::Explorer(root) => {
            let count = windows.Count().ok()?;
            let mut fallback = None;
            for i in 0..count {
                let Ok(disp) = windows.Item(&VARIANT::from(i)) else { continue };
                let Ok(app) = disp.cast::<windows::Win32::UI::Shell::IWebBrowserApp>() else { continue };
                let Ok(h) = app.HWND() else { continue };
                if h.0 as isize != root.0 as isize {
                    continue;
                }
                // Explorador con pestañas (Windows 11): todas comparten la ventana; la pestaña
                // activa es la única con su vista visible.
                if let Some((view, tab)) = folder_view(&disp) {
                    if !tab.0.is_null() && IsWindowVisible(tab).as_bool() {
                        return Some(view);
                    }
                    fallback.get_or_insert(view);
                }
            }
            fallback
        }
    }
}

unsafe fn item_path(item: &FolderItem) -> Option<PathBuf> {
    let p: BSTR = item.Path().ok()?;
    let p = PathBuf::from(p.to_string());
    // Solo archivos y carpetas reales (no "Este equipo", bibliotecas, etc.).
    p.exists().then_some(p)
}

/// Remoto: lo que la persona está arrastrando, es decir lo seleccionado en el Explorador o el
/// escritorio que tiene el foco (al empezar a arrastrar, Explorer selecciona lo arrastrado).
pub fn dragged_selection() -> Vec<PathBuf> {
    with_com(|| unsafe {
        let Some(surface) = surface_of(GetForegroundWindow()) else { return Vec::new() };
        let Some(view) = view_for(&surface) else { return Vec::new() };
        let Ok(items): windows::core::Result<FolderItems> = view.SelectedItems() else { return Vec::new() };
        let n = items.Count().unwrap_or(0);
        (0..n)
            .filter_map(|i| items.Item(&VARIANT::from(i)).ok())
            .filter_map(|it| item_path(&it))
            .take(crate::CLIPBOARD_MAX_PATHS)
            .collect()
    })
    .unwrap_or_default()
}

/// Local: carpeta del Explorador o escritorio bajo el punto de pantalla (donde se soltó).
pub fn folder_at_point(x: i32, y: i32) -> Option<PathBuf> {
    with_com(move || unsafe {
        let hwnd = WindowFromPoint(POINT { x, y });
        match surface_of(hwnd)? {
            Surface::Desktop => {
                let p = SHGetKnownFolderPath(&FOLDERID_Desktop, KF_FLAG_DEFAULT, None).ok()?;
                let s = p.to_string().ok();
                CoTaskMemFree(Some(p.0 as *const _));
                s.map(PathBuf::from)
            }
            surface => {
                let view = view_for(&surface)?;
                let folder: Folder2 = view.Folder().ok()?.cast().ok()?;
                let me = folder.Self_().ok()?;
                let p = item_path(&me)?;
                p.is_dir().then_some(p)
            }
        }
    })
    .flatten()
}
