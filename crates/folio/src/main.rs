// Prevents additional console window on Windows in release, DO NOT REMOVE!!
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod probes;

use std::sync::Arc;

use app_ui::AppRoot;
use gpui_kit::base::v_flex;
use gpui_kit::component::label::Label;
use gpui_kit::*;

struct Hello;

impl Render for Hello {
  fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
    v_flex()
      .size_full()
      .items_center()
      .justify_center()
      .gap_2()
      .child(Label::new("Folio · probe hello"))
      .child(
        div()
          .text_sm()
          .child("gpui-kit 0.11.0 基线可用, 窗口创建成功"),
      )
  }
}

/// Application entry point.
///
/// `FOLIO_PROBE` picks a probe view instead of the app:
///
/// - unset -> normal main window (default);
/// - `hello` / `table` / `ime` / `duckdb` -> one of the views in [`probes`].
///
/// The probes stay so the baseline can be re-run at every later stage (e.g. after a
/// `gpui-kit` upgrade, against the §11.2 performance and IME conclusions); `mode` is logged on
/// every start so a captured log says which view produced it.
fn main() {
  env_logger::init();

  let mode: Option<Arc<str>> = std::env::var("FOLIO_PROBE").ok().map(|v| v.into());
  log::info!("mode = {:?}", mode.as_deref().unwrap_or("app"));

  gpui_kit::application()
    // Use `AllAssets` rather than the default `Assets`: the latter embeds only the 106 default
    // component icons, while `database` / `table` / `sun-moon` live in the full Lucide set.
    .with_assets(gpui_kit::assets::AllAssets)
    .run(move |cx| {
      // Must run before any window opens: `init` registers the Root and global state.
      app_ui::init(cx);
      // Installers staged by an earlier run are debris once this launch starts.
      app_service::update::clean_staging_dir();

      let mode = mode.clone();
      let main_window = mode.is_none();
      let bounds = WindowBounds::Windowed(Bounds::centered(None, size(px(1200.), px(820.)), cx));
      // The main shell draws its own title bar (design v3), so the window must be created with
      // `TitleBar::window_options`: transparent caption + `app_owns_titlebar_drag`, or the
      // platform caption and the in-app bar would both show. The P0 views keep the native bar.
      let window_options = if mode.is_none() {
        let mut options = gpui_kit::component::TitleBar::window_options();
        // Keep the OS-level title (taskbar / window menu) even though the caption is drawn in-app.
        if let Some(titlebar) = options.titlebar.as_mut() {
          titlebar.title = Some("Folio".into());
        }
        options.window_bounds = Some(bounds);
        options
      } else {
        WindowOptions {
          titlebar: Some(TitlebarOptions {
            title: Some("Folio".into()),
            ..Default::default()
          }),
          window_bounds: Some(bounds),
          ..Default::default()
        }
      };
      // `open_window` hands back a task now: run it to completion and log a failure, which is
      // all the old `.expect` could do here - there is no App handle to panic into a dialog.
      gpui_kit::open_window(window_options, cx, move |window, cx| {
        match mode.as_deref() {
          // Unset -> the P1 main window.
          None => {
            let root = cx.new(|cx| AppRoot::new(window, cx));
            // Accept a path at startup (P4 file associations use the same route).
            if let Ok(path) = std::env::var("FOLIO_OPEN") {
              let is_folder = std::path::Path::new(&path).is_dir();
              let lower = path.to_lowercase();
              root.update(cx, |root, cx| {
                if is_folder {
                  root.open_folder(path, cx);
                } else if lower.ends_with(".duckdb") {
                  root.open_duckdb(path, cx);
                } else {
                  root.open_file(path, cx);
                }
              });
            }
            cx.new(|_| Shell::new(AnyView::from(root)))
          }
          Some("table") => {
            let rows: usize = std::env::var("FOLIO_PROBE_ROWS")
              .ok()
              .and_then(|v| v.parse().ok())
              .unwrap_or(100_000);
            let view = cx.new(|cx| probes::big_table::BigTable::new(rows, window, cx));
            cx.new(|_| Shell::new(AnyView::from(view)))
          }
          Some("duckdb") => {
            let view = cx.new(probes::duck_probe::DuckProbe::new);
            cx.new(|_| Shell::new(AnyView::from(view)))
          }
          Some("ime") => {
            let view = cx.new(|cx| probes::ime_probe::ImeProbe::new(window, cx));
            cx.new(|_| Shell::new(AnyView::from(view)))
          }
          _ => {
            let view = cx.new(|_| Hello);
            cx.new(|_| Shell::new(AnyView::from(view)))
          }
        }
      })
      .detach_and_log_err(cx);

      // The custom shell already paints its own edges; Windows' accent frame would add a
      // 1px blue line on the left / right / bottom, so collapse the non-client area.
      #[cfg(target_os = "windows")]
      if main_window {
        install_borderless_frame();
      }
    });
}

