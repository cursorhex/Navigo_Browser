#![cfg_attr(target_os = "windows", windows_subsystem = "windows")]

use std::{
    cell::{Cell, RefCell},
    collections::HashMap,
    fs,
    path::PathBuf,
    rc::Rc,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant, SystemTime},
};

use serde::{Deserialize, Serialize};
use tao::{
    event::{Event, WindowEvent},
    event_loop::{ControlFlow, EventLoop, EventLoopBuilder},
    window::{Window, WindowBuilder},
};
use wry::{
    NewWindowResponse, PageLoadEvent, Rect, WebView, WebViewBuilder,
    dpi::{LogicalPosition, LogicalSize},
};

#[cfg(target_os = "windows")]
mod bar;

/// HWND grezzo come parent per wry: la barra HTML diventa figlia del velo
/// (sopra il padre per costruzione, senza dipendere dallo z-order).
#[cfg(target_os = "windows")]
struct VeilParent(isize);

#[cfg(target_os = "windows")]
impl wry::raw_window_handle::HasDisplayHandle for VeilParent {
    fn display_handle(
        &self,
    ) -> Result<
        wry::raw_window_handle::DisplayHandle<'_>,
        wry::raw_window_handle::HandleError,
    > {
        use wry::raw_window_handle::{DisplayHandle, RawDisplayHandle, WindowsDisplayHandle};
        Ok(unsafe { DisplayHandle::borrow_raw(RawDisplayHandle::Windows(WindowsDisplayHandle::new())) })
    }
}

#[cfg(target_os = "windows")]
impl wry::raw_window_handle::HasWindowHandle for VeilParent {
    fn window_handle(
        &self,
    ) -> Result<
        wry::raw_window_handle::WindowHandle<'_>,
        wry::raw_window_handle::HandleError,
    > {
        use std::num::NonZeroIsize;
        use wry::raw_window_handle::{RawWindowHandle, Win32WindowHandle, WindowHandle};
        let h = Win32WindowHandle::new(
            NonZeroIsize::new(self.0).expect("veil hwnd"),
        );
        Ok(unsafe { WindowHandle::borrow_raw(RawWindowHandle::Win32(h)) })
    }
}

const BAR_HTML: &str = include_str!("bar.html");
const HOME_HTML: &str = include_str!("home.html");
const CLOCK_HTML: &str = include_str!("widgets/clock.html");
const DATE_HTML: &str = include_str!("widgets/date.html");
const BUDDY_HTML: &str = include_str!("widgets/buddy.html");
const METEO_HTML: &str = include_str!("widgets/meteo.html");
const POMODORO_HTML: &str = include_str!("widgets/pomodoro.html");
// Montserrat self-hosted (asset locali, niente CDN: funziona anche offline).
const MONTSERRAT_400: &[u8] = include_bytes!("assets/fonts/montserrat-400.woff2");
const MONTSERRAT_500: &[u8] = include_bytes!("assets/fonts/montserrat-500.woff2");
const MONTSERRAT_600: &[u8] = include_bytes!("assets/fonts/montserrat-600.woff2");
const MONTSERRAT_700: &[u8] = include_bytes!("assets/fonts/montserrat-700.woff2");
const MONTSERRAT_800: &[u8] = include_bytes!("assets/fonts/montserrat-800.woff2");
// Low quality locali delle foto home (blur-up istantaneo, zero rete).
const PHOTO_10: &[u8] = include_bytes!("assets/photos/10.jpg");
const PHOTO_17: &[u8] = include_bytes!("assets/photos/17.jpg");
const PHOTO_28: &[u8] = include_bytes!("assets/photos/28.jpg");
const PHOTO_1015: &[u8] = include_bytes!("assets/photos/1015.jpg");
const PHOTO_1016: &[u8] = include_bytes!("assets/photos/1016.jpg");
const PHOTO_1018: &[u8] = include_bytes!("assets/photos/1018.jpg");
const PHOTO_1019: &[u8] = include_bytes!("assets/photos/1019.jpg");
const PHOTO_1036: &[u8] = include_bytes!("assets/photos/1036.jpg");
const PHOTO_1039: &[u8] = include_bytes!("assets/photos/1039.jpg");
const PHOTO_1044: &[u8] = include_bytes!("assets/photos/1044.jpg");
fn photo_low(id: &str) -> Option<&'static [u8]> {
    match id {
        "10" => Some(PHOTO_10),
        "17" => Some(PHOTO_17),
        "28" => Some(PHOTO_28),
        "1015" => Some(PHOTO_1015),
        "1016" => Some(PHOTO_1016),
        "1018" => Some(PHOTO_1018),
        "1019" => Some(PHOTO_1019),
        "1036" => Some(PHOTO_1036),
        "1039" => Some(PHOTO_1039),
        "1044" => Some(PHOTO_1044),
        _ => None,
    }
}
/// Asset serviti dal protocollo searchhome: (mime, bytes).
fn searchhome_asset(path: &str) -> (&'static str, &'static [u8]) {
    if path.starts_with("/fonts/montserrat-400.") {
        ("font/woff2", MONTSERRAT_400)
    } else if path.starts_with("/fonts/montserrat-500.") {
        ("font/woff2", MONTSERRAT_500)
    } else if path.starts_with("/fonts/montserrat-600.") {
        ("font/woff2", MONTSERRAT_600)
    } else if path.starts_with("/fonts/montserrat-700.") {
        ("font/woff2", MONTSERRAT_700)
    } else if path.starts_with("/fonts/montserrat-800.") {
        ("font/woff2", MONTSERRAT_800)
    } else if path.starts_with("/widgets/clock") {
        ("text/html", CLOCK_HTML.as_bytes())
    } else if path.starts_with("/widgets/date") {
        ("text/html", DATE_HTML.as_bytes())
    } else if path.starts_with("/widgets/buddy") {
        ("text/html", BUDDY_HTML.as_bytes())
    } else if path.starts_with("/widgets/meteo") {
        ("text/html", METEO_HTML.as_bytes())
    } else if path.starts_with("/widgets/pomodoro") {
        ("text/html", POMODORO_HTML.as_bytes())
    } else if let Some(rest) = path.strip_prefix("/photos/") {
        match rest.strip_suffix("-low.jpg").and_then(photo_low) {
            Some(jpg) => ("image/jpeg", jpg),
            None => ("text/html", HOME_HTML.as_bytes()),
        }
    } else {
        ("text/html", HOME_HTML.as_bytes())
    }
}
/// Risposta protocollo searchhome (CORS aperto sui font per la barra).
fn searchhome_response(
    req: wry::http::Request<Vec<u8>>,
) -> wry::http::Response<std::borrow::Cow<'static, [u8]>> {
    let (mime, body) = searchhome_asset(req.uri().path());
    let mut b = wry::http::Response::builder().header("Content-Type", mime);
    if mime == "font/woff2" {
        b = b.header("Access-Control-Allow-Origin", "*");
    }
    b.body(std::borrow::Cow::Borrowed(body)).unwrap()
}
/// Home custom servita via custom protocol (navigabile dal pulsante home).
/// wry di default intercetta http:// (non https) su Windows.
const HOME_URL: &str = "http://searchhome.localhost/";
/// Prima home con velo di boot (?boot=1): il quadrato si espande gia` sfocato.
const BOOT_URL: &str = "http://searchhome.localhost/?boot=1";
fn is_home_url(u: &str) -> bool {
    u == HOME_URL || u == BOOT_URL
}
/// Altezza barra estesa (pill + controlli).
pub(crate) const BAR_H: f64 = 64.0;
/// Altezza barra con tendina motori aperta.
pub(crate) const BAR_MENU_H: f64 = 212.0;
/// Altezza da collassata: solo fascia linee, niente gradiente/frame.
pub(crate) const BAR_MINI_H: f64 = 10.0;
/// Altezza mini in loading: riga con URL + progress.
pub(crate) const BAR_MINI_LOAD_H: f64 = 40.0;
/// Altezza fascia mini a seconda del loading.
pub(crate) fn bar_mini_h(loading: bool) -> f64 {
    if loading {
        BAR_MINI_LOAD_H
    } else {
        BAR_MINI_H
    }
}
/// Coda del velo nativo sotto i controlli (film che sfuma + click-through).
pub(crate) const BAR_FADE_H: f64 = 48.0;
const HOME: &str = "https://duckduckgo.com";

// ---------- chrome nativo Win11 ----------
#[cfg(target_os = "windows")]
pub(crate) fn hwnd_of(w: &Window) -> windows::Win32::Foundation::HWND {
    use wry::raw_window_handle::{HasWindowHandle, RawWindowHandle};
    match w.window_handle().expect("window handle").as_raw() {
        RawWindowHandle::Win32(h) => {
            windows::Win32::Foundation::HWND(h.hwnd.get() as *mut std::ffi::c_void)
        }
        _ => unreachable!("solo Windows"),
    }
}

/// Angoli arrotondati + tema scuro + bordo sottile (Win11, ignorato altrove).
#[cfg(target_os = "windows")]
fn apply_win11_style(w: &Window) {
    use windows::Win32::Graphics::Dwm::*;
    unsafe {
        let hwnd = hwnd_of(w);
        let round = DWMWCP_ROUND;
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_WINDOW_CORNER_PREFERENCE,
            &round as *const _ as *const std::ffi::c_void,
            std::mem::size_of_val(&round) as u32,
        );
        let dark: i32 = 1;
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_USE_IMMERSIVE_DARK_MODE,
            &dark as *const _ as *const std::ffi::c_void,
            4,
        );
        let border: u32 = 0x00333333;
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_BORDER_COLOR,
            &border as *const _ as *const std::ffi::c_void,
            4,
        );
    }
}

/// Fondo finestra scuro: senz'altro il pezzo chiaro sotto il velo mini.
#[cfg(target_os = "windows")]
fn apply_dark_background(w: &Window) {
    use windows::Win32::Graphics::Gdi::CreateSolidBrush;
    use windows::Win32::UI::WindowsAndMessaging::*;
    unsafe {
        let hwnd = hwnd_of(w);
        // BGR: #101012
        let brush = CreateSolidBrush(windows::Win32::Foundation::COLORREF(0x00121010));
        SetClassLongPtrW(hwnd, GCLP_HBRBACKGROUND, brush.0 as isize);
    }
}

/// Trascinamento finestra borderless (mousedown su zona drag della pill-bar).
/// Senza ReleaseCapture il WebView figlio trattiene il mouse e il move si annulla subito.
#[cfg(target_os = "windows")]
pub(crate) fn start_drag(w: &Window) {
    use windows::Win32::UI::Input::KeyboardAndMouse::ReleaseCapture;
    use windows::Win32::UI::WindowsAndMessaging::*;
    unsafe {
        let hwnd = hwnd_of(w);
        let _ = ReleaseCapture();
        SendMessageW(
            hwnd,
            WM_NCLBUTTONDOWN,
            Some(windows::Win32::Foundation::WPARAM(HTCAPTION as usize)),
            Some(windows::Win32::Foundation::LPARAM(0)),
        );
    }
}

/// Barra HTML + geometria pagina.
/// La pagina resta FERMA e full-bleed (y = 0) in entrambi gli stati;
/// cambia solo l'overlay sopra (fascia 10px opaca in mini, o barra 64px
/// col velo dissolvenza in-pagina da espansa). A y=0 c'e` sempre pagina
/// sotto il velo: niente striscia di fondo finestra in vista.
fn apply_layout(
    bar: &Rc<RefCell<Option<WebView>>>,
    content: &Rc<RefCell<Option<WebView>>>,
    win: &Window,
    collapsed: bool,
    loading: bool,
) {
    let scale = win.scale_factor();
    let s = win.inner_size().to_logical::<f64>(scale);
    let bar_h = if collapsed {
        bar_mini_h(loading)
    } else {
        BAR_H
    };
    if let Some(b) = bar.borrow().as_ref() {
        let _ = b.set_bounds(Rect {
            position: LogicalPosition::new(0.0, 0.0).into(),
            size: LogicalSize::new(s.width, bar_h).into(),
        });
        let _ = b.evaluate_script(if collapsed {
            "window.setCollapsed(true)"
        } else {
            "window.setCollapsed(false)"
        });
    }
    if let Some(c) = content.borrow().as_ref() {
        // Full-bleed fissa in entrambi gli stati: mai spostare/ridimensionare.
        let _ = c.set_bounds(Rect {
            position: LogicalPosition::new(0.0, 0.0).into(),
            size: LogicalSize::new(s.width, s.height.max(100.0)).into(),
        });
        // Velo dissolvenza in-pagina solo da estesa (in mini la pagina e` pulita).
        let _ = c.evaluate_script(if collapsed {
            "window.__sw_setVeil&&window.__sw_setVeil(false)"
        } else {
            "window.__sw_setVeil&&window.__sw_setVeil(true)"
        });
    }
}
#[cfg(target_os = "windows")]
pub(crate) fn close_window(w: &Window) {
    use windows::Win32::UI::WindowsAndMessaging::*;
    unsafe {
        let hwnd = hwnd_of(w);
        let _ = windows::Win32::UI::WindowsAndMessaging::PostMessageW(
            Some(hwnd),
            WM_CLOSE,
            windows::Win32::Foundation::WPARAM(0),
            windows::Win32::Foundation::LPARAM(0),
        );
    }
}

