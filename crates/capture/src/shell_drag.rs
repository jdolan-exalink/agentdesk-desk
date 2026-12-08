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
use windows::Win32::System::Com::{IDataObject, DVASPECT_CONTENT, FORMATETC, TYMED_HGLOBAL};
use windows::Win32::System::Memory::{GlobalLock, GlobalUnlock};
use windows::Win32::System::Ole::ReleaseStgMedium;
use windows::Win32::UI::Shell::{
    DragQueryFileW, FolderItem, FolderItems, Folder2, IShellBrowser, IShellFolderViewDual,
    IShellView, IShellWindows, SHGetKnownFolderPath, ShellWindows, FOLDERID_Desktop, HDROP,
    KF_FLAG_DEFAULT, SID_STopLevelBrowser, SVGIO_BACKGROUND, SVGIO_SELECTION, SWC_DESKTOP,
    SWFO_NEEDDISPATCH,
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
unsafe fn folder_view(browser: &IDispatch) -> Option<(IShellView, HWND)> {
    let sp: IServiceProvider = browser.cast().ok()?;
    let sb: IShellBrowser = sp.QueryService(&SID_STopLevelBrowser).ok()?;
    let view = sb.QueryActiveShellView().ok()?;
    let tab = view.GetWindow().unwrap_or_default();
    Some((view, tab))
}

/// Objeto de automatización de la vista. Se pide como `IDispatch` y recién después se pasa a
/// `IShellFolderViewDual`, como hace el propio shell (pedirlo directo puede fallar).
unsafe fn view_dual(view: &IShellView) -> Option<IShellFolderViewDual> {
    let disp: IDispatch = view.GetItemObject(SVGIO_BACKGROUND).ok()?;
    disp.cast().ok()
}

/// Rutas de un `IDataObject` con CF_HDROP.
unsafe fn hdrop_paths(data: &IDataObject) -> Vec<PathBuf> {
    let fmt = FORMATETC {
        cfFormat: 15, // CF_HDROP
        ptd: std::ptr::null_mut(),
        dwAspect: DVASPECT_CONTENT.0,
        lindex: -1,
        tymed: TYMED_HGLOBAL.0 as u32,
    };
    let Ok(mut medium) = data.GetData(&fmt) else { return Vec::new() };
    let mut out = Vec::new();
    let hglobal = medium.u.hGlobal;
    let ptr = GlobalLock(hglobal);
    if !ptr.is_null() {
        let hdrop = HDROP(ptr);
        let count = DragQueryFileW(hdrop, u32::MAX, None);
        for i in 0..count.min(crate::CLIPBOARD_MAX_PATHS as u32) {
            let needed = DragQueryFileW(hdrop, i, None);
            if needed > 0 && needed < 32768 {
                let mut buf = vec![0u16; needed as usize + 1];
                let n = DragQueryFileW(hdrop, i, Some(&mut buf));
                if n > 0 {
                    out.push(PathBuf::from(String::from_utf16_lossy(&buf[..n as usize])));
                }
            }
        }
        let _ = GlobalUnlock(hglobal);
    }
    ReleaseStgMedium(&mut medium);
    out
}

unsafe fn view_for(surface: &Surface) -> Option<IShellView> {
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
    dragged_selection_diag().unwrap_or_default()
}

/// Igual que `dragged_selection`, con el motivo si no encuentra nada (para el log).
pub fn dragged_selection_diag() -> Result<Vec<PathBuf>, String> {
    with_com(|| unsafe {
        let fg = GetForegroundWindow();
        let root = GetAncestor(fg, GA_ROOT);
        let cls = class_name(if root.0.is_null() { fg } else { root });
        let Some(surface) = surface_of(fg) else {
            return Err(format!("la ventana con el foco no es el Explorador ni el escritorio ({cls})"));
        };
        let Some(view) = view_for(&surface) else {
            return Err(format!("no se encontró la vista del shell ({cls})"));
        };
        // 1) Lo seleccionado como datos de arrastrar (CF_HDROP), igual que lo arrastra Explorer.
        if let Ok(data) = view.GetItemObject::<IDataObject>(SVGIO_SELECTION) {
            let paths: Vec<PathBuf> = hdrop_paths(&data).into_iter().filter(|p| p.exists()).collect();
            if !paths.is_empty() {
                return Ok(paths);
            }
        }
        // 2) Automatización del shell.
        let Some(dual) = view_dual(&view) else {
            return Err(format!("sin selección en la vista ({cls})"));
        };
        let items: FolderItems = dual.SelectedItems().map_err(|e| format!("SelectedItems: {e}"))?;
        let n = items.Count().unwrap_or(0);
        let paths: Vec<PathBuf> = (0..n)
            .filter_map(|i| items.Item(&VARIANT::from(i)).ok())
            .filter_map(|it| item_path(&it))
            .take(crate::CLIPBOARD_MAX_PATHS)
            .collect();
        if paths.is_empty() {
            Err(format!("no hay archivos seleccionados ({cls}, {n} elementos)"))
        } else {
            Ok(paths)
        }
    })
    .unwrap_or_else(|| Err("falló el hilo COM".into()))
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
                let folder: Folder2 = view_dual(&view)?.Folder().ok()?.cast().ok()?;
                let me = folder.Self_().ok()?;
                let p = item_path(&me)?;
                p.is_dir().then_some(p)
            }
        }
    })
    .flatten()
}