/// Remove the DWM accent frame around the main window.
///
/// GPUI collapses only the **top** of the non-client area (`WM_NCCALCSIZE`), leaving the
/// left / right / bottom sizing frame visible; on Windows 10 DWM paints it with the system
/// accent colour, which reads as a stray blue border. Subclass the window procedure and set
/// `rgrc[0]` to the full window rect after GPUI's handler, so the frame becomes client area
/// while GPUI's own hit-testing still provides edge resizing. `DWMWA_BORDER_COLOR` is also
/// cleared for Windows 11, where the frame exists but can be told not to draw.
#[cfg(target_os = "windows")]
fn install_borderless_frame() {
  use std::sync::atomic::{AtomicIsize, Ordering};

  use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, RECT, TRUE, WPARAM};
  use windows_sys::Win32::Graphics::Dwm::{DWMWA_BORDER_COLOR, DwmSetWindowAttribute};
  use windows_sys::Win32::UI::HiDpi::{GetDpiForWindow, GetSystemMetricsForDpi};
  use windows_sys::Win32::UI::WindowsAndMessaging::{
    CallWindowProcW, DefWindowProcW, EnumWindows, GWLP_WNDPROC, GetWindowRect, GetWindowTextW,
    GetWindowThreadProcessId, HTBOTTOM, HTBOTTOMLEFT, HTBOTTOMRIGHT, HTLEFT, HTRIGHT, HTTOP,
    HTTOPLEFT, HTTOPRIGHT, IsWindowVisible, IsZoomed, NCCALCSIZE_PARAMS, SM_CXPADDEDBORDER,
    SM_CXSIZEFRAME, SM_CYSIZEFRAME, SWP_FRAMECHANGED, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE,
    SWP_NOZORDER, SetWindowLongPtrW, SetWindowPos, WM_NCCALCSIZE, WM_NCHITTEST, WM_NCLBUTTONDOWN,
    WNDPROC,
  };

  static PREVIOUS_WNDPROC: AtomicIsize = AtomicIsize::new(0);
  /// `DWMWA_COLOR_NONE` from `dwmapi.h`: DWM draws no border.
  const DWMWA_COLOR_NONE: u32 = 0xFFFF_FFFE;
  const TITLE: &str = "Folio";

  unsafe extern "system" fn borderless_wndproc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
  ) -> LRESULT {
    let previous: WNDPROC =
      // SAFETY: the stored value is the pointer-sized `WNDPROC` returned by `SetWindowLongPtrW`.
      unsafe { std::mem::transmute(PREVIOUS_WNDPROC.load(Ordering::Relaxed)) };

    if msg == WM_NCHITTEST {
      // GPUI only hit-tests the top edge (the OS used to provide the other sides). With the
      // frame collapsed we must return the sizing codes for left / right / bottom ourselves,
      // otherwise the window cannot be resized from those edges. Decide before chaining:
      // GPUI answers handled messages with 0, which would swallow the sizing code.
      if unsafe { IsZoomed(hwnd) } == 0 {
        let x = (lparam & 0xFFFF) as u16 as i16 as i32;
        let y = ((lparam >> 16) & 0xFFFF) as u16 as i16 as i32;
        let mut rect = RECT::default();
        // SAFETY: window handle is live for the duration of the message.
        unsafe { GetWindowRect(hwnd, &mut rect) };
        let width = rect.right - rect.left;
        let height = rect.bottom - rect.top;
        let cx = x - rect.left;
        let cy = y - rect.top;
        let dpi = unsafe { GetDpiForWindow(hwnd) };
        // Sum the metric **values**, not the indices.
        let border = unsafe {
          GetSystemMetricsForDpi(SM_CXSIZEFRAME, dpi)
            + GetSystemMetricsForDpi(SM_CXPADDEDBORDER, dpi)
        };
        // The notification bell sits in the bottom-right corner; keep it clickable.
        let over_bell = cx >= width - 48 && cy >= height - 28;
        if !over_bell && border > 0 {
          let left = cx < border;
          let right = cx >= width - border;
          let bottom = cy >= height - border;
          if bottom && left {
            return HTBOTTOMLEFT as isize;
          }
          if bottom && right {
            return HTBOTTOMRIGHT as isize;
          }
          if bottom {
            return HTBOTTOM as isize;
          }
          if left {
            return HTLEFT as isize;
          }
          if right {
            return HTRIGHT as isize;
          }
        }
      }
      // SAFETY: `previous` is the window procedure GPUI installed before this subclass.
      return unsafe { CallWindowProcW(previous, hwnd, msg, wparam, lparam) };
    }

    // GPUI swallows non-client presses for its title-bar controls, which also swallows the
    // sizing loop Windows would start for an edge hit. Hand sizing hits to `DefWindowProc`
    // directly: `WS_THICKFRAME` is still set, only the frame is collapsed by `WM_NCCALCSIZE`.
    if msg == WM_NCLBUTTONDOWN {
      let hit = wparam as u32;
      if matches!(
        hit,
        HTLEFT | HTRIGHT | HTTOP | HTTOPLEFT | HTTOPRIGHT | HTBOTTOM | HTBOTTOMLEFT | HTBOTTOMRIGHT
      ) {
        // SAFETY: forwarding a live window message to the default procedure.
        return unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) };
      }
    }

    // Borderless hook. With `wparam != 0`, `rgrc[0]` on entry is the **proposed new window
    // rect**; the client area must equal it, minus the frame when maximized (Windows inflates a
    // maximized window past the monitor by the frame thickness).
    //
    // Read `rgrc[0]` before chaining: GPUI's procedure rewrites it, and `GetWindowRect` still
    // returns the rect from *before* the resize. Using that old rect made a maximized window
    // keep its previous client size (and restoring pushed the maximized rect into the restored
    // window), so the shell never filled the screen.
    if msg == WM_NCCALCSIZE && wparam != 0 {
      // SAFETY: for `WM_NCCALCSIZE` with wparam != 0, lparam is an `NCCALCSIZE_PARAMS`.
      let params = unsafe { &mut *(lparam as *mut NCCALCSIZE_PARAMS) };
      let proposed = params.rgrc[0];
      // SAFETY: `previous` is the window procedure GPUI installed before this subclass.
      let result = unsafe { CallWindowProcW(previous, hwnd, msg, wparam, lparam) };

      let mut rect = proposed;
      if unsafe { IsZoomed(hwnd) } != 0 {
        let dpi = unsafe { GetDpiForWindow(hwnd) };
        // Sum the metric **values**, not the indices.
        let cx = unsafe {
          GetSystemMetricsForDpi(SM_CXSIZEFRAME, dpi)
            + GetSystemMetricsForDpi(SM_CXPADDEDBORDER, dpi)
        };
        let cy = unsafe {
          GetSystemMetricsForDpi(SM_CYSIZEFRAME, dpi)
            + GetSystemMetricsForDpi(SM_CXPADDEDBORDER, dpi)
        };
        rect.left += cx;
        rect.top += cy;
        rect.right -= cx;
        rect.bottom -= cy;
      }
      params.rgrc[0] = rect;
      return result;
    }

    // SAFETY: `previous` is the window procedure GPUI installed before this subclass.
    unsafe { CallWindowProcW(previous, hwnd, msg, wparam, lparam) }
  }

  struct Search {
    pid: u32,
    hwnd: Option<HWND>,
  }

  unsafe extern "system" fn find_main_window(
    hwnd: HWND,
    lparam: LPARAM,
  ) -> windows_sys::core::BOOL {
    // SAFETY: `lparam` is the `&mut Search` passed by `EnumWindows` below; it outlives the call.
    let search = unsafe { &mut *(lparam as *mut Search) };
    let mut pid = 0u32;
    unsafe { GetWindowThreadProcessId(hwnd, &mut pid) };
    if pid != search.pid || unsafe { IsWindowVisible(hwnd) } == 0 {
      return TRUE;
    }
    let mut buffer = [0u16; 128];
    let len = unsafe { GetWindowTextW(hwnd, buffer.as_mut_ptr(), buffer.len() as i32) };
    if len > 0 && String::from_utf16_lossy(&buffer[..len as usize]) == TITLE {
      search.hwnd = Some(hwnd);
      return 0; // stop enumerating
    }
    TRUE
  }

  // The title is set during window creation but can land a frame later; retry briefly.
  std::thread::spawn(|| {
    for _ in 0..40 {
      let mut search = Search {
        pid: std::process::id(),
        hwnd: None,
      };
      // SAFETY: the callback only touches `search`, which outlives this call.
      unsafe { EnumWindows(Some(find_main_window), &mut search as *mut _ as LPARAM) };
      if let Some(hwnd) = search.hwnd {
        let proc: WNDPROC = Some(borderless_wndproc);
        let raw_proc = proc.map_or(0, |proc| proc as *const () as isize);
        let previous = unsafe { SetWindowLongPtrW(hwnd, GWLP_WNDPROC, raw_proc) };
        if previous != 0 {
          PREVIOUS_WNDPROC.store(previous, Ordering::Relaxed);
          // Re-evaluate the non-client area with the new procedure.
          unsafe {
            SetWindowPos(
              hwnd,
              std::ptr::null_mut(),
              0,
              0,
              0,
              0,
              SWP_FRAMECHANGED | SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE,
            );
          }
        } else {
          log::warn!("SetWindowLongPtrW(GWLP_WNDPROC) 失败, 保留系统边框");
        }

        let color = DWMWA_COLOR_NONE;
        // SAFETY: `hwnd` belongs to a live top-level window of this process.
        unsafe {
          DwmSetWindowAttribute(
            hwnd,
            DWMWA_BORDER_COLOR as u32,
            &color as *const _ as *const _,
            std::mem::size_of::<u32>() as u32,
          );
        }
        return;
      }
      std::thread::sleep(std::time::Duration::from_millis(50));
    }
    log::warn!("未找到主窗口, 跳过无边框处理");
  });
}

/// Unify the main views of every version into one type, working around `open_window` requiring a single `Entity<V>` type.
struct Shell {
  inner: AnyView,
}

impl Shell {
  fn new(view: AnyView) -> Self {
    Self { inner: view }
  }
}

impl Render for Shell {
  fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
    div().size_full().child(self.inner.clone())
  }
}