// ---------- storage ----------
#[derive(Serialize, Deserialize, Clone)]
struct HistoryEntry {
    url: String,
    title: String,
    ts: u64,
}

fn data_dir() -> PathBuf {
    let d = dirs::data_local_dir()
        .unwrap_or_else(|| PathBuf::from("."))
        .join("search-win");
    let _ = fs::create_dir_all(&d);
    d
}

fn now_ts() -> u64 {
    SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}
fn load_json<T: Default + for<'a> Deserialize<'a>>(p: &PathBuf) -> T {
    fs::read_to_string(p)
        .ok()
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_default()
}
fn save_json<T: Serialize>(p: &PathBuf, v: &T) {
    // Atomica (tmp + rename): mai file dimezzati se il processo muore.
    if let Ok(s) = serde_json::to_string_pretty(v) {
        let tmp = p.with_extension("tmp");
        if fs::write(&tmp, s).is_ok() {
            let _ = fs::rename(&tmp, p);
        }
    }
}

// ---------- url ----------
pub(crate) fn normalize_input(raw: &str, engine: Option<&str>) -> String {
    let s = raw.trim();
    if s.is_empty() {
        return HOME.to_string();
    }
    if s.starts_with("http://") || s.starts_with("https://") {
        return s.to_string();
    }
    // localhost / dev?
    if s.starts_with("localhost") || s.starts_with("127.") {
        return format!("http://{s}");
    }
    let has_space = s.contains(' ');
    let has_dot = s.contains('.');
    if !has_space && has_dot && !s.contains('/') {
        // probabile dominio
        return format!("https://{s}");
    }
    if !has_space && (s.ends_with(".it") || s.ends_with(".com") || s.ends_with(".org")) {
        return format!("https://{s}");
    }
    let q: String = url::form_urlencoded::byte_serialize(s.as_bytes()).collect();
    match engine {
        Some(t) => t.replace("%s", &q),
        None => format!("https://duckduckgo.com/?q={q}"),
    }
}

fn host_of(u: &str) -> String {
    url::Url::parse(u)
        .ok()
        .and_then(|x| x.host_str().map(|h| h.to_string()))
        .unwrap_or_default()
}

