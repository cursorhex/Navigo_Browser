//! Velo nativo: popup owned con vetro DWM vero + sfumatura Direct2D.
//!
//! NON disegna testo ne` controlli: e` solo lo strato blur sotto la barra
//! WebView (che fa tutta la UI in HTML, dove il testo e` perfetto).
//! Deve restare popup owned (il blur-behind funziona solo sulle top-level)
//! e la barra HTML ne diventa FIGLIA: sopra il padre per costruzione.
//! Solo Windows.

// Le D2D/DWM sono unsafe per natura: il modulo e` tutto codice Win32.
#![allow(unsafe_op_in_unsafe_fn)]

use std::{cell::Cell, ffi::c_void, mem, ptr, rc::Rc};

use tao::window::Window;
use windows::{
    Win32::{
        Foundation::*,
        Graphics::{Dwm::*, Gdi::*},
        System::LibraryLoader::GetModuleHandleW,
        UI::{
            Controls::MARGINS,
            HiDpi::GetDpiForWindow,
            WindowsAndMessaging::*,
        },
    },
    core::*,
};

use crate::hwnd_of;

// ---------------------------------------------------------------- core ---

/// Condiviso tra loop eventi e WndProc (tutto sullo stesso thread UI).
#[derive(Clone)]
pub struct BarCore {
    pub window: Rc<Window>,
    pub collapsed: Rc<Cell<bool>>,
    pub loading: Rc<Cell<bool>>,
    pub menu: Rc<Cell<bool>>,
    pub shared: Rc<BarShared>,
}

pub struct BarShared {
    pub overlay: Cell<Option<HWND>>,
}

impl BarShared {
    pub fn new() -> Self {
        Self {
            overlay: Cell::new(None),
        }
    }
}

// ------------------------------------------------------------- accent ---

#[repr(C)]
#[allow(non_snake_case)]
struct ACCENT_POLICY {
    AccentState: i32,
    AccentFlags: u32,
    GradientColor: u32,
    AnimationId: u32,
}
#[repr(C)]
#[allow(non_snake_case)]
struct WINCOMPATTRDATA {
    Attribute: i32,
    pData: *mut c_void,
    DataSize: usize,
}
const WCA_ACCENT_POLICY: i32 = 19;
const ACCENT_DISABLED: i32 = 0;

/// SetWindowCompositionAttribute non e` nella import-lib (undocumented):
/// risoluzione dinamica via GetProcAddress.
unsafe fn set_accent(hwnd: HWND, state: i32, gradient: u32) {
    use windows::Win32::System::LibraryLoader::{GetModuleHandleW, GetProcAddress};
    type FnAttr = unsafe extern "system" fn(HWND, *mut WINCOMPATTRDATA) -> BOOL;
    let Ok(h) = GetModuleHandleW(w!("user32.dll")) else {
        return;
    };
    if let Some(p) = GetProcAddress(h, s!("SetWindowCompositionAttribute")) {
        let f: FnAttr = mem::transmute(p);
        let mut accent = ACCENT_POLICY {
            AccentState: state,
            AccentFlags: 0,
            GradientColor: gradient,
            AnimationId: 0,
        };
        let mut data = WINCOMPATTRDATA {
            Attribute: WCA_ACCENT_POLICY,
            pData: &mut accent as *mut _ as *mut c_void,
            DataSize: mem::size_of::<ACCENT_POLICY>(),
        };
        let _ = f(hwnd, &mut data);
    }
}

fn is_layered(hwnd: HWND) -> bool {
    unsafe { GetWindowLongW(hwnd, GWL_EXSTYLE) & WS_EX_LAYERED.0 as i32 != 0 }
}

/// Scale fisica da DPI finestra (per il gradiente senza passare BarCore).
fn scale_of(hwnd: HWND) -> f64 {
    unsafe {
        let dpi = GetDpiForWindow(hwnd);
        if dpi == 0 {
            1.0
        } else {
            dpi as f64 / 96.0
        }
    }
}

