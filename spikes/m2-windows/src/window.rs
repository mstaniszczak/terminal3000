//! Window classes, windows and menus with their `Drop`s, monitors, and the check
//! whether another window lies over ours. None of this activates anything.

use std::cell::RefCell;
use std::collections::BTreeMap;

use windows::Win32::Foundation::{HINSTANCE, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Dwm::{
    DWMWA_CLOAKED, DWMWA_EXTENDED_FRAME_BOUNDS, DwmGetWindowAttribute,
};
use windows::Win32::Graphics::Gdi::{
    BeginPaint, ClientToScreen, EndPaint, EnumDisplayMonitors, GetMonitorInfoW, HDC, HMONITOR,
    MONITORINFO, PAINTSTRUCT,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::HiDpi::{
    AdjustWindowRectExForDpi, GetDpiForMonitor, GetDpiForWindow, MDT_EFFECTIVE_DPI,
};
use windows::Win32::UI::WindowsAndMessaging::{
    AppendMenuW, CreateMenu, CreatePopupMenu, CreateWindowExW, DefWindowProcW, DestroyMenu,
    DestroyWindow, DispatchMessageW, GW_HWNDPREV, GWL_EXSTYLE, GetClassNameW, GetClientRect,
    GetWindow, GetWindowLongPtrW, GetWindowRect, HMENU, HWND_TOPMOST, IDC_ARROW, IsIconic,
    IsWindowVisible, LoadCursorW, MA_NOACTIVATE, MF_POPUP, MF_STRING, MSG, PM_REMOVE, PeekMessageW,
    RegisterClassExW, SW_SHOWNOACTIVATE, SWP_NOACTIVATE, SetMenu, SetWindowPos, ShowWindow,
    TranslateMessage, WINDOW_EX_STYLE, WINDOW_STYLE, WM_CLOSE, WM_ERASEBKGND, WM_MOUSEACTIVATE,
    WM_PAINT, WNDCLASSEXW, WNDPROC, WS_EX_APPWINDOW, WS_EX_LAYERED, WS_EX_NOACTIVATE,
    WS_EX_TOPMOST, WS_EX_TRANSPARENT, WS_OVERLAPPEDWINDOW,
};
use windows::core::{BOOL, Error, HSTRING, PCWSTR};

pub const MEASURE_CLASS: &str = "t3k-m2-windows-measure";

/// Top-level entries of the menu bar, as many as the M2 design is likely to
/// have; their total width decides when the bar wraps.
pub const MENU_TITLES: [&str; 7] = [
    "&File", "&Tab", "&Pane", "&Edit", "&View", "&Window", "&Help",
];

pub fn register_class(name: &str, procedure: WNDPROC) -> Result<(HSTRING, HINSTANCE), String> {
    let name = HSTRING::from(name);
    let failed = |e: Error| format!("registering the window class failed: {e}");
    // SAFETY: the class name is NUL-terminated and copied by the call, the
    // procedure has the required signature and the struct is initialised.
    unsafe {
        let instance = HINSTANCE::from(GetModuleHandleW(None).map_err(failed)?);
        let class = WNDCLASSEXW {
            cbSize: size_of::<WNDCLASSEXW>() as u32,
            lpfnWndProc: procedure,
            hInstance: instance,
            hCursor: LoadCursorW(None, IDC_ARROW).map_err(failed)?,
            lpszClassName: PCWSTR(name.as_ptr()),
            ..Default::default()
        };
        if RegisterClassExW(&class) == 0 {
            return Err(failed(Error::from_thread()));
        }
        Ok((name, instance))
    }
}

/// A window of this thread, destroyed when dropped.
pub struct Window(pub HWND);

impl Window {
    pub fn create(
        class: &(HSTRING, HINSTANCE),
        title: &str,
        ex_style: WINDOW_EX_STYLE,
        style: WINDOW_STYLE,
        origin: (i32, i32),
        parent: Option<HWND>,
    ) -> Result<Self, String> {
        // SAFETY: the class is registered and the strings live for the call.
        let hwnd = unsafe {
            CreateWindowExW(
                ex_style,
                &class.0,
                &HSTRING::from(title),
                style,
                origin.0,
                origin.1,
                200,
                200,
                parent,
                None,
                Some(class.1),
                None,
            )
        }
        .map_err(|e| format!("creating a window failed: {e}"))?;
        Ok(Self(hwnd))
    }

    pub fn dpi(&self) -> u32 {
        // SAFETY: a query on our own window.
        unsafe { GetDpiForWindow(self.0) }
    }
}

impl Drop for Window {
    fn drop(&mut self) {
        // SAFETY: our own window; destroying a destroyed one only fails.
        let _ = unsafe { DestroyWindow(self.0) };
    }
}

/// Styles of the measurement windows: above the others, so that nothing hides
/// them, and never activated.
pub const MEASURE_EX_STYLE: WINDOW_EX_STYLE =
    WINDOW_EX_STYLE(WS_EX_APPWINDOW.0 | WS_EX_NOACTIVATE.0 | WS_EX_TOPMOST.0);

/// A menu nothing else owns yet; dropping it destroys it. Attaching it to a
/// window or to another menu hands the ownership over.
pub struct Menu(HMENU);

fn menu_failed(error: Error) -> String {
    format!("building the menu failed: {error}")
}

impl Menu {
    pub fn popup() -> Result<Self, String> {
        // SAFETY: creating an empty menu has no preconditions.
        unsafe { CreatePopupMenu() }.map(Self).map_err(menu_failed)
    }

    fn empty_bar() -> Result<Self, String> {
        // SAFETY: as in `popup`.
        unsafe { CreateMenu() }.map(Self).map_err(menu_failed)
    }

    /// A bar with the given titles, each opening an empty popup.
    pub fn bar() -> Result<Self, String> {
        let bar = Self::empty_bar()?;
        for title in MENU_TITLES {
            bar.submenu(title, Self::popup()?)?;
        }
        Ok(bar)
    }

    pub fn empty() -> Result<Self, String> {
        Self::empty_bar()
    }

    pub fn item(&self, id: u16, text: &str) -> Result<(), String> {
        // SAFETY: our own menu; the string is copied by the call.
        unsafe { AppendMenuW(self.0, MF_STRING, usize::from(id), &HSTRING::from(text)) }
            .map_err(menu_failed)
    }

    pub fn submenu(&self, title: &str, popup: Menu) -> Result<(), String> {
        // SAFETY: as in `item`; the popup belongs to this menu once appended.
        unsafe { AppendMenuW(self.0, MF_POPUP, popup.0.0 as usize, &HSTRING::from(title)) }
            .map_err(menu_failed)?;
        std::mem::forget(popup);
        Ok(())
    }

    pub fn handle(&self) -> HMENU {
        self.0
    }

    /// Hands the menu to the window, which destroys it with itself.
    pub fn attach(self, hwnd: HWND) -> Result<HMENU, String> {
        let handle = self.0;
        // SAFETY: our own window and our own menu.
        unsafe { SetMenu(hwnd, Some(handle)) }.map_err(|e| format!("SetMenu failed: {e}"))?;
        std::mem::forget(self);
        Ok(handle)
    }
}

impl Drop for Menu {
    fn drop(&mut self) {
        // SAFETY: the menu is ours and nothing else holds it.
        let _ = unsafe { DestroyMenu(self.0) };
    }
}

pub struct Monitor {
    pub rect: RECT,
    pub work: RECT,
    pub dpi: u32,
    pub primary: bool,
}

extern "system" fn collect_monitor(monitor: HMONITOR, _: HDC, _: *mut RECT, data: LPARAM) -> BOOL {
    // SAFETY: `data` is the pointer to the vector in `monitors`, which outlives
    // the enumeration.
    let Some(list) = (unsafe { (data.0 as *mut Vec<HMONITOR>).as_mut() }) else {
        return BOOL(0);
    };
    list.push(monitor);
    BOOL(1)
}

/// The monitors, the primary one first.
pub fn monitors() -> Result<Vec<Monitor>, String> {
    let mut handles: Vec<HMONITOR> = Vec::new();
    // SAFETY: the callback only uses the pointer during this call.
    let listed = unsafe {
        EnumDisplayMonitors(
            None,
            None,
            Some(collect_monitor),
            LPARAM((&raw mut handles) as isize),
        )
    };
    if !listed.as_bool() {
        return Err("EnumDisplayMonitors failed".to_owned());
    }
    let mut monitors = Vec::new();
    for handle in handles {
        let mut info = MONITORINFO {
            cbSize: size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        let (mut x, mut y) = (0, 0);
        // SAFETY: live out pointers and a handle just enumerated.
        unsafe {
            if !GetMonitorInfoW(handle, &mut info).as_bool() {
                return Err("GetMonitorInfoW failed".to_owned());
            }
            GetDpiForMonitor(handle, MDT_EFFECTIVE_DPI, &mut x, &mut y)
                .map_err(|e| format!("GetDpiForMonitor failed: {e}"))?;
        }
        monitors.push(Monitor {
            rect: info.rcMonitor,
            work: info.rcWork,
            dpi: x,
            // MONITORINFOF_PRIMARY
            primary: info.dwFlags & 1 != 0,
        });
    }
    monitors.sort_by_key(|m| !m.primary);
    Ok(monitors)
}

pub fn scaled(value: u32, dpi: u32) -> u32 {
    (value * dpi + 48) / 96
}

/// The outer size `AdjustWindowRectExForDpi` gives for a client size.
pub fn outer_size(
    client: (u32, u32),
    style: WINDOW_STYLE,
    ex_style: WINDOW_EX_STYLE,
    menu: bool,
    dpi: u32,
) -> Result<(i32, i32), String> {
    let mut rect = RECT {
        left: 0,
        top: 0,
        right: i32::try_from(client.0).unwrap_or(i32::MAX),
        bottom: i32::try_from(client.1).unwrap_or(i32::MAX),
    };
    // SAFETY: `rect` is a live local.
    unsafe { AdjustWindowRectExForDpi(&mut rect, style, menu, ex_style, dpi) }
        .map_err(|e| format!("AdjustWindowRectExForDpi failed: {e}"))?;
    Ok((rect.right - rect.left, rect.bottom - rect.top))
}

pub fn client_size(hwnd: HWND) -> Result<(u32, u32), String> {
    let mut rect = RECT::default();
    // SAFETY: `rect` is a live local.
    unsafe { GetClientRect(hwnd, &mut rect) }.map_err(|e| format!("GetClientRect failed: {e}"))?;
    Ok((
        (rect.right - rect.left).max(0) as u32,
        (rect.bottom - rect.top).max(0) as u32,
    ))
}

/// Creates a topmost measurement window with the given client size in the
/// bottom right corner of the primary work area, `slot` windows from the right,
/// and shows it without activating it.
pub fn measurement_window(
    class: &(HSTRING, HINSTANCE),
    client: (u32, u32),
    slot: u32,
    menu: bool,
) -> Result<Window, String> {
    let monitors = monitors()?;
    let primary = monitors.first().ok_or("no monitor")?;
    let window = Window::create(
        class,
        "t3k spike: M2 measurement",
        MEASURE_EX_STYLE,
        WS_OVERLAPPEDWINDOW,
        (primary.work.left, primary.work.top),
        None,
    )?;
    if menu {
        Menu::bar()?.attach(window.0)?;
    }
    let dpi = window.dpi();
    let client = (scaled(client.0, dpi), scaled(client.1, dpi));
    let (width, height) = outer_size(client, WS_OVERLAPPEDWINDOW, MEASURE_EX_STYLE, menu, dpi)?;
    let x = primary.work.right - width * (slot as i32 + 1);
    let y = primary.work.bottom - height;
    // SAFETY: our own window; neither call activates it.
    unsafe {
        SetWindowPos(
            window.0,
            Some(HWND_TOPMOST),
            x,
            y,
            width,
            height,
            SWP_NOACTIVATE,
        )
        .map_err(|e| format!("placing the window failed: {e}"))?;
        let _ = ShowWindow(window.0, SW_SHOWNOACTIVATE);
    }
    Ok(window)
}

fn client_on_screen(hwnd: HWND) -> Option<RECT> {
    let (width, height) = client_size(hwnd).ok()?;
    let mut origin = POINT::default();
    // SAFETY: `origin` is a live local.
    if !unsafe { ClientToScreen(hwnd, &mut origin) }.as_bool() {
        return None;
    }
    Some(RECT {
        left: origin.x,
        top: origin.y,
        right: origin.x + width as i32,
        bottom: origin.y + height as i32,
    })
}

pub fn intersects(a: &RECT, b: &RECT) -> bool {
    a.left < b.right && b.left < a.right && a.top < b.bottom && b.top < a.bottom
}

fn class_name(hwnd: HWND) -> String {
    let mut buffer = [0u16; 128];
    // SAFETY: the length travels with the slice.
    let length = unsafe { GetClassNameW(hwnd, &mut buffer) };
    String::from_utf16_lossy(&buffer[..usize::try_from(length).unwrap_or(0).min(buffer.len())])
}

/// Whether a window is really drawn: visible, not cloaked by the compositor and
/// not a click-through overlay, which leaves what is under it visible.
fn drawn(hwnd: HWND) -> Option<RECT> {
    // SAFETY: queries that fail for a window that is gone; live out pointers.
    unsafe {
        if !IsWindowVisible(hwnd).as_bool() || IsIconic(hwnd).as_bool() {
            return None;
        }
        let mut cloaked = 0u32;
        if DwmGetWindowAttribute(
            hwnd,
            DWMWA_CLOAKED,
            (&raw mut cloaked).cast(),
            size_of::<u32>() as u32,
        )
        .is_ok()
            && cloaked != 0
        {
            return None;
        }
        let ex_style = GetWindowLongPtrW(hwnd, GWL_EXSTYLE) as u32;
        let overlay = WS_EX_LAYERED.0 | WS_EX_TRANSPARENT.0;
        if ex_style & overlay == overlay {
            return None;
        }
        let mut rect = RECT::default();
        let framed = DwmGetWindowAttribute(
            hwnd,
            DWMWA_EXTENDED_FRAME_BOUNDS,
            (&raw mut rect).cast(),
            size_of::<RECT>() as u32,
        );
        if framed.is_err() && GetWindowRect(hwnd, &mut rect).is_err() {
            return None;
        }
        (rect.right > rect.left && rect.bottom > rect.top).then_some(rect)
    }
}

/// Classes of the windows above `hwnd` that overlap its client area, leaving out
/// `own`. Sends no message to any window. `None` if `hwnd` itself cannot be
/// seen.
pub fn covering(hwnd: HWND, own: &[HWND]) -> Option<Vec<String>> {
    drawn(hwnd)?;
    let ours = client_on_screen(hwnd)?;
    let mut covers = Vec::new();
    let mut current = hwnd;
    // The limit only guards against a z-order that changes under the walk.
    for _ in 0..4096 {
        // SAFETY: a query; it fails at the top of the order.
        let Ok(above) = (unsafe { GetWindow(current, GW_HWNDPREV) }) else {
            break;
        };
        current = above;
        if own.contains(&above) {
            continue;
        }
        if drawn(above).is_some_and(|rect| intersects(&rect, &ours)) {
            covers.push(class_name(above));
        }
    }
    Some(covers)
}

thread_local! {
    static RECEIVED: RefCell<BTreeMap<u32, u64>> = const { RefCell::new(BTreeMap::new()) };
}

/// Counts every message the measurement windows got since the last call, sent
/// or posted.
pub fn take_received() -> BTreeMap<u32, u64> {
    RECEIVED.with(|r| {
        r.try_borrow_mut()
            .map(|mut r| std::mem::take(&mut *r))
            .unwrap_or_default()
    })
}

/// The procedure of the measurement windows: counts, never activates, and
/// ignores a request to close (the program ends by itself).
pub extern "system" fn measure_procedure(
    hwnd: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    RECEIVED.with(|r| {
        if let Ok(mut r) = r.try_borrow_mut() {
            *r.entry(message).or_default() += 1;
        }
    });
    match message {
        WM_PAINT => {
            let mut paint = PAINTSTRUCT::default();
            // SAFETY: paired calls with a live local; they validate the region.
            unsafe {
                BeginPaint(hwnd, &mut paint);
                let _ = EndPaint(hwnd, &paint);
            }
            LRESULT(0)
        }
        WM_ERASEBKGND => LRESULT(1),
        WM_MOUSEACTIVATE => LRESULT(MA_NOACTIVATE as isize),
        WM_CLOSE => LRESULT(0),
        // SAFETY: forwards the unchanged arguments.
        _ => unsafe { DefWindowProcW(hwnd, message, wparam, lparam) },
    }
}

/// Dispatches every queued message.
pub fn pump() {
    let mut message = MSG::default();
    // SAFETY: `message` is a live local, filled in before it is used.
    unsafe {
        while PeekMessageW(&mut message, None, 0, 0, PM_REMOVE).as_bool() {
            let _ = TranslateMessage(&message);
            DispatchMessageW(&message);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rectangles_that_only_touch_do_not_intersect() {
        let rect = |left, top, right, bottom| RECT {
            left,
            top,
            right,
            bottom,
        };
        let a = rect(0, 0, 10, 10);
        assert!(intersects(&a, &rect(9, 9, 20, 20)));
        assert!(!intersects(&a, &rect(10, 0, 20, 10)));
        assert!(!intersects(&a, &rect(0, 10, 10, 20)));
    }

    #[test]
    fn sizes_scale_with_dpi() {
        assert_eq!(scaled(640, 96), 640);
        assert_eq!(scaled(640, 144), 960);
        assert_eq!(scaled(1, 120), 1);
    }
}