// ---------- js ----------
const INIT_SCRIPT: &str = r#"
(function(){
  // ---- adblock base: rimuove script/iframe di tracking noti ----
  const BAD = ["doubleclick.net","googlesyndication.com","google-analytics.com",
    "googletagmanager.com","facebook.net/tr","fbcdn.net","amazon-adsystem.com",
    "criteo.com","criteo.net","taboola.com","outbrain.com","hotjar.com",
    "segment.io","mixpanel.com","newrelic.com","scorecardresearch.com",
    "adsrvr.org","adnxs.com","rubiconproject.com","pubmatic.com","moatads.com"];
  const isBad = u => u && BAD.some(d => u.includes(d));
  const sweep = () => {
    document.querySelectorAll('script[src]').forEach(el=>{
      const s = el.getAttribute('src')||'';
      if (isBad(s)) el.remove();
    });
    // iframe: non demolire (hydration-safe), svuota + nascondi.
    document.querySelectorAll('iframe[src]').forEach(el=>{
      const s = el.getAttribute('src')||'';
      if (!isBad(s)) return;
      try { el.removeAttribute('src'); } catch(_){}
      try { el.hidden = true; } catch(_){}
    });
  };
  // A document_start documentElement puo` essere null: mai lanciare qui,
  // altrimenti muore tutto lo script (proximity, velo, scorciatoie...).
  const startObserver = () => {
    try {
      if (document.documentElement) new MutationObserver(sweep).observe(document.documentElement,{childList:true,subtree:true});
    } catch(e){}
  };
  startObserver();
  document.addEventListener('DOMContentLoaded', startObserver);
  const st = document.createElement('style');
  st.textContent = `[id*="cookie-banner"],[class*="cookie-banner"],[id*="gdpr"],
    .ad,.ads,.ad-banner,[id^="ad-"],[class*="-ad-"],[id*="sponsored"]{display:none!important}`;
  const mountStyle = () => {
    try { (document.head||document.documentElement).appendChild(st); } catch(e){}
  };
  mountStyle();
  document.addEventListener('DOMContentLoaded', mountStyle);

  // ---- hide ripristinati da Rust (mai html/body: pagina bianca) ----
  // SOLO stylesheet, MAI mutazioni (hidden/remove) su nodi gestiti:
  // React confronta il DOM in hydration e smonta intere sezioni (es. hero DDG).
  window.__sw_applyHides = sels => {
    try {
      const list = (sels||[]).filter(s => !/^\s*(html|body)\b/i.test(s));
      if (!list.length) return;
      const css = list.join(',');
      try {
        const s = document.createElement('style');
        s.setAttribute('data-sw','1'); s.textContent = css + '{display:none!important}';
        (document.head||document.documentElement).appendChild(s);
      } catch(e){}
    } catch(e){}
  };

  // ---- pick mode: Ctrl+Shift+H o bottone hide ----
  window.__sw_pick = () => {
    if (window.__sw_picking) return; window.__sw_picking = true;
    let hov = null;
    const off = '2px solid #ff5f56';
    const onMove = e => {
      hov = e.target;
      hov.style.outline = off;
    };
    const onClick = e => {
      e.preventDefault(); e.stopPropagation();
      const el = e.target; el.style.outline = '';
      const sel = window.__sw_sel(el);
      if (!sel) { cleanup(); return; }
      try { el.hidden = true; } catch(_){}
      try {
        window.ipc.postMessage(JSON.stringify({cmd:'hide', selector: sel, host: location.hostname}));
      } catch(_){}
      cleanup();
    };
    const onKey = e => { if (e.key === 'Escape') cleanup(); };
    function cleanup(){
      window.__sw_picking = false;
      document.removeEventListener('mousemove', onMove, true);
      document.removeEventListener('click', onClick, true);
      document.removeEventListener('keydown', onKey, true);
      if (hov) hov.style.outline = '';
    }
    document.addEventListener('mousemove', onMove, true);
    document.addEventListener('click', onClick, true);
    document.addEventListener('keydown', onKey, true);
  };
  window.__sw_sel = el => {
    if (!(el instanceof Element)) return null;
    // Mai la radice: nasconderla rende la pagina bianca.
    if (el === document.documentElement || el === document.body) return null;
    if (el.id) return '#' + el.id;
    const cls = (el.className && typeof el.className === 'string')
      ? el.className.trim().split(/\s+/).slice(0,2).join('.') : '';
    const tag = el.tagName.toLowerCase();
    if (cls) return tag + '.' + cls;
    let n = 1, sib = el;
    while ((sib = sib.previousElementSibling)) n++;
    return tag + ':nth-of-type(' + n + ')';
  };

  // ---- reading mode ----
  window.__sw_read = () => {
    const pick = document.querySelector('article') || document.querySelector('main') ||
      [...document.querySelectorAll('div')].sort((a,b)=>b.innerText.length-a.innerText.length)[0];
    if (!pick) return;
    const title = (document.querySelector('h1')||{}).innerText || document.title;
    document.body.innerHTML =
      '<div style="max-width:680px;margin:40px auto;font:18px/1.7 Georgia,serif;color:#222;padding:0 20px">'
      + '<h1 style="font-family:sans-serif">'+title+'</h1>' + pick.innerHTML + '</div>';
  };

  // ---- velo dissolvenza in pagina: rampa di blur che sfuma verso il basso ----
  // Tre strati con raggio decrescente che svaniscono a profondita` diverse:
  // il blur si riduce davvero (non solo l'alpha) senza ginocchi visibili.
  // backdrop-filter lavora dentro il documento. Non blocca nulla.
  (function mountVeil(){
    if (window.__sw_veils) return;
    const layers = [
      {h:130, blur:'blur(22px) saturate(1.25)',
       mask:'linear-gradient(to bottom,#000 0,#000 30px,rgba(0,0,0,.96) 42px,rgba(0,0,0,.84) 55px,rgba(0,0,0,.68) 68px,rgba(0,0,0,.5) 80px,rgba(0,0,0,.32) 93px,rgba(0,0,0,.16) 105px,rgba(0,0,0,.04) 118px,transparent 130px)'},
      {h:165, blur:'blur(11px)',
       mask:'linear-gradient(to bottom,#000 0,#000 30px,rgba(0,0,0,.96) 47px,rgba(0,0,0,.84) 64px,rgba(0,0,0,.68) 81px,rgba(0,0,0,.5) 98px,rgba(0,0,0,.32) 114px,rgba(0,0,0,.16) 131px,rgba(0,0,0,.04) 148px,transparent 165px)'},
      {h:200, blur:'blur(5px)',
       mask:'linear-gradient(to bottom,#000 0,#000 30px,rgba(0,0,0,.96) 51px,rgba(0,0,0,.84) 72px,rgba(0,0,0,.68) 94px,rgba(0,0,0,.5) 115px,rgba(0,0,0,.32) 136px,rgba(0,0,0,.16) 158px,rgba(0,0,0,.04) 179px,transparent 200px)'},
    ];
    const vs = [];
    layers.forEach((L, i) => {
      const v = document.createElement('div');
      v.id = '__sw_veil' + (i + 1);
      v.style.cssText = 'position:fixed!important;top:0!important;left:0!important;right:0!important;'
        + 'height:' + L.h + 'px!important;pointer-events:none!important;z-index:' + (2147482998 + i) + '!important;'
        + 'backdrop-filter:' + L.blur + '!important;'
        + '-webkit-backdrop-filter:' + L.blur + '!important;'
        + '-webkit-mask-image:' + L.mask + '!important;'
        + 'mask-image:' + L.mask + '!important;';
      // Montati nascosti: li mostra solo Rust a stato noto (maiCopertura fantasma).
      v.style.display = 'none';
      vs.push(v);
    });
    const mount = () => {
      const root = document.documentElement;
      if (!root) return;
      vs.forEach(v => { if (!v.isConnected) root.appendChild(v); });
    };
    if (document.readyState === 'loading') document.addEventListener('DOMContentLoaded', mount);
    mount();
    window.__sw_veils = vs;
    window.__sw_veil = vs[0];
    // Video a tutto schermo: i veli non devono coprirli.
    document.addEventListener('fullscreenchange', () => {
      const d = document.fullscreenElement ? 'none' : '';
      vs.forEach(v => { v.style.display = d; });
    });
  })();
    window.__sw_setVeil = on => {
    window.__sw_veilTok = (window.__sw_veilTok || 0) + 1;
    const vs = window.__sw_veils;
    if (vs) vs.forEach(v => window.__sw_fadeVeil(v, on));
  };
  // Fade in/out senza stacchi: l'hide aspetta la fine del fade (con token
  // anti-race su show/hide ravvicinati).
  window.__sw_fadeVeil = (v, on) => {
    if (!v) return;
    v.__sw_tok = (v.__sw_tok || 0) + 1;
    const token = v.__sw_tok;
    if (on) {
      v.style.display = '';
      v.style.transition = 'opacity .45s ease';
      v.style.opacity = '0';
      requestAnimationFrame(() => requestAnimationFrame(() => {
        if (v.__sw_tok === token) v.style.opacity = '1';
      }));
    } else {
      v.style.transition = 'opacity .3s ease';
      v.style.opacity = '0';
      setTimeout(() => {
        if (v.__sw_tok === token && v.style.opacity === '0') v.style.display = 'none';
      }, 320);
    }
  };
  // Flash blur rapido al cambio tab: appare e scompare in ~0.5s.
  // Si auto-annulla se nel frattempo arriva un setVeil (token globale).
  window.__sw_flashVeil = () => {
    const vs = window.__sw_veils;
    if (!vs || document.fullscreenElement) return;
    const t = (window.__sw_veilTok || 0);
    vs.forEach(v => {
      v.__sw_tok = (v.__sw_tok || 0) + 1;
      v.style.display = '';
      v.style.transition = 'opacity .15s ease';
      v.style.opacity = '1';
    });
    setTimeout(() => {
      if (window.__sw_veilTok !== t) return;
      vs.forEach(v => {
        v.style.transition = 'opacity .28s ease';
        v.style.opacity = '0';
        const tok = v.__sw_tok;
        setTimeout(() => {
          if (v.__sw_tok === tok && v.style.opacity === '0') v.style.display = 'none';
        }, 300);
      });
    }, 170);
  };
  // Velo corto da loading (110px): sostituisce la rampa intera mentre carica.
  (function mountLoadVeil(){
    if (window.__sw_veilLoad) return;
    const v = document.createElement('div');
    v.id = '__sw_veilLoad';
    v.style.cssText = 'position:fixed!important;top:0!important;left:0!important;right:0!important;'
      + 'height:110px!important;pointer-events:none!important;z-index:2147482997!important;'
      + 'backdrop-filter:blur(14px)!important;'
      + '-webkit-backdrop-filter:blur(14px)!important;'
      + '-webkit-mask-image:linear-gradient(to bottom,#000 0,#000 30px,rgba(0,0,0,.7) 55px,rgba(0,0,0,.35) 80px,transparent 110px)!important;'
      + 'mask-image:linear-gradient(to bottom,#000 0,#000 30px,rgba(0,0,0,.7) 55px,rgba(0,0,0,.35) 80px,transparent 110px)!important;';
    const mount = () => {
      const root = document.documentElement;
      if (root && !v.isConnected) root.appendChild(v);
    };
    if (document.readyState === 'loading') document.addEventListener('DOMContentLoaded', mount);
    mount();
    window.__sw_veilLoad = v;
    v.style.display = 'none';
    document.addEventListener('fullscreenchange', () => {
      v.style.display = document.fullscreenElement ? 'none' : (window.__sw_loading ? '' : 'none');
    });
  })();
  window.__sw_setLoadVeil = on => {
    window.__sw_loading = !!on;
    const v = window.__sw_veilLoad;
    if (v && !document.fullscreenElement) window.__sw_fadeVeil(v, on);
  };
  // Velo di boot: solo sulla prima home (?boot=1). Copre il browser sfocato
  // mentre e` quadrato; testa di buddy inline (zero attesa) che esce per
  // prima in blur appena inizia l'espansione (piu` fallback a fine load).
  window.__sw_bootOff = () => {
    const v = document.getElementById('__sw_boot');
    if (!v || v.dataset.off) return;
    v.dataset.off = '1';
    // One-shot: via il ?boot dalla history (torna home pulita, mai re-gating).
    try { history.replaceState(null, '', '/'); } catch(_) {}
    const head = document.getElementById('__sw_bootHead');
    if (head) {
      head.style.transition = 'opacity .4s ease, filter .4s ease, transform .4s ease';
      head.style.opacity = '0';
      head.style.filter = 'blur(12px)';
      head.style.transform = 'translate(-50%,-50%) scale(.85)';
    }
    v.style.transition = 'opacity .5s ease';
    v.style.opacity = '0';
    setTimeout(() => v.remove(), 520);
  };
  (function mountBoot(){
    if (window.__sw_boot || !location.search.includes('boot')) return;
    if (location.hostname !== 'searchhome.localhost') return;
    const v = document.createElement('div');
    v.id = '__sw_boot';
    v.style.cssText = 'position:fixed!important;inset:0!important;z-index:2147483647!important;'
      + 'pointer-events:none!important;'
      + 'background:rgba(14,14,18,.45)!important;'
      + 'backdrop-filter:blur(22px)!important;-webkit-backdrop-filter:blur(22px)!important;';
    // Emblema boot: testa di buddy inline (niente iframe, appare subito),
    // nitida sopra il blur.
    const head = document.createElement('div');
    head.id = '__sw_bootHead';
    head.style.cssText = 'position:absolute!important;left:50%!important;top:50%!important;'
      + 'width:170px!important;height:170px!important;'
      + 'transform:translate(-50%,-50%)!important;';
    head.innerHTML = '<svg viewBox="330 0 580 540" fill="none" xmlns="http://www.w3.org/2000/svg" width="170" height="170">'
      + '<path d="M359.034 377.504C413.483 474.825 479.048 501.555 621 518.004C695.059 517.009 735.793 512.06 788.494 494.859C800.803 490.841 812.272 484.452 822.066 475.982C876.292 429.085 892.054 392.938 900.188 333.62C901.516 323.939 901.33 314.073 899.948 304.4C888.224 222.346 879.36 191.567 807 114.004C733.505 35.2248 670.268 16.5263 569.989 18.6428C561.7 18.8177 553.433 19.9997 545.429 22.1594C488.295 37.5746 453.299 54.6834 404.612 102.747C397.146 110.118 390.888 118.687 386.057 127.999C342.186 212.554 336.289 264.404 347.716 343.621C349.428 355.487 353.18 367.041 359.034 377.504Z" stroke="white" stroke-width="30"/>'
      + '<path d="M652.5 222.004L712 294.504L641.5 328.004" stroke="white" stroke-width="30" stroke-linecap="round"/>'
      + '<path d="M617 399.004 C670.156 402.715 723.163 404.415 773.5 369.004" stroke="white" stroke-width="30" stroke-linecap="round"/>'
      + '<path d="M342.5 222.004L910 24" stroke="white" stroke-width="28" stroke-linecap="round"/>'
      + '<circle cx="559" cy="257.504" r="25" fill="white"/>'
      + '<circle cx="737" cy="214.504" r="25" fill="white"/>'
      + '</svg>';
    v.appendChild(head);
    const mount = () => {
      const root = document.documentElement;
      if (root && !v.isConnected) root.appendChild(v);
    };
    if (document.readyState === 'loading') document.addEventListener('DOMContentLoaded', mount);
    mount();
    window.__sw_boot = v;
    window.addEventListener('load', () => setTimeout(() => window.__sw_bootOff(), 2500));
  })();

  // ---- linee mini da scroll: giu` si nascondono, su riappaiono ----
  // Solo sui cambi direzione (niente spam): la barra decide con setLines.
  window.__sw_lastY = window.scrollY || 0;
  window.__sw_dir = 'up';
  document.addEventListener('scroll', () => {
    const y = window.scrollY || 0;
    if (Math.abs(y - window.__sw_lastY) < 6) return;
    const dir = y <= 8 ? 'up' : (y > window.__sw_lastY ? 'down' : 'up');
    window.__sw_lastY = y;
    if (dir === window.__sw_dir) return;
    window.__sw_dir = dir;
    try { window.ipc.postMessage(JSON.stringify({cmd:'lines', value: dir === 'up' ? '1' : '0'})); } catch(_){}
  }, {passive:true, capture:true});

  // ---- home rilevata: la pagina lo segnala a documento pronto ----
  const reportHome = () => {
    try { if (window.__sw_isHome) window.ipc.postMessage(JSON.stringify({cmd:'athome'})); } catch(e){}
  };
  if (document.readyState === 'loading') document.addEventListener('DOMContentLoaded', reportHome);
  else reportHome();

  // ---- transizione pagine: blur totale che sfuma appena c'e` contenuto ----
  // Niente fondo nero appeso: overlay trasparente con backdrop-filter su
  // tutto il viewport. Nel body (mai in documentElement: hydration-safe).
  (function mountPageFade(){
    if (window.__sw_pagefade) return;
    const d = document.createElement('div');
    d.id = '__sw_pagefade';
    d.style.cssText = 'position:fixed!important;inset:0!important;z-index:2147482900!important;'
      + 'pointer-events:none!important;'
      + 'backdrop-filter:blur(20px) saturate(1.1)!important;'
      + '-webkit-backdrop-filter:blur(20px) saturate(1.1)!important;'
      + 'transition:opacity .38s ease;';
    const mount = () => {
      const b = document.body;
      if (b && !d.isConnected) b.appendChild(d);
    };
    if (document.readyState === 'loading') document.addEventListener('DOMContentLoaded', mount);
    mount();
    window.__sw_pagefade = d;
    let done = false;
    const fadeOut = () => {
      if (done) return; done = true;
      d.style.opacity = '0';
      setTimeout(() => { d.style.display = 'none'; }, 420);
    };
    // Via al primo paint (non a tempo fisso): se la pagina e` gia` pronta
    // non resta un secondo di troppo; se e` vuota si vedra` il bianco.
    const early = () => {
      requestAnimationFrame(() => requestAnimationFrame(fadeOut));
    };
    if (document.readyState === 'loading') document.addEventListener('DOMContentLoaded', early);
    else early();
    window.addEventListener('load', fadeOut);
    setTimeout(fadeOut, 3000);
    if (document.readyState === 'complete') fadeOut();
  })();
  // Copertura istantanea della vecchia pagina. Mai appesa: se non parte
  // una vera navigazione si richiude da sola (il doc nuovo ha la sua).
  window.__sw_pageOut = () => {
    try {
      const d = window.__sw_pagefade;
      if (!d) return;
      d.style.transition = 'none';
      d.style.display = '';
      d.style.opacity = '1';
      requestAnimationFrame(() => requestAnimationFrame(() => {
        d.style.transition = 'opacity .38s ease';
      }));
      setTimeout(() => {
        try {
          d.style.transition = 'opacity .38s ease';
          d.style.opacity = '0';
          setTimeout(() => { if (d.style.opacity === '0') d.style.display = 'none'; }, 420);
        } catch(e){}
      }, 700);
    } catch(e){}
  };

  // ---- scorciatoie ----
  document.addEventListener('keydown', e => {
    if ((e.ctrlKey||e.metaKey) && e.shiftKey && (e.key==='H'||e.key==='h')) { e.preventDefault(); window.__sw_pick(); }
    if ((e.ctrlKey||e.metaKey) && (e.key==='l'||e.key==='L')) {
      e.preventDefault();
      try { window.ipc.postMessage(JSON.stringify({cmd:'focusbar'})); } catch(_){}
    }
    if ((e.ctrlKey||e.metaKey) && (e.key==='t'||e.key==='T')) {
      e.preventDefault();
      try { window.ipc.postMessage(JSON.stringify({cmd:'newtab'})); } catch(_){}
    }
    if ((e.ctrlKey||e.metaKey) && (e.key==='w'||e.key==='W')) {
      e.preventDefault();
      try { window.ipc.postMessage(JSON.stringify({cmd:'closetab'})); } catch(_){}
    }
  });
})();
"#;

#[derive(Deserialize)]
struct Msg {
    cmd: String,
    value: Option<String>,
    engine: Option<String>,
    selector: Option<String>,
    host: Option<String>,
}

/// Preferenze persistenti (prefs.json): motore + widget home.
fn def_true() -> bool {
    true
}
#[derive(Serialize, Deserialize, Clone, Copy)]
struct WidgetPrefs {
    clock: bool,
    buddy: bool,
    date: bool,
    #[serde(default = "def_true")]
    meteo: bool,
    #[serde(default = "def_true")]
    pomodoro: bool,
}
impl Default for WidgetPrefs {
    fn default() -> Self {
        Self {
            clock: true,
            buddy: true,
            date: true,
            meteo: true,
            pomodoro: true,
        }
    }
}
#[derive(Serialize, Deserialize, Default)]
struct Prefs {
    engine: Option<String>,
    widgets: Option<WidgetPrefs>,
    home_order: Option<Vec<String>>,
    home_size: Option<HashMap<String, [u32; 2]>>,
    home_pos: Option<HashMap<String, [i32; 2]>>,
    home_texts: Option<Vec<NoteCfg>>,
    home_anchor: Option<HashMap<String, Vec<i32>>>,
}