/// Velo esteso: film nero quasi trasparente sotto i controlli che sfuma
/// a zero nella coda (niente stacco sul bordo barra). Alpha minima (mai 0:
/// DWM lo renderebbe click-through e la barra non riceverebbe mouse).
/// La barra HTML figlia resta visibile sopra.
unsafe fn update_layered_clear(hwnd: HWND) {
    let scale = scale_of(hwnd);
    let mut rc = RECT::default();
    if GetClientRect(hwnd, &mut rc).is_err() {
        return;
    }
    let w = (rc.right - rc.left).max(1);
    let h = (rc.bottom - rc.top).max(1);

    let bmi = BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: mem::size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: w,
            // top-down
            biHeight: -h,
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB.0,
            biSizeImage: 0,
            biXPelsPerMeter: 0,
            biYPelsPerMeter: 0,
            biClrUsed: 0,
            biClrImportant: 0,
        },
        bmiColors: [RGBQUAD::default()],
    };
    let mut bits: *mut c_void = ptr::null_mut();
    let hdc_mem = CreateCompatibleDC(None);
    if hdc_mem.is_invalid() {
        return;
    }
    let Ok(hbm) = CreateDIBSection(
        Some(hdc_mem),
        &bmi as *const _,
        DIB_RGB_COLORS,
        &mut bits,
        None,
        0,
    ) else {
        let _ = DeleteDC(hdc_mem);
        return;
    };

    // Film 8 sotto i controlli (hittable, invisibile), poi dissolve a 0.
    // Mai alpha 0 netta sul bordo: si vedrebbe lo stacco.
    const A: u8 = 8;
    let ctrl = ((crate::BAR_H * scale) as f32).clamp(1.0, h as f32 - 1.0);
    let n = (w * h) as usize;
    for i in 0..n {
        let y = (i as i32 / w) as f32;
        let a = if y < ctrl {
            A as f32
        } else {
            let u = ((y - ctrl) / (h as f32 - ctrl).max(1.0)).clamp(0.0, 1.0);
            (A as f32 * (1.0 - u).powf(1.5)).round()
        } as u8;
        unsafe {
            let p = (bits as *mut u8).add(i * 4);
            *p.add(0) = 0;
            *p.add(1) = 0;
            *p.add(2) = 0;
            *p.add(3) = a;
        }
    }

    let mut wr = RECT::default();
    let _ = GetWindowRect(hwnd, &mut wr);
    let dst = POINT {
        x: wr.left,
        y: wr.top,
    };
    let size = SIZE {
        cx: w,
        cy: h,
    };
    let src = POINT { x: 0, y: 0 };
    let blend = BLENDFUNCTION {
        BlendOp: AC_SRC_OVER as u8,
        BlendFlags: 0,
        SourceConstantAlpha: 255,
        AlphaFormat: AC_SRC_ALPHA as u8,
    };
    let old = SelectObject(hdc_mem, hbm.into());
    let hdc_screen = GetDC(None);
    let _ = UpdateLayeredWindow(
        hwnd,
        Some(hdc_screen),
        Some(&dst as *const _),
        Some(&size as *const _),
        Some(hdc_mem),
        Some(&src as *const _),
        COLORREF(0),
        Some(&blend as *const _),
        ULW_ALPHA,
    );
    ReleaseDC(None, hdc_screen);
    let _ = SelectObject(hdc_mem, old);
    let _ = DeleteObject(hbm.into());
    let _ = DeleteDC(hdc_mem);
}

/// Vetro sempre layered trasparente: niente DWM, niente opaco, in ogni stato.
/// - mini: solo linee HTML fluttuanti sopra la pagina (niente frame nero).
/// - estesa: barra sopra il frost dissolvenza in-pagina.
unsafe fn set_glass(hwnd: HWND) {
    // Spegni il vetro DWM (è quello il grigio) e usa alpha vero.
    let margins = MARGINS {
        cxLeftWidth: 0,
        cxRightWidth: 0,
        cyTopHeight: 0,
        cyBottomHeight: 0,
    };
    let _ = DwmExtendFrameIntoClientArea(hwnd, &margins);
    set_accent(hwnd, ACCENT_DISABLED, 0);
    let ex = GetWindowLongW(hwnd, GWL_EXSTYLE);
    SetWindowLongW(hwnd, GWL_EXSTYLE, ex | WS_EX_LAYERED.0 as i32);
    update_layered_clear(hwnd);
}

// ---------------------------------------------------------------- stato ---

/// Stato WndProc (il core serve anche a tenere vivo il clone finestra).
#[allow(dead_code)]
struct BarState {
    core: BarCore,
}

// ---------------------------------------------------------------- paint ---

/// Niente da disegnare in GDI: entrambi gli stati sono layered e il
/// contenuto lo fa solo UpdateLayeredWindow. Il WM_PAINT resta validato
/// dal proc (Begin/EndPaint).
unsafe fn paint(_st: &mut BarState) {}

// ------------------------------------------------------------ overlay ---

unsafe fn state_of(hwnd: HWND) -> Option<&'static mut BarState> {
    let p = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut BarState;
    if p.is_null() {
        None
    } else {
        Some(&mut *p)
    }
}

fn repaint(core: &BarCore) {
    if let Some(ov) = core.shared.overlay.get() {
        unsafe {
            if is_layered(ov) {
                // Finestra layered: il contenuto lo fa solo UpdateLayeredWindow
                // (film quasi trasparente in ogni stato).
                update_layered_clear(ov);
            } else {
                let _ = InvalidateRect(Some(ov), None, false);
            }
        }
    }
}

/// Angoli top arrotondati come la finestra principale (DWMWCP_ROUND):
/// senza questo il popup velo esce dai bordi squadrati sopra gli angoli.
/// Bottom quadro (il bordo inferiore è a metà finestra). Maximized = r=0.
unsafe fn apply_rounded_region(overlay: HWND, main: HWND, scale: f64) {
    let mut rc = RECT::default();
    if GetClientRect(overlay, &mut rc).is_err() {
        return;
    }
    let w = rc.right - rc.left;
    let h = rc.bottom - rc.top;
    if w <= 0 || h <= 0 {
        let _ = SetWindowRgn(overlay, None, true);
        return;
    }
    // Raggio tipico Win11 a 96 DPI; radius 0 se zoomed.
    let r = if IsZoomed(main).as_bool() {
        0
    } else {
        (8.0 * scale).round().max(1.0) as i32
    };
    if r <= 0 {
        let _ = SetWindowRgn(overlay, None, true);
        return;
    }
    // Union: round-rect (4 angoli) + rettangolo dal basso → solo top arrotondato.
    let round = CreateRoundRectRgn(0, 0, w, h, r * 2, r * 2);
    let bottom = CreateRectRgn(0, r, w, h);
    CombineRgn(Some(round), Some(round), Some(bottom), RGN_OR);
    let _ = DeleteObject(bottom.into());
    if SetWindowRgn(overlay, Some(round), true) == 0 {
        let _ = DeleteObject(round.into());
    }
}

/// Posiziona il popup sopra la finestra padre (coordinate schermo).
/// Essendo owned segue lo z-order da solo; serve solo per gli spostamenti.
pub fn sync_position(core: &BarCore) {
    let ov = match core.shared.overlay.get() {
        Some(h) => h,
        None => return,
    };
    let scale = core.window.scale_factor();
    let main = hwnd_of(&core.window);
    unsafe {
        // Allinea alla CLIENT area (non GetWindowRect: include i bordi
        // invisibili di resize e il velo risulta più largo della finestra).
        let mut cr = RECT::default();
        if GetClientRect(main, &mut cr).is_err() {
            return;
        }
        let mut pt = POINT { x: 0, y: 0 };
        if !ClientToScreen(main, &mut pt).as_bool() {
            return;
        }
        let w = (cr.right - cr.left).max(1);
        let h = (if core.collapsed.get() {
            crate::bar_mini_h(core.loading.get())
        } else if core.menu.get() {
            crate::BAR_MENU_H
        } else {
            crate::BAR_H + crate::BAR_FADE_H
        } * scale) as i32;
        let _ = SetWindowPos(
            ov,
            None,
            pt.x,
            pt.y,
            w,
            h.max(1),
            SWP_NOZORDER | SWP_NOACTIVATE,
        );
        apply_rounded_region(ov, main, scale);
        // Layered: ricalcola i pixel alpha alla nuova geometria.
        if is_layered(ov) {
            update_layered_clear(ov);
        }
    }
}

/// Mostra/nasconde il velo (boot: resta nascosto fin allo swap dallo splash).
pub fn overlay_set_visible(core: &BarCore, show: bool) {
    if let Some(ov) = core.shared.overlay.get() {
        unsafe {
            let _ = ShowWindow(ov, if show { SW_SHOWNA } else { SW_HIDE });
        }
    }
}

pub fn bar_expand(core: &BarCore) {
    // NON early-return su `collapsed`: main aggiorna la cella PRIMA di
    // chiamarci, altrimenti il vetro non verrebbe mai ri acceso.
    // chiamarci, altrimenti il vetro non verrebbe mai ri acceso.
    core.collapsed.set(false);
    if let Some(ov) = core.shared.overlay.get() {
        unsafe {
            set_glass(ov);
        }
    }
    sync_position(core);
    repaint(core);
}

pub fn bar_collapse(core: &BarCore) {
    // Idem: applica SEMPRE lo stato (main ha già settato la cella).
    core.collapsed.set(true);
    if let Some(ov) = core.shared.overlay.get() {
        unsafe {
            set_glass(ov);
        }
    }
    sync_position(core);
    repaint(core);
}