/// Nota testuale della home (id stabile, geometria e testo persistenti).
#[derive(Serialize, Deserialize, Clone)]
struct NoteCfg {
    id: String,
    text: String,
    x: i32,
    y: i32,
    w: u32,
    h: u32,
    hidden: bool,
}

/// Ordine home sanitizzato (solo id noti, mancanti in coda).
fn clean_order(v: Option<Vec<String>>) -> Vec<String> {
    let known = ["clock", "buddy", "date", "meteo", "pomodoro"];
    let keep = |s: &String| known.contains(&s.as_str()) || s.starts_with("note-");
    let mut out: Vec<String> = v.unwrap_or_default().into_iter().filter(keep).collect();
    for k in known {
        if !out.iter().any(|s| s == k) {
            out.push(k.to_string());
        }
    }
    out
}

/// Eventi custom: tick cursore/tab + boot con espansione.
/// La creazione tab e` differita (mai costruire WebView dentro l'handler IPC:
/// deadlock da rientro). I tick espandono la finestra col contenuto gia` dentro.
#[derive(Debug, Clone, Copy)]
enum UserEvent {
    CursorTick { x: i32, y: i32 },
    NewTab,
    SplashTick(u32),
    SplashDone,
}

// ---------- tabs (una WebView per tab, visibile solo l'attiva) ----------

struct TabMeta {
    id: u64,
    title: Rc<RefCell<String>>,
    url: Rc<RefCell<String>>,
    loading: Rc<Cell<bool>>,
}

struct TabSlot {
    meta: TabMeta,
    /// Vista della tab. None mentre e` attiva (sta in content_rc).
    view: Option<WebView>,
}

/// Stato condiviso per le tab (tutto sul main thread).
#[derive(Clone)]
struct TabCtx {
    tabs: Rc<RefCell<Vec<TabSlot>>>,
    active: Rc<Cell<u64>>,
    next_id: Rc<Cell<u64>>,
    content_rc: Rc<RefCell<Option<WebView>>>,
    bar_rc: Rc<RefCell<Option<WebView>>>,
    window: Rc<Window>,
    collapsed: Rc<Cell<bool>>,
    loading: Rc<Cell<bool>>,
    focused: Rc<Cell<bool>>,
    hover_armed: Rc<Cell<bool>>,
    nav_auto: Rc<Cell<bool>>,
    on_home: Rc<Cell<bool>>,
    menu_open: Rc<Cell<bool>>,
    hides: Rc<RefCell<HashMap<String, Vec<String>>>>,
    hide_path: PathBuf,
    prefs_path: PathBuf,
    history: Rc<RefCell<Vec<HistoryEntry>>>,
    hist_path: PathBuf,
    proxy: tao::event_loop::EventLoopProxy<UserEvent>,
    boot_signal: Arc<AtomicBool>,
    engine_tpl: Rc<RefCell<String>>,
    widgets: Rc<RefCell<WidgetPrefs>>,
    home_order: Rc<RefCell<Vec<String>>>,
    widget_size: Rc<RefCell<HashMap<String, [u32; 2]>>>,
    home_pos: Rc<RefCell<HashMap<String, [i32; 2]>>>,
    home_texts: Rc<RefCell<Vec<NoteCfg>>>,
    home_anchor: Rc<RefCell<HashMap<String, Vec<i32>>>>,
    #[cfg(target_os = "windows")]
    bcore: bar::BarCore,
}

fn fresh_meta(ctx: &TabCtx) -> TabMeta {
    let id = ctx.next_id.get();
    ctx.next_id.set(id + 1);
    TabMeta {
        id,
        title: Rc::new(RefCell::new(String::new())),
        url: Rc::new(RefCell::new(HOME_URL.to_string())),
        loading: Rc::new(Cell::new(false)),
    }
}

/// Config home alla pagina ([widgets + order + sizes + pos + texts + anchor]).
fn push_home_cfg(ctx: &TabCtx) {
    let js = format!(
        "window.__sw_homeCfg&&window.__sw_homeCfg({})",
        serde_json::json!({
            "widgets": *ctx.widgets.borrow(),
            "order": *ctx.home_order.borrow(),
            "sizes": *ctx.widget_size.borrow(),
            "pos": *ctx.home_pos.borrow(),
            "texts": *ctx.home_texts.borrow(),
            "anchor": *ctx.home_anchor.borrow(),
        })
    );
    if let Some(c) = ctx.content_rc.borrow().as_ref() {
        let _ = c.evaluate_script(&js);
    }
}

/// Manda la lista tab alla barra ([{id,title,active}]).
fn push_tabs_ui(ctx: &TabCtx) {
    let items: Vec<serde_json::Value> = {
        let tabs = ctx.tabs.borrow();
        let active = ctx.active.get();
        tabs.iter()
            .map(|s| {
                let title = s.meta.title.borrow().clone();
                let url = s.meta.url.borrow().clone();
                serde_json::json!({
                    "id": s.meta.id.to_string(),
                    "title": if title.is_empty() {
                        "Nuova scheda".to_string()
                    } else {
                        title
                    },
                    "host": host_of(&url),
                    "active": s.meta.id == active,
                })
            })
            .collect()
    };
    if let Some(b) = ctx.bar_rc.borrow().as_ref() {
        let js = format!(
            "window.renderTabs&&window.renderTabs({})",
            serde_json::to_string(&items).unwrap_or_default()
        );
        let _ = b.evaluate_script(&js);
    }
}

/// Cronologia alla barra per i suggerimenti omnibox (ultime 150, dedup URL).
fn push_hist_ui(ctx: &TabCtx) {
    let items: Vec<serde_json::Value> = {
        let hh = ctx.history.borrow();
        let mut seen = std::collections::HashSet::new();
        hh.iter()
            .rev()
            .filter(|e| seen.insert(e.url.clone()))
            .take(150)
            .map(|e| serde_json::json!({"url": e.url, "title": e.title, "ts": e.ts}))
            .collect()
    };
    if let Some(b) = ctx.bar_rc.borrow().as_ref() {
        let js = format!(
            "window.setHist&&window.setHist({})",
            serde_json::to_string(&items).unwrap_or_default()
        );
        let _ = b.evaluate_script(&js);
    }
}

/// Nasconde la vista attiva corrente (senza cambiare stato).
fn hide_active_view(ctx: &TabCtx) {
    let old_id = ctx.active.get();
    let old_view = ctx.content_rc.borrow_mut().take();
    if let Some(old) = old_view {
        let _ = old.set_visible(false);
        let mut tabs = ctx.tabs.borrow_mut();
        if let Some(slot) = tabs.iter_mut().find(|s| s.meta.id == old_id) {
            slot.view = Some(old);
        }
    }
}

fn api_switch_tab(ctx: &TabCtx, id: u64) {
    if id == ctx.active.get() {
        return;
    }
    {
        let tabs = ctx.tabs.borrow();
        if !tabs.iter().any(|s| s.meta.id == id) {
            return;
        }
    }
    hide_active_view(ctx);
    let shown = {
        let mut tabs = ctx.tabs.borrow_mut();
        match tabs.iter_mut().find(|s| s.meta.id == id) {
            Some(slot) => slot.view.take(),
            None => None,
        }
    };
    let Some(view) = shown else { return };
    let _ = view.set_visible(true);
    *ctx.content_rc.borrow_mut() = Some(view);
    ctx.active.set(id);
    // specchia stato globale dalla tab
    let (loading, url) = {
        match ctx
            .tabs
            .borrow()
            .iter()
            .find(|s| s.meta.id == id)
        {
            Some(slot) => (slot.meta.loading.get(), slot.meta.url.borrow().clone()),
            None => (false, String::new()),
        }
    };
    ctx.loading.set(loading);
    ctx.on_home.set(is_home_url(&url));
    apply_layout(
        &ctx.bar_rc,
        &ctx.content_rc,
        &ctx.window,
        ctx.collapsed.get(),
        loading,
    );
    if let Some(b) = ctx.bar_rc.borrow().as_ref() {
        if is_home_url(&url) {
            let _ = b.evaluate_script("window.setAddr(\"\")");
        } else if url.starts_with("http") {
            let js = format!(
                "window.setAddr({})",
                serde_json::to_string(&url).unwrap_or_default()
            );
            let _ = b.evaluate_script(&js);
        }
        let _ = b.evaluate_script(if loading {
            "window.setLoading&&window.setLoading(true)"
        } else {
            "window.setLoading&&window.setLoading(false)"
        });
    }
    push_tabs_ui(ctx);
    if let Some(c) = ctx.content_rc.borrow().as_ref() {
        // cambio tab = flash blur rapido (solo se mini; espansa ha già la rampa)
        if ctx.collapsed.get() {
            let _ = c.evaluate_script("window.__sw_flashVeil&&window.__sw_flashVeil()");
        }
        let _ = c.focus();
    }
}

fn api_close_tab(ctx: &TabCtx, id: Option<u64>) {
    let id = id.unwrap_or_else(|| ctx.active.get());
    if ctx.tabs.borrow().len() <= 1 {
        return; // almeno una tab
    }
    let idx = match ctx.tabs.borrow().iter().position(|s| s.meta.id == id) {
        Some(i) => i,
        None => return,
    };
    let was_active = id == ctx.active.get();
    if was_active {
        // droppata = HWND distrutto
        drop(ctx.content_rc.borrow_mut().take());
    }
    drop(ctx.tabs.borrow_mut().remove(idx));
    if was_active {
        let nid = {
            let tabs = ctx.tabs.borrow();
            tabs.get(idx.min(tabs.len() - 1)).map(|s| s.meta.id)
        };
        if let Some(nid) = nid {
            api_switch_tab(ctx, nid);
        }
    }
    push_tabs_ui(ctx);
}

fn api_new_tab(ctx: &TabCtx) {
    hide_active_view(ctx);
    let meta = fresh_meta(ctx);
    let id = meta.id;
    ctx.tabs.borrow_mut().push(TabSlot { meta, view: None });
    ctx.active.set(id);
    ctx.loading.set(false);
    ctx.on_home.set(true);
    let view = create_tab_view(ctx, id, HOME_URL);
    *ctx.content_rc.borrow_mut() = Some(view);
    apply_layout(
        &ctx.bar_rc,
        &ctx.content_rc,
        &ctx.window,
        ctx.collapsed.get(),
        false,
    );
    if let Some(b) = ctx.bar_rc.borrow().as_ref() {
        let _ = b.evaluate_script("window.setAddr(\"\")");
        let _ = b.evaluate_script("window.setLoading&&window.setLoading(false)");
    }
    push_tabs_ui(ctx);
    if let Some(c) = ctx.content_rc.borrow().as_ref() {
        let _ = c.focus();
    }
}

/// Costruisce la WebView di una tab (stessi handler della vecchia singola,
/// ma con stato per-tab + UI solo se attiva).
fn create_tab_view(ctx: &TabCtx, id: u64, url: &str) -> WebView {
    let c_ipc = ctx.clone();
    let c_title = ctx.clone();
    let c_load = ctx.clone();
    let c_new = ctx.clone();
    let scale = ctx.window.scale_factor();
    let size = ctx.window.inner_size().to_logical::<f64>(scale);
    let content_rect = Rect {
        position: LogicalPosition::new(0.0, 0.0).into(),
        size: LogicalSize::new(size.width, size.height.max(100.0)).into(),
    };
    WebViewBuilder::new()
        .with_url(url)
        .with_custom_protocol("searchhome".into(), |_id, req| {
            searchhome_response(req)
        })
        .with_bounds(content_rect)
        .with_devtools(true)
        .with_initialization_script(INIT_SCRIPT)
        .with_ipc_handler(move |req: wry::http::Request<String>| {
            let body = req.body();
            let msg: Msg = match serde_json::from_str(body) {
                Ok(m) => m,
                Err(_) => return,
            };
            match msg.cmd.as_str() {
                // dalla home: forza barra mini in chat (1) o rilascia (0).
                // Il velo nativo segue da solo (poll legge `collapsed`).
                "forcebar" => {
                    let mini = msg.value.as_deref() == Some("1");
                    c_ipc.hover_armed.set(!mini);
                    c_ipc.collapsed.set(mini);
                    apply_layout(
                        &c_ipc.bar_rc,
                        &c_ipc.content_rc,
                        &c_ipc.window,
                        mini,
                        c_ipc.loading.get(),
                    );
                }
                // dal content: salva selettore nascosto
                "hide" => {                    if let (Some(sel), Some(host)) = (msg.selector, msg.host) {
                        let mut m = c_ipc.hides.borrow_mut();
                        let v = m.entry(host).or_default();
                        if !v.contains(&sel) {
                            v.push(sel);
                            save_json(&c_ipc.hide_path, &*m);
                        }
                    }
                }
                // dalla home: visibilita` widget (salva + rimanda cfg).
                "widget" => {
                    if let Some(raw) = msg.value.as_deref() {
                        let mut kv = raw.splitn(2, '=');
                        if let (Some(k), Some(v)) = (kv.next(), kv.next()) {
                            let mut w = *c_ipc.widgets.borrow();
                                match k {
                                    "clock" => w.clock = v == "1",
                                    "buddy" => w.buddy = v == "1",
                                    "date" => w.date = v == "1",
                                    "meteo" => w.meteo = v == "1",
                                    "pomodoro" => w.pomodoro = v == "1",
                                    _ => {}
                                }
                            *c_ipc.widgets.borrow_mut() = w;
                            let mut p: Prefs = load_json(&c_ipc.prefs_path);
                            p.widgets = Some(w);
                            save_json(&c_ipc.prefs_path, &p);
                            // Niente echo: la pagina ha gia` applicato tutto,
                            // e un push qui rimetterebbe dati stanchi in memoria.
                        }
                    }
                }
                // dalla home: ordine widget (csv id).
                "homeorder" => {
                    if let Some(raw) = msg.value.as_deref() {
                        let order = clean_order(Some(
                            raw.split(',')
                                .map(|s| s.trim().to_string())
                                .filter(|s| !s.is_empty())
                                .collect(),
                        ));
                        *c_ipc.home_order.borrow_mut() = order;
                        let mut p: Prefs = load_json(&c_ipc.prefs_path);
                        p.home_order = Some(c_ipc.home_order.borrow().clone());
                        save_json(&c_ipc.prefs_path, &p);
                    }
                }
                // dalla home: dimensione widget (id=WxH).
                "homesize" => {
                    if let Some(raw) = msg.value.as_deref() {
                        let mut kv = raw.splitn(2, '=');
                        if let (Some(k), Some(v)) = (kv.next(), kv.next()) {
                            let mut wh = v.split('x');
                            if let (Some(w), Some(h)) = (wh.next(), wh.next()) {
                                if let (Ok(w), Ok(h)) =
                                    (w.parse::<u32>(), h.parse::<u32>())
                                {
                                    let w = w.clamp(48, 400);
                                    let h = h.clamp(48, 400);
                                    c_ipc
                                        .widget_size
                                        .borrow_mut()
                                        .insert(k.to_string(), [w, h]);
                                    let mut p: Prefs = load_json(&c_ipc.prefs_path);
                                    p.home_size = Some(
                                        c_ipc.widget_size.borrow().clone(),
                                    );
                                    save_json(&c_ipc.prefs_path, &p);
                                }
                            }
                        }
                    }
                }
                // dalla home: posizione widget (id=x,y).
                "homepos" => {
                    if let Some(raw) = msg.value.as_deref() {
                        let mut kv = raw.splitn(2, '=');
                        if let (Some(k), Some(v)) = (kv.next(), kv.next()) {
                            let mut xy = v.split(',');
                            if let (Some(x), Some(y)) = (xy.next(), xy.next()) {
                                if let (Ok(x), Ok(y)) =
                                    (x.parse::<i32>(), y.parse::<i32>())
                                {
                                    c_ipc.home_pos.borrow_mut().insert(
                                        k.to_string(),
                                        [x.max(0), y.max(0)],
                                    );
                                    let mut p: Prefs = load_json(&c_ipc.prefs_path);
                                    p.home_pos = Some(
                                        c_ipc.home_pos.borrow().clone(),
                                    );
                                    save_json(&c_ipc.prefs_path, &p);
                                }
                            }
                        }
                    }
                }
                // dalla home: ancora widget (id=ax,ay,ox,oy[,v]).
                "homeanchor" => {
                    if let Some(raw) = msg.value.as_deref() {
                        let mut kv = raw.splitn(2, '=');
                        if let (Some(k), Some(v)) = (kv.next(), kv.next()) {
                            let n: Vec<i32> = v
                                .split(',')
                                .filter_map(|s| s.parse().ok())
                                .collect();
                            let ok_len = n.len() == 4 || n.len() == 5;
                            if ok_len
                                && (0..=2).contains(&n[0])
                                && (0..=2).contains(&n[1])
                            {
                                c_ipc.home_anchor.borrow_mut().insert(k.to_string(), n);
                                let mut p: Prefs = load_json(&c_ipc.prefs_path);
                                p.home_anchor = Some(
                                    c_ipc.home_anchor.borrow().clone(),
                                );
                                save_json(&c_ipc.prefs_path, &p);
                            }
                        }
                    }
                }
                // dalla home: reset layout (solo orologio/buddy/calendario).
                "homereset" => {
                    let mut p: Prefs = load_json(&c_ipc.prefs_path);
                    p.home_pos = None;
                    p.home_anchor = None;
                    p.home_size = None;
                    p.home_texts = None;
                    p.widgets = Some(WidgetPrefs {
                        clock: true,
                        buddy: true,
                        date: true,
                        meteo: false,
                        pomodoro: false,
                    });
                    save_json(&c_ipc.prefs_path, &p);
                    c_ipc.home_pos.borrow_mut().clear();
                    c_ipc.home_anchor.borrow_mut().clear();
                    c_ipc.widget_size.borrow_mut().clear();
                    c_ipc.home_texts.borrow_mut().clear();
                    *c_ipc.widgets.borrow_mut() = p.widgets.unwrap_or_default();
                    push_home_cfg(&c_ipc);
                }
                "hometext" => {
                    if let Some(raw) = msg.value.as_deref() {
                        if let Ok(n) = serde_json::from_str::<NoteCfg>(raw) {
                            let mut tt = c_ipc.home_texts.borrow_mut();
                            if let Some(old) = tt.iter_mut().find(|t| t.id == n.id) {
                                *old = n;
                            } else {
                                tt.push(n);
                            }
                            let mut p: Prefs = load_json(&c_ipc.prefs_path);
                            p.home_texts = Some(tt.clone());
                            save_json(&c_ipc.prefs_path, &p);
                        }
                    }
                }
                // dalla home custom: naviga (motore ricordato dalla barra)
                "nav" => {
                    if let (Some(c), Some(raw)) =
                        (c_ipc.content_rc.borrow().as_ref(), msg.value)
                    {
                        let eng = msg.engine.clone().or_else(|| {
                            Some(c_ipc.engine_tpl.borrow().clone())
                        });
                        let _ = c.load_url(&normalize_input(&raw, eng.as_deref()));
                    }
                }
                // dal menu fumetto di buddy: azioni rapide sulla tab attiva
                "buact" => match msg.value.as_deref() {
                    Some("newtab") => {
                        let _ = c_ipc.proxy.send_event(UserEvent::NewTab);
                    }
                    Some("home") => {
                        if let Some(c) = c_ipc.content_rc.borrow().as_ref() {
                            c_ipc.nav_auto.set(true);
                            let _ = c.evaluate_script(
                                "window.__sw_pageOut&&window.__sw_pageOut()",
                            );
                            let _ = c.load_url(HOME_URL);
                        }
                    }
                    Some("reload") => {
                        if let Some(c) = c_ipc.content_rc.borrow().as_ref() {
                            c_ipc.nav_auto.set(true);
                            let _ = c.evaluate_script(
                                "window.__sw_pageOut&&window.__sw_pageOut()",
                            );
                            let _ = c.reload();
                        }
                    }
                    _ => {}
                },
                // dalla home custom: resta aperta sempre
                "athome" => {
                    c_ipc.on_home.set(true);
                }
                // dal content: focus barra (Ctrl+L nella pagina)
                "focusbar" => {
                    c_ipc.focused.set(true);
                    if let Some(b) = c_ipc.bar_rc.borrow().as_ref() {
                        let _ = b.evaluate_script("window.focusAddr()");
                        let _ = b.focus();
                    }
                }
                // dal content: direzione scroll → linee mini on/off
                "lines" => {
                    let show = msg.value.as_deref() == Some("1");
                    if let Some(b) = c_ipc.bar_rc.borrow().as_ref() {
                        let _ = b.evaluate_script(if show {
                            "window.setLines&&window.setLines(true)"
                        } else {
                            "window.setLines&&window.setLines(false)"
                        });
                    }
                }
                // scorciatoie tab dalla pagina (creazione differita al loop)
                "newtab" => {
                    let _ = c_ipc.proxy.send_event(UserEvent::NewTab);
                }
                "closetab" => {
                    api_close_tab(&c_ipc, None);
                }
                _ => {}
            }
        })
        .with_document_title_changed_handler(move |t: String| {
            {
                if let Some(slot) = c_title.tabs.borrow_mut().iter_mut().find(|s| s.meta.id == id)
                {
                    // Sulla home l'host finto pre-parse non e` un titolo.
                    let home =
                        is_home_url(&slot.meta.url.borrow());
                    *slot.meta.title.borrow_mut() = if home {
                        String::new()
                    } else {
                        t
                    };
                }
            }
            push_tabs_ui(&c_title);
        })
        .with_on_page_load_handler(move |ev: PageLoadEvent, url: String| {
            let is_active = c_load.active.get() == id;
            // stato per-tab sempre
            if matches!(ev, PageLoadEvent::Started) {
                if let Some(slot) = c_load.tabs.borrow_mut().iter_mut().find(|s| s.meta.id == id)
                {
                    slot.meta.loading.set(true);
                    *slot.meta.url.borrow_mut() = url.clone();
                }
                if !is_active {
                    return;
                }
                c_load.loading.set(true);
                // Via dalla home verso http(s): non siamo piu` in home.
                // (La home custom ha URL http finto: esclusa.)
                if url.starts_with("http") && !is_home_url(&url) {
                    c_load.on_home.set(false);
                }
                // Refresh fascia (10 <-> 30px) senza cambiare stato.
                apply_layout(
                    &c_load.bar_rc,
                    &c_load.content_rc,
                    &c_load.window,
                    c_load.collapsed.get(),
                    true,
                );
                #[cfg(target_os = "windows")]
                bar::sync_position(&c_load.bcore);
                // Velo corto da loading al posto della rampa intera,
                // con l'URL che sta caricando. Copre anche il teardown
                // (vale per click su link, senza IPC dedicato).
                if let Some(c) = c_load.content_rc.borrow().as_ref() {
                    let _ = c.evaluate_script("window.__sw_pageOut&&window.__sw_pageOut()");
                    let _ = c.evaluate_script("window.__sw_setLoadVeil&&window.__sw_setLoadVeil(true)");
                    let _ = c.evaluate_script("window.__sw_setVeil&&window.__sw_setVeil(false)");
                    let js = format!(
                        "window.setLoading&&window.setLoading(true,{})",
                        serde_json::to_string(&url).unwrap_or_default()
                    );
                    if let Some(b) = c_load.bar_rc.borrow().as_ref() {
                        let _ = b.evaluate_script(&js);
                    }
                }
                return;
            }
            if !matches!(ev, PageLoadEvent::Finished) {
                return;
            }
            // Primo documento pronto: via libera all'espansione.
            c_load.boot_signal.store(true, Ordering::Release);
            let cleared_home = if let Some(slot) =
                c_load.tabs.borrow_mut().iter_mut().find(|s| s.meta.id == id)
            {
                slot.meta.loading.set(false);
                *slot.meta.url.borrow_mut() = url.clone();
                // Home: scarta eventuale titolo-host pre-parse.
                if is_home_url(&url) {
                    slot.meta.title.borrow_mut().clear();
                    true
                } else {
                    false
                }
            } else {
                false
            };
            if cleared_home {
                push_tabs_ui(&c_load);
            }
            // history (solo http reale, mai la home custom) per ogni tab
            if url.starts_with("http") && !is_home_url(&url) {
                let title = c_load
                    .tabs
                    .borrow()
                    .iter()
                    .find(|s| s.meta.id == id)
                    .map(|s| s.meta.title.borrow().clone())
                    .unwrap_or_default();
                let mut hh = c_load.history.borrow_mut();
                if hh.last().map(|e| &e.url) != Some(&url) {
                    hh.push(HistoryEntry {
                        url: url.clone(),
                        title,
                        ts: now_ts(),
                    });
                    if hh.len() > 2000 {
                        let n = hh.len() - 2000;
                        hh.drain(0..n);
                    }
                    save_json(&c_load.hist_path, &*hh);
                }
                drop(hh);
                push_hist_ui(&c_load);
            }
            if !is_active {
                return;
            }
            c_load.loading.set(false);
            // Refresh fascia (30 -> 10px) senza cambiare stato.
            apply_layout(
                &c_load.bar_rc,
                &c_load.content_rc,
                &c_load.window,
                c_load.collapsed.get(),
                false,
            );
            #[cfg(target_os = "windows")]
            bar::sync_position(&c_load.bcore);
            // sync indirizzo nella pill + spegni indicatore
            // (solo http(s) reale: la home svuota la pill)
            if let Some(b) = c_load.bar_rc.borrow().as_ref() {
                if is_home_url(&url) {
                    let _ = b.evaluate_script("window.setAddr(\"\")");
                } else if url.starts_with("http") {
                    let js = format!(
                        "window.setAddr({})",
                        serde_json::to_string(&url).unwrap_or_default()
                    );
                    let _ = b.evaluate_script(&js);
                }
                let _ = b.evaluate_script("window.setLoading&&window.setLoading(false)");
            }
            // sync velo SEMPRE: i documenti nuovi lo montano visibile di
            // default, e senza cambio stato nessuno lo risincronizzerebbe.
            // A fine loading torna la rampa (o niente, da mini).
            if let Some(c) = c_load.content_rc.borrow().as_ref() {
                let _ = c.evaluate_script("window.__sw_setLoadVeil&&window.__sw_setLoadVeil(false)");
                // home: visibilita` widget dalle prefs (vale anche al reload)
                if is_home_url(&url) {
                    push_home_cfg(&c_load);
                }
                let _ = c.evaluate_script(if c_load.collapsed.get() {
                    "window.__sw_setVeil&&window.__sw_setVeil(false)"
                } else {
                    "window.__sw_setVeil&&window.__sw_setVeil(true)"
                });
            }
            if !c_load.focused.get()
                && !c_load.collapsed.get()
                && c_load.nav_auto.get()
                && !c_load.on_home.get()
                && !c_load.menu_open.get()
            {
                // Fine load da pill/ricarica: l'hover si disattiva da solo
                // (ma mai in scrittura). Avanti/indietro non lo toccano.
                // Disarma la zona finche` il cursore non ne esce: niente
                // riespansione immediata sotto il mouse fermo.
                c_load.nav_auto.set(false);
                c_load.collapsed.set(true);
                c_load.hover_armed.set(false);
                apply_layout(
                    &c_load.bar_rc,
                    &c_load.content_rc,
                    &c_load.window,
                    true,
                    false,
                );
                #[cfg(target_os = "windows")]
                bar::bar_collapse(&c_load.bcore);
            }
            // reinietta hide per host
            let host = host_of(&url);
            let sels = c_load
                .hides
                .borrow()
                .get(&host)
                .cloned()
                .unwrap_or_default();
            if !sels.is_empty() {
                if let Some(c) = c_load.content_rc.borrow().as_ref() {
                    let js = format!(
                        "window.__sw_applyHides({})",
                        serde_json::to_string(&sels).unwrap_or_default()
                    );
                    let _ = c.evaluate_script(&js);
                }
            }
        })
        .with_new_window_req_handler(move |url: String, _| {
            let tabs = c_new.tabs.borrow();
            let done = match tabs.iter().find(|s| s.meta.id == id) {
                Some(slot) => match slot.view.as_ref() {
                    Some(v) => v.load_url(&url).is_ok(),
                    None => c_new
                        .content_rc
                        .borrow()
                        .as_ref()
                        .map(|c| c.load_url(&url).is_ok())
                        .unwrap_or(false),
                },
                None => false,
            };
            let _ = done;
            NewWindowResponse::Deny
        })
        .with_download_started_handler(move |url: String, path: &mut PathBuf| {
            let dl = dirs::download_dir().unwrap_or_else(data_dir);
            let name = url
                .rsplit('/')
                .next()
                .unwrap_or("download")
                .split('?')
                .next()
                .unwrap_or("download");
            *path = dl.join(name);
            true
        })
        .build_as_child(ctx.window.as_ref())
        .expect("content webview")
}