/// Crea il velo come POPUP owned (il blur-behind vive solo sulle top-level).
/// Da chiamare sul thread UI prima del loop. Va creato PRIMA della barra
/// WebView, che ne diventa figlia e gli sta sopra per costruzione.
pub fn create_overlay(core: &BarCore) -> Result<()> {
    unsafe {
        let hinst: HINSTANCE = {
            let h = GetModuleHandleW(None)?;
            HINSTANCE(h.0)
        };
        let class = w!("SearchVeilOverlay");
        let wcx = WNDCLASSEXW {
            cbSize: mem::size_of::<WNDCLASSEXW>() as u32,
            style: CS_HREDRAW | CS_VREDRAW,
            lpfnWndProc: Some(bar_proc),
            cbClsExtra: 0,
            cbWndExtra: 0,
            hInstance: hinst,
            hIcon: HICON(ptr::null_mut()),
            hCursor: LoadCursorW(None, IDC_ARROW)?,
            hbrBackground: HBRUSH(ptr::null_mut()),
            lpszMenuName: PCWSTR::null(),
            lpszClassName: class,
            hIconSm: HICON(ptr::null_mut()),
        };
        if RegisterClassExW(&wcx) == 0 {
            return Err(Error::from_hresult(E_FAIL));
        }

        let st = Box::new(BarState {
            core: core.clone(),
        });
        let ptr = Box::into_raw(st);

        let scale = core.window.scale_factor();
        // Posizione/dimensione dalla client area (GetWindowRect includerebbe
        // i bordi invisibili: il velo uscirebbe dalla finestra).
        let main_hw = hwnd_of(&core.window);
        let mut cr = RECT::default();
        GetClientRect(main_hw, &mut cr)?;
        let mut pt = POINT { x: 0, y: 0 };
        if !ClientToScreen(main_hw, &mut pt).as_bool() {
            return Err(Error::from_hresult(E_FAIL));
        }
        let pw = (cr.right - cr.left).max(50);
        let ph = ((crate::BAR_H + crate::BAR_FADE_H) * scale) as i32;

        let ov = CreateWindowExW(
            WS_EX_TOOLWINDOW,
            class,
            w!(""),
            WS_POPUP | WS_CLIPSIBLINGS,
            pt.x,
            pt.y,
            pw,
            ph.max(1),
            Some(hwnd_of(&core.window)),
            None,
            Some(hinst),
            Some(ptr as *const c_void),
        )?;
        core.shared.overlay.set(Some(ov));

        // Velo trasparente (parte mini: solo linee).
        set_glass(ov);
        // Angoli top come la finestra (niente overflow orizzontale).
        apply_rounded_region(ov, hwnd_of(&core.window), scale);

        let _ = ShowWindow(ov, SW_SHOWNA);
        Ok(())
    }
}

// --------------------------------------------------------------- proc ---

unsafe extern "system" fn bar_proc(hwnd: HWND, msg: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    match msg {
        WM_NCCREATE => {
            let cs = &*(l.0 as *const CREATESTRUCTW);
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, cs.lpCreateParams as isize);
            return LRESULT(1);
        }
        WM_DESTROY => {
            let p = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut BarState;
            if !p.is_null() {
                SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
                drop(Box::from_raw(p));
            }
            return LRESULT(0);
        }
        _ => {}
    }
    let st = match state_of(hwnd) {
        Some(s) => s,
        None => return DefWindowProcW(hwnd, msg, w, l),
    };
    match msg {
        WM_ERASEBKGND => LRESULT(1),
        WM_NCHITTEST => {
            // Tendina aperta: tutta la zona e` hittable (i click arrivano
            // al figlio WebView con le voci). Altrimenti la coda sotto i
            // controlli e` click-through e la pagina resta viva.
            if st.core.menu.get() {
                return DefWindowProcW(hwnd, msg, w, l);
            }
            let lx = (l.0 & 0xFFFF) as i16 as i32;
            let ly = ((l.0 >> 16) & 0xFFFF) as i16 as i32;
            let mut pt = POINT { x: lx, y: ly };
            let _ = ScreenToClient(hwnd, &mut pt);
            let ctl = (crate::BAR_H * st.core.window.scale_factor()) as i32;
            if !st.core.collapsed.get() && pt.y > ctl {
                return LRESULT(-1);
            }
            DefWindowProcW(hwnd, msg, w, l)
        }
        WM_PAINT => {
            let mut ps = PAINTSTRUCT::default();
            BeginPaint(hwnd, &mut ps);
            paint(st);
            let _ = EndPaint(hwnd, &ps);
            LRESULT(0)
        }
        WM_SIZE => {
            let _ = InvalidateRect(Some(hwnd), None, false);
            LRESULT(0)
        }
        _ => DefWindowProcW(hwnd, msg, w, l),
    }
}