fn main() {
    let dir = data_dir();
    let hist_path = dir.join("history.json");
    let hide_path = dir.join("hide.json");
    let prefs_path = dir.join("prefs.json");

    let history: Rc<RefCell<Vec<HistoryEntry>>> =
        Rc::new(RefCell::new(load_json(&hist_path)));
    let hides: Rc<RefCell<HashMap<String, Vec<String>>>> =
        Rc::new(RefCell::new(load_json(&hide_path)));
    // Motore ricordato tra riavvii (la barra lo rimanda a ogni cambio).
    let prefs: Prefs = load_json(&prefs_path);
    let engine_tpl: Rc<RefCell<String>> = Rc::new(RefCell::new(
        prefs.engine.clone().unwrap_or_else(|| "https://duckduckgo.com/?q=%s".to_string()),
    ));
    let widget_prefs: Rc<RefCell<WidgetPrefs>> =
        Rc::new(RefCell::new(prefs.widgets.unwrap_or_default()));

    let event_loop: EventLoop<UserEvent> =
        EventLoopBuilder::<UserEvent>::with_user_event().build();
    // Borderless: niente titlebar di sistema, il chrome Ã¨ nostro (pill + controlli).
    let window: Rc<Window> = Rc::new(
        WindowBuilder::new()
            .with_title(concat!("search ", env!("CARGO_PKG_VERSION")))
            .with_decorations(false)
            .with_resizable(true)
            .with_min_inner_size(LogicalSize::new(800.0, 600.0))
            .with_inner_size(LogicalSize::new(1200.0, 800.0))
            .with_visible(true)
            .build(&event_loop)
            .expect("window"),
    );
    #[cfg(target_os = "windows")]
    apply_win11_style(&window);
    #[cfg(target_os = "windows")]
    apply_dark_background(&window);
    // Rettangolo target dell'espansione (dove l'OS ha messo la finestra).
    let scale0 = window.scale_factor();
    let tgt_size = window.inner_size();
    let tgt_pos = window
        .outer_position()
        .unwrap_or(tao::dpi::PhysicalPosition::new(100, 100));
    // Il quadrato E` gia` il browser: la finestra e` visibile da subito
    // (tile scura istantanea), il contenuto appare appena pronto e poi espande.
    // Il client esatto (220x220) viene forzato al tick0: prima le decorazioni
    // non sono ancora settle e ogni misura eredita 30px di caption.
    {
        let tc = tgt_pos.to_logical::<f64>(scale0);
        let tl = tgt_size.to_logical::<f64>(scale0);
        window.set_outer_position(tao::dpi::LogicalPosition::new(
            tc.x + (tl.width - 220.0) / 2.0,
            tc.y + (tl.height - 220.0) / 2.0,
        ));
        window.set_inner_size(LogicalSize::new(220.0, 220.0));
    }
    let splash_pos = window
        .outer_position()
        .unwrap_or(tao::dpi::PhysicalPosition::new(
            tgt_pos.x + tgt_size.width as i32 / 2 - 110,
            tgt_pos.y + tgt_size.height as i32 / 2 - 110,
        ));
    let splash_size = window.inner_size();
    // boot_ready = primo contenuto pronto (o timeout): via all'espansione.
    let boot_signal: Arc<AtomicBool> = Arc::new(AtomicBool::new(false));
    let maximized: Rc<Cell<bool>> = Rc::new(Cell::new(false));
    // loading = pagina in caricamento; collapsed = velo mini;
    // hovered/focused = mouse o scrittura sulla barra (mai collassare sopra).
    let loading: Rc<Cell<bool>> = Rc::new(Cell::new(true));
    let collapsed: Rc<Cell<bool>> = Rc::new(Cell::new(false));
    let hovered: Rc<Cell<bool>> = Rc::new(Cell::new(false));
    let focused: Rc<Cell<bool>> = Rc::new(Cell::new(false));
    // hover_armed = la zona top puo` riespandere (disarmato dopo
    // auto-collapse a fine load: niente riespansione immediata).
    let hover_armed: Rc<Cell<bool>> = Rc::new(Cell::new(true));
    // nav_auto = l'ultimo load parte da pill/ricarica (auto-dismiss a fine
    // load). Avanti/indietro non disattivano l'hover.
    let nav_auto: Rc<Cell<bool>> = Rc::new(Cell::new(false));
    // on_home = pagina home custom (topbar sempre aperta).
    let on_home: Rc<Cell<bool>> = Rc::new(Cell::new(false));
    // menu_open = tendina motori aperta (niente collapse, webview lunga).
    let menu_open: Rc<Cell<bool>> = Rc::new(Cell::new(false));

    // placeholder condivisi (i webview sono !Send, tutto sul main thread)
    let bar_rc: Rc<RefCell<Option<WebView>>> = Rc::new(RefCell::new(None));
    let content_rc: Rc<RefCell<Option<WebView>>> = Rc::new(RefCell::new(None));

    // Velo nativo (solo Windows): blur sotto la barra HTML.
    #[cfg(target_os = "windows")]
    let bcore = bar::BarCore {
        window: window.clone(),
        collapsed: collapsed.clone(),
        loading: loading.clone(),
        menu: menu_open.clone(),
        shared: Rc::new(bar::BarShared::new()),
    };

    // Stato condiviso tab (un Rc solo per il nuovo codice).
    let ctx = TabCtx {
        tabs: Rc::new(RefCell::new(Vec::new())),
        active: Rc::new(Cell::new(0)),
        next_id: Rc::new(Cell::new(1)),
        content_rc: content_rc.clone(),
        bar_rc: bar_rc.clone(),
        window: window.clone(),
        collapsed: collapsed.clone(),
        loading: loading.clone(),
        focused: focused.clone(),
        hover_armed: hover_armed.clone(),
        nav_auto: nav_auto.clone(),
        on_home: on_home.clone(),
        menu_open: menu_open.clone(),
        hides: hides.clone(),
        hide_path: hide_path.clone(),
        prefs_path: prefs_path.clone(),
        history: history.clone(),
        hist_path: hist_path.clone(),
        proxy: event_loop.create_proxy(),
        boot_signal: boot_signal.clone(),
        engine_tpl: engine_tpl.clone(),
        widgets: widget_prefs.clone(),
        home_order: Rc::new(RefCell::new(clean_order(prefs.home_order.clone()))),
        widget_size: Rc::new(RefCell::new(prefs.home_size.unwrap_or_default())),
        home_pos: Rc::new(RefCell::new(prefs.home_pos.unwrap_or_default())),
        home_texts: Rc::new(RefCell::new(prefs.home_texts.unwrap_or_default())),
        home_anchor: Rc::new(RefCell::new(prefs.home_anchor.unwrap_or_default())),
        #[cfg(target_os = "windows")]
        bcore: bcore.clone(),
    };

    // ---------- content: prima tab (con velo di boot) ----------
    {
        let meta = fresh_meta(&ctx);
        let id = meta.id;
        *meta.url.borrow_mut() = BOOT_URL.to_string();
        ctx.tabs.borrow_mut().push(TabSlot { meta, view: None });
        ctx.active.set(id);
        let view = create_tab_view(&ctx, id, BOOT_URL);
        *ctx.content_rc.borrow_mut() = Some(view);
    }

    let scale = window.scale_factor();
    let size = window.inner_size().to_logical::<f64>(scale);
    let w = size.width;

    // Contenuto fisso full-bleed; sopra: velo nativo + barra HTML.
    // I bounds del content NON cambiano mai (mini/estesa): la pagina resta ferma.
    // In mini la fascia opaca copre i top 10px come un header fisso.
    let bar_rect = Rect {
        position: LogicalPosition::new(0.0, 0.0).into(),
        size: LogicalSize::new(w, BAR_H).into(),
    };

    // ---------- velo nativo (solo Windows, sotto la barra HTML) ----------
    // Va creato PRIMA della WebView cosi` resta sotto (z-order).
    #[cfg(target_os = "windows")]
    {
        bar::create_overlay(&bcore).expect("veil overlay");
        // Boot: il velo resta nascosto fin allo swap dallo splash.
        bar::overlay_set_visible(&bcore, false);
    }

    // ---------- barra HTML (tutta la UI: pill, input, pulsanti) ----------
    // Su Windows e` figlia del velo (sta sopra per costruzione); altrove del main.
    {
        #[cfg(target_os = "windows")]
        let veil_parent = VeilParent(
            bcore
                .shared
                .overlay
                .get()
                .expect("veil creato prima della barra")
                .0 as isize,
        );
        let content_c = content_rc.clone();
        let win_c = window.clone();
        let max_c = maximized.clone();
        let bar_self = bar_rc.clone();
        let win_b = window.clone();
        let load_b = loading.clone();
        let hov_b = hovered.clone();
        let foc_b = focused.clone();
        let col_b = collapsed.clone();
        let nav_auto_b = nav_auto.clone();
        let home_b = on_home.clone();
        let menu_b = menu_open.clone();
        let tabs_b = ctx.clone();
        let prefs_b = prefs_path.clone();
        #[cfg(target_os = "windows")]
        let bcore_b = bcore.clone();
        let builder = WebViewBuilder::new()
            .with_html(BAR_HTML)
            // stesso protocollo dei content: serve i font self-hosted
            .with_custom_protocol("searchhome".into(), |_id, req| {
                searchhome_response(req)
            })
            .with_bounds(bar_rect)
            .with_transparent(true)
            .with_devtools(true)
            .with_ipc_handler(move |req: wry::http::Request<String>| {
                let body = req.body();
                let msg: Msg = match serde_json::from_str(body) {
                    Ok(m) => m,
                    Err(_) => return,
                };
                let expand_both = || {
                    if col_b.get() {
                        col_b.set(false);
                        apply_layout(&bar_self, &content_c, &win_b, false, load_b.get());
                        #[cfg(target_os = "windows")]
                        bar::bar_expand(&bcore_b);
                    }
                };
                // Collassa entrambi i layer, solo su cambio vero.
                let collapse_both = || {
                    if !col_b.get() {
                        col_b.set(true);
                        apply_layout(&bar_self, &content_c, &win_b, true, load_b.get());
                        #[cfg(target_os = "windows")]
                        bar::bar_collapse(&bcore_b);
                    }
                };
                match msg.cmd.as_str() {
                    // controlli finestra
                    "min" => {
                        win_c.set_minimized(true);
                    }
                    "maxtoggle" => {
                        let next = !max_c.get();
                        max_c.set(next);
                        win_c.set_maximized(next);
                    }
                    "close" => {
                        #[cfg(target_os = "windows")]
                        close_window(&win_c);
                    }
                    "drag" => {
                        #[cfg(target_os = "windows")]
                        start_drag(&win_c);
                    }
                    // fine drag vero: riapplica lo stato (heal anti-incastro)
                    "dragend" => {
                        let c = col_b.get();
                        apply_layout(&bar_self, &content_c, &win_b, c, load_b.get());
                        #[cfg(target_os = "windows")]
                        if c {
                            bar::bar_collapse(&bcore_b);
                        } else {
                            bar::bar_expand(&bcore_b);
                        }
                    }
                    // hover sulla striscia alta
                    "expand" => {
                        hov_b.set(true);
                        expand_both();
                    }
                    // mouse fuori barra (solo se non carica e non scrive)
                    "collapse" => {
                        hov_b.set(false);
                        if !load_b.get() && !foc_b.get() {
                            collapse_both();
                        }
                    }
                    // focus nel campo ricerca: resta aperta
                    "focusin" => {
                        foc_b.set(true);
                        expand_both();
                    }
                    "focusout" => {
                        foc_b.set(false);
                        if !hov_b.get() && !load_b.get() && !home_b.get() && !menu_b.get() {
                            collapse_both();
                        }
                    }
                    // motore cambiato nella tendina: memoria + prefs su disco.
                    "engine" => {
                        if let Some(tpl) = msg.value.as_deref() {
                            *tabs_b.engine_tpl.borrow_mut() = tpl.to_string();
                            let mut p: Prefs = load_json(&prefs_b);
                            p.engine = Some(tpl.to_string());
                            save_json(&prefs_b, &p);
                        }
                    }
                    // entra in edit mode home (solo se la tab attiva e` home)
                    "edithome" => {
                        let home = tabs_b
                            .tabs
                            .borrow()
                            .iter()
                            .find(|s| s.meta.id == tabs_b.active.get())
                            .map(|s| is_home_url(&s.meta.url.borrow()))
                            .unwrap_or(false);
                        if home {
                            if let Some(c) = content_c.borrow().as_ref() {
                                let _ = c.evaluate_script(
                                    "window.__sw_editHome&&window.__sw_editHome(true)",
                                );
                            }
                        }
                    }
                    // tendina motori: allunga webview E velo (con regione).
                    "menuopen" => {
                        menu_b.set(true);
                        if let Some(b) = bar_self.borrow().as_ref() {
                            let s = win_b.inner_size().to_logical::<f64>(win_b.scale_factor());
                            let _ = b.set_bounds(Rect {
                                position: LogicalPosition::new(0.0, 0.0).into(),
                                size: LogicalSize::new(s.width, BAR_MENU_H).into(),
                            });
                        }
                        #[cfg(target_os = "windows")]
                        bar::sync_position(&bcore_b);
                    }
                    "menuclose" => {
                        menu_b.set(false);
                        if let Some(b) = bar_self.borrow().as_ref() {
                            let s = win_b.inner_size().to_logical::<f64>(win_b.scale_factor());
                            let bh = if col_b.get() {
                                bar_mini_h(load_b.get())
                            } else {
                                BAR_H
                            };
                            let _ = b.set_bounds(Rect {
                                position: LogicalPosition::new(0.0, 0.0).into(),
                                size: LogicalSize::new(s.width, bh).into(),
                            });
                        }
                        #[cfg(target_os = "windows")]
                        bar::sync_position(&bcore_b);
                    }
                    // tabs vere: creazione differita al loop (mai nel dispatch IPC)
                    "newtab" => {
                        let _ = tabs_b.proxy.send_event(UserEvent::NewTab);
                    }
                    "switchtab" => {
                        if let Some(v) = msg.value.as_deref().and_then(|s| s.parse::<u64>().ok())
                        {
                            api_switch_tab(&tabs_b, v);
                        }
                    }
                    "closetab" => {
                        let id = msg
                            .value
                            .as_deref()
                            .and_then(|s| s.parse::<u64>().ok());
                        api_close_tab(&tabs_b, id);
                    }
                    // riordino tab da drag nella strip (stable, id ignoti in coda)
                    "taborder" => {
                        if let Some(raw) = msg.value.as_deref() {
                            let want: Vec<u64> =
                                raw.split(',').filter_map(|s| s.parse().ok()).collect();
                            tabs_b.tabs.borrow_mut().sort_by_key(|s| {
                                want.iter()
                                    .position(|&w| w == s.meta.id)
                                    .unwrap_or(usize::MAX)
                            });
                            push_tabs_ui(&tabs_b);
                        }
                    }
                    // ripristina elementi nascosti dell'host attivo + ricarica
                    "unhide" => {
                        let host = tabs_b
                            .tabs
                            .borrow()
                            .iter()
                            .find(|s| s.meta.id == tabs_b.active.get())
                            .map(|s| host_of(&s.meta.url.borrow()))
                            .unwrap_or_default();
                        if !host.is_empty() {
                            tabs_b.hides.borrow_mut().remove(&host);
                            save_json(&tabs_b.hide_path, &*tabs_b.hides.borrow());
                        }
                        if let Some(c) = content_c.borrow().as_ref() {
                            let _ = c.reload();
                        }
                    }
                    // navigazione (serve il contenuto)
                    _ => {
                        let content_opt = content_c.borrow();
                        let Some(c) = content_opt.as_ref() else { return };
                        match msg.cmd.as_str() {
                            "nav" => {
                                let raw = msg.value.unwrap_or_default();
                                nav_auto_b.set(true);
                                // Ricorda il motore per la ricerca dalla home.
                                if let Some(e) = msg.engine.as_deref() {
                                    *tabs_b.engine_tpl.borrow_mut() = e.to_string();
                                }
                                c.evaluate_script("window.__sw_pageOut&&window.__sw_pageOut()")
                                    .ok();
                                c.load_url(&normalize_input(&raw, msg.engine.as_deref())).ok();
                                // Via il focus dal campo: a fine load la barra
                                // puo` auto-collassare anche sotto hover.
                                if let Some(b) = bar_self.borrow().as_ref() {
                                    let _ = b.evaluate_script(
                                        "document.activeElement&&document.activeElement.blur()",
                                    );
                                }
                            }
                            "back" => {
                                nav_auto_b.set(false);
                                c.evaluate_script("window.__sw_pageOut&&window.__sw_pageOut()")
                                    .ok();
                                c.go_back().ok();
                            }
                            "fwd" => {
                                nav_auto_b.set(false);
                                c.evaluate_script("window.__sw_pageOut&&window.__sw_pageOut()")
                                    .ok();
                                c.go_forward().ok();
                            }
                            "reload" => {
                                nav_auto_b.set(true);
                                c.evaluate_script("window.__sw_pageOut&&window.__sw_pageOut()")
                                    .ok();
                                c.reload().ok();
                            }
                            "home" => {
                                nav_auto_b.set(true);
                                c.evaluate_script("window.__sw_pageOut&&window.__sw_pageOut()")
                                    .ok();
                                c.load_url(HOME_URL).ok();
                                if let Some(b) = bar_self.borrow().as_ref() {
                                    let _ = b.evaluate_script(
                                        "document.activeElement&&document.activeElement.blur()",
                                    );
                                }
                            }
                            "pick" => {
                                c.evaluate_script("window.__sw_pick()").ok();
                            }
                            "read" => {
                                c.evaluate_script("window.__sw_read()").ok();
                            }
                            _ => {}
                        }
                    }
                }
            });
        // Figlia del velo su Windows (sopra per costruzione), del main altrove.
        // I bounds sono 0,0-based: valgono per entrambi i padri.
        #[cfg(target_os = "windows")]
        let bar = builder
            .build_as_child(&veil_parent)
            .expect("bar webview");
        #[cfg(not(target_os = "windows"))]
        let bar = builder
            .build_as_child(window.as_ref())
            .expect("bar webview");
        *bar_rc.borrow_mut() = Some(bar);
        // lista tab iniziale nella UI
        push_tabs_ui(&ctx);
        // cronologia iniziale per i suggerimenti omnibox
        push_hist_ui(&ctx);
        // motore ricordato (vince sulle default della barra)
        if let Some(b) = bar_rc.borrow().as_ref() {
            let js = format!(
                "window.setEngine&&window.setEngine({})",
                serde_json::to_string(&*ctx.engine_tpl.borrow()).unwrap_or_default()
            );
            let _ = b.evaluate_script(&js);
        }
    }

/// Geometria cursore sul thread UI: (trigger expand, hovering).
/// Expand: fascia 30px + anticipo 40px sopra la finestra (solo se una
/// nostra finestra e` in primo piano: main o velo â€” cliccare la barra
/// attiva il popup, e non deve far perdere l'hover).
/// Sotto resta il bordo barra (mini 10). Hovering copre anche l'anticipo.
#[cfg(target_os = "windows")]
fn cursor_over_bar(
    win: &Window,
    overlay: Option<windows::Win32::Foundation::HWND>,
    collapsed: bool,
    loading: bool,
    x: i32,
    y: i32,
) -> (bool, bool) {
    use windows::Win32::{
        Foundation::{POINT, RECT},
        Graphics::Gdi::ClientToScreen,
        UI::WindowsAndMessaging::{GetClientRect, GetForegroundWindow},
    };
    unsafe {
        let main = hwnd_of(win);
        let mut cr = RECT::default();
        if GetClientRect(main, &mut cr).is_err() {
            return (false, false);
        }
        let mut org = POINT { x: 0, y: 0 };
        if !ClientToScreen(main, &mut org).as_bool() {
            return (false, false);
        }
        let scale = win.scale_factor();
        let w = (cr.right - cr.left) as f64;
        let bar_h = (if collapsed {
            bar_mini_h(loading)
        } else {
            BAR_H
        }) * scale;
        let margin = 40.0 * scale;
        let zone_below = bar_h.min(30.0 * scale);
        let lx = (x - org.x) as f64;
        let ly = (y - org.y) as f64;
        let fg = GetForegroundWindow();
        if lx < 0.0 || lx >= w || (fg != main && Some(fg) != overlay) {
            return (false, false);
        }
        let hovering = ly >= -margin && ly < bar_h;
        let in_zone = ly >= -margin && ly < zone_below;
        (in_zone, hovering)
    }
}

    let bar_r = bar_rc.clone();
    let content_r = content_rc.clone();
    let win_evt = window.clone();
    let col_evt = collapsed.clone();
    let hov_evt = hovered.clone();
    let foc_evt = focused.clone();
    let load_evt = loading.clone();
    let arm_evt = hover_armed.clone();
    let home_evt = on_home.clone();
    let menu_evt = menu_open.clone();
    let ctx_evt = ctx.clone();
    #[cfg(target_os = "windows")]
    let bcore_evt = bcore.clone();
    // Stato boot splash: CursorTick ignorati fin allo swap.
    let boot_loop = Rc::new(Cell::new(false));
    // Rettangoli boot (quadrato) -> target, pixel fisici. Lo splash_loop
    // pilota la finestra principale durante l'espansione.
    let splash_loop: Rc<RefCell<Option<Rc<Window>>>> =
        Rc::new(RefCell::new(Some(window.clone())));
    let s0_tick = Rc::new(Cell::new((splash_pos, splash_size)));
    let s1 = (tgt_pos, tgt_size);
    let main_id = window.id();
    // Animazione boot: aspetta il contenuto (max 6s) + minimo 350ms di
    // quadrato, poi 31 tick di espansione e dissolvenza blur. Thread dedicato.
    {
        let proxy = event_loop.create_proxy();
        let ready = boot_signal.clone();
        std::thread::Builder::new()
            .name("splash-anim".into())
            .spawn(move || {
                let t0 = Instant::now();
                while !ready.load(Ordering::Acquire)
                    && t0.elapsed() < Duration::from_secs(6)
                {
                    std::thread::sleep(Duration::from_millis(50));
                }
                if t0.elapsed() < Duration::from_millis(350) {
                    std::thread::sleep(Duration::from_millis(350) - t0.elapsed());
                }
                for i in 0..=48u32 {
                    let _ = proxy.send_event(UserEvent::SplashTick(i));
                    std::thread::sleep(Duration::from_millis(12));
                }
                let _ = proxy.send_event(UserEvent::SplashDone);
            })
            .expect("splash thread");
    }
    // Hover nativo (ground truth): il thread riporta la posizione cursore
    // ogni 50ms, Rust deriva zona/barra e applica expand/collapse UNA volta
    // per transizione. Niente flag JS: niente eventi fantasma, niente thrash.
    #[cfg(target_os = "windows")]
    {
        use windows::Win32::{Foundation::POINT, UI::WindowsAndMessaging::GetCursorPos};
        let proxy = event_loop.create_proxy();
        std::thread::Builder::new()
            .name("hover-poll".into())
            .spawn(move || unsafe {
                loop {
                    std::thread::sleep(std::time::Duration::from_millis(50));
                    let mut pt = POINT::default();
                    if GetCursorPos(&mut pt).is_err() {
                        continue;
                    }
                    let _ = proxy.send_event(UserEvent::CursorTick { x: pt.x, y: pt.y });
                }
            })
            .expect("hover thread");
    }
    event_loop.run(move |event, _, control_flow| {
        *control_flow = ControlFlow::Wait;
        match event {
            Event::WindowEvent {
                event: WindowEvent::CloseRequested,
                window_id,
                ..
            } => {
                // Lo splash non puo` chiudere l'app (Alt+F4 durante il boot).
                if window_id == main_id {
                    *control_flow = ControlFlow::Exit;
                }
            }
            #[cfg(target_os = "windows")]
            Event::WindowEvent {
                event: WindowEvent::Moved(_),
                window_id,
                ..
            } => {
                if window_id != main_id {
                    return;
                }
                // Il velo segue la finestra padre.
                bar::sync_position(&bcore_evt);
            }
            Event::WindowEvent {
                event: WindowEvent::Resized(size),
                window_id,
                ..
            } => {
                if window_id != main_id {
                    return;
                }
                // Pagina fissa full-bleed in entrambi gli stati.
                let lf: tao::dpi::LogicalSize<f64> =
                    size.to_logical::<f64>(win_evt.scale_factor());
                let w = lf.width;
                let h = lf.height;
                let collapsed_now = col_evt.get();
                let (cy, ch) = (0.0, h.max(100.0));
                if let Some(b) = bar_r.borrow().as_ref() {
                    let bh = if collapsed_now {
                        bar_mini_h(load_evt.get())
                    } else {
                        BAR_H
                    };
                    let _ = b.set_bounds(Rect {
                        position: LogicalPosition::new(0.0, 0.0).into(),
                        size: LogicalSize::new(w, bh).into(),
                    });
                    // La tendina non sopravvive al resize.
                    let _ = b.evaluate_script("window.closeEngineMenu&&window.closeEngineMenu()");
                }
                if let Some(c) = content_r.borrow().as_ref() {
                    let _ = c.set_bounds(Rect {
                        position: LogicalPosition::new(0.0, cy).into(),
                        size: LogicalSize::new(w, ch).into(),
                    });
                }
                #[cfg(target_os = "windows")]
                bar::sync_position(&bcore_evt);
            }
            Event::UserEvent(UserEvent::NewTab) => {
                api_new_tab(&ctx_evt);
            }
            // Boot: espansione animata; contenuto e barra seguono.
            // Al primo passo client esatto + il velo di boot si dissolve.
            Event::UserEvent(UserEvent::SplashTick(i)) => {
                if i == 0 {
                    // Client esatto qui (decorazioni settle): 220x220 veri.
                    #[cfg(target_os = "windows")]
                    unsafe {
                        use windows::Win32::{Foundation::*, UI::WindowsAndMessaging::*};
                        let hwnd = hwnd_of(&win_evt);
                        let scale = win_evt.scale_factor();
                        let side = (220.0 * scale) as i32;
                        let style = GetWindowLongPtrW(hwnd, GWL_STYLE) as u32;
                        let ex = GetWindowLongPtrW(hwnd, GWL_EXSTYLE) as u32;
                        let mut rc = RECT {
                            left: 0,
                            top: 0,
                            right: side,
                            bottom: side,
                        };
                        let _ = AdjustWindowRectEx(
                            &mut rc,
                            WINDOW_STYLE(style),
                            false,
                            WINDOW_EX_STYLE(ex),
                        );
                        let mut wr = RECT::default();
                        let _ = GetWindowRect(hwnd, &mut wr);
                        let _ = SetWindowPos(
                            hwnd,
                            None,
                            wr.left,
                            wr.top,
                            rc.right - rc.left,
                            rc.bottom - rc.top,
                            SWP_NOZORDER | SWP_NOACTIVATE,
                        );
                        s0_tick.set((
                            tao::dpi::PhysicalPosition::new(wr.left, wr.top),
                            {
                                let mut cr = RECT::default();
                                let _ = GetClientRect(hwnd, &mut cr);
                                tao::dpi::PhysicalSize::new(
                                    (cr.right - cr.left).max(1) as u32,
                                    (cr.bottom - cr.top).max(1) as u32,
                                )
                            },
                        ));
                    }
                    // Il velo in-pagina si dissolve in blur all'inizio.
                    if let Some(cv) = content_r.borrow().as_ref() {
                        let _ = cv.evaluate_script("window.__sw_bootOff&&window.__sw_bootOff()");
                    }
                }
                if let Some(s) = splash_loop.borrow().as_ref() {
                    // Ease-in-out: partenza e arrivo morbidi (~0.6s).
                    let steps = 48.0;
                    let t = ((i.min(48)) as f32) / steps;
                    let e = if t < 0.5 {
                        4.0 * t * t * t
                    } else {
                        1.0 - (-2.0 * t + 2.0).powi(3) / 2.0
                    };
                    let lerp = |a: i32, b: i32| (a as f32 + (b as f32 - a as f32) * e) as i32;
                    let lerp_u = |a: u32, b: u32| {
                        (a as f32 + (b as f32 - a as f32) * e).max(1.0) as u32
                    };
                    let (p0, z0) = s0_tick.get();
                    s.set_outer_position(tao::dpi::PhysicalPosition::new(
                        lerp(p0.x, s1.0.x),
                        lerp(p0.y, s1.0.y),
                    ));
                    s.set_inner_size(tao::dpi::PhysicalSize::new(
                        lerp_u(z0.width, s1.1.width),
                        lerp_u(z0.height, s1.1.height),
                    ));
                    // I WebView seguono la finestra a ogni passo.
                    apply_layout(&bar_r, &content_r, &win_evt, col_evt.get(), load_evt.get());
                    #[cfg(target_os = "windows")]
                    bar::sync_position(&bcore_evt);
                }
            }
            Event::UserEvent(UserEvent::SplashDone) => {
                if boot_loop.get() {
                    return;
                }
                boot_loop.set(true);
                // Espansione finita: geometria finale, velo, sfondo e widget.
                let c = col_evt.get();
                apply_layout(&bar_r, &content_r, &win_evt, c, load_evt.get());
                if let Some(cv) = content_r.borrow().as_ref() {
                    let _ = cv.evaluate_script("window.__sw_bgReveal&&window.__sw_bgReveal()");
                    let _ = cv.evaluate_script("window.__sw_widgetsIn&&window.__sw_widgetsIn()");
                }
                #[cfg(target_os = "windows")]
                {
                    bar::overlay_set_visible(&bcore_evt, true);
                    bar::sync_position(&bcore_evt);
                }
            }
            Event::UserEvent(UserEvent::CursorTick { x, y }) => {
                // Prima dello swap niente hover: main e velo sono nascosti.
                if !boot_loop.get() {
                    return;
                }
                // Ground truth (20Hz): hov deriva dalla posizione reale.
                // Expand in zona (una volta), collapse solo se fuori hover,
                // non in scrittura e non in caricamento. Mai thrash.
                #[cfg(target_os = "windows")]
                {
                    let _ = (x, y);
                    let ov = bcore_evt.shared.overlay.get();
                    let (in_zone, hovering) = cursor_over_bar(
                        &win_evt,
                        ov,
                        col_evt.get(),
                        load_evt.get(),
                        x,
                        y,
                    );
                    hov_evt.set(hovering);
                    // Fuori zona si riarma: il prossimo ingresso riespande.
                    if !in_zone {
                        arm_evt.set(true);
                    }
                    if col_evt.get() {
                        if in_zone && arm_evt.get() {
                            col_evt.set(false);
                            apply_layout(&bar_r, &content_r, &win_evt, false, load_evt.get());
                            bar::bar_expand(&bcore_evt);
                        }
                    } else if !hovering
                        && !foc_evt.get()
                        && !load_evt.get()
                        && !home_evt.get()
                        && !menu_evt.get()
                    {
                        col_evt.set(true);
                        apply_layout(&bar_r, &content_r, &win_evt, true, load_evt.get());
                        bar::bar_collapse(&bcore_evt);
                    }
                }
            }
            Event::WindowEvent {
                event: WindowEvent::Focused(true),
                window_id,
                ..
            } => {
                if window_id != main_id {
                    return;
                }
                // Heal: al refocus riapplica lo stato corrente (bounds HTML,
                // vetro nativo e velo in-pagina si risincronizzano da soli).
                let c = col_evt.get();
                apply_layout(&bar_r, &content_r, &win_evt, c, load_evt.get());
                #[cfg(target_os = "windows")]
                if c {
                    bar::bar_collapse(&bcore_evt);
                } else {
                    bar::bar_expand(&bcore_evt);
                }
            }
            _ => {}
        }
    });
}