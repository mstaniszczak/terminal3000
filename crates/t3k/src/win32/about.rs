//! The About window: a small window of fixed size, owned by the terminal window
//! it was opened from, with the logo, a few lines of text, a link and an OK
//! button. It draws itself and is modeless; the message loop hands it the keys
//! of a dialog, see [`dialog_message`].
//!
//! The window destroys itself when the user closes it, and the system destroys
//! it with its owner. Nothing it does reaches into the application: of its
//! modal loops the hub is told, so that the terminal windows go on drawing, and
//! a link that cannot be opened is told to the hub as well.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use windows::Win32::Foundation::{
    COLORREF, ERROR_CLASS_ALREADY_EXISTS, HINSTANCE, HWND, LPARAM, LRESULT, POINT, RECT, SIZE,
    WPARAM,
};
use windows::Win32::Graphics::Gdi::{
    BI_RGB, BITMAPINFO, BITMAPINFOHEADER, BeginPaint, CreateFontIndirectW, DIB_RGB_COLORS,
    DRAW_TEXT_FORMAT, DT_CALCRECT, DT_CENTER, DT_NOPREFIX, DT_SINGLELINE, DT_VCENTER, DT_WORDBREAK,
    DeleteObject, DrawTextW, EndPaint, FW_SEMIBOLD, FillRect, GetDC, GetMonitorInfoW,
    GetStockObject, GetTextExtentPoint32W, GetTextMetricsW, HBRUSH, HDC, HFONT, HGDIOBJ,
    InvalidateRect, LOGFONTW, MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromWindow,
    PAINTSTRUCT, ReleaseDC, SRCCOPY, ScreenToClient, SelectObject, SetBkMode, SetTextColor,
    StretchDIBits, TEXTMETRICW, TRANSPARENT, WHITE_BRUSH,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::HiDpi::{
    AdjustWindowRectExForDpi, GetDpiForWindow, SystemParametersInfoForDpi,
};
use windows::Win32::UI::Input::KeyboardAndMouse::{ReleaseCapture, SetCapture, SetFocus};
use windows::Win32::UI::WindowsAndMessaging::{
    BS_DEFPUSHBUTTON, CREATESTRUCTW, CreateWindowExW, DefWindowProcW, DestroyWindow, GA_ROOT,
    GCLP_WNDPROC, GW_OWNER, GWLP_HWNDPARENT, GWLP_USERDATA, GetAncestor, GetClassLongPtrW,
    GetClientRect, GetCursorPos, GetForegroundWindow, GetWindow, GetWindowRect, HMENU, HTCLIENT,
    IDC_ARROW, IDC_HAND, IDCANCEL, IDOK, IsDialogMessageW, IsIconic, LoadCursorW, MA_NOACTIVATE,
    MSG, NONCLIENTMETRICSW, PostQuitMessage, RegisterClassExW, SPI_GETNONCLIENTMETRICS, SW_RESTORE,
    SW_SHOW, SW_SHOWNOACTIVATE, SWP_NOACTIVATE, SWP_NOZORDER, SendMessageW, SetCursor,
    SetForegroundWindow, SetWindowLongPtrW, SetWindowPos, ShowWindow, WINDOW_EX_STYLE,
    WINDOW_STYLE, WM_CAPTURECHANGED, WM_CLOSE, WM_COMMAND, WM_CTLCOLORBTN, WM_DPICHANGED,
    WM_ENTERMENULOOP, WM_ENTERSIZEMOVE, WM_ERASEBKGND, WM_EXITMENULOOP, WM_EXITSIZEMOVE,
    WM_KEYFIRST, WM_KEYLAST, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MOUSEACTIVATE, WM_NCCREATE,
    WM_NCDESTROY, WM_NCLBUTTONDOWN, WM_PAINT, WM_SETCURSOR, WM_SETFOCUS, WM_SETFONT, WM_SYSCOMMAND,
    WNDCLASSEXW, WS_CAPTION, WS_CHILD, WS_CLIPCHILDREN, WS_EX_NOACTIVATE, WS_OVERLAPPED,
    WS_SYSMENU, WS_TABSTOP, WS_VISIBLE,
};
use windows::core::{Error, HSTRING, PCWSTR, w};

use crate::app::about::{self, Layout, Measures, Texts};
use crate::branding::{ABOUT_TITLE, APP_ID, APP_NAME, PROJECT_URL};
use crate::frame::PixelRect;
use crate::log;
use crate::win32::hub::{Hub, HubState};
use crate::win32::icon::ClassIcons;
use crate::win32::picture::{self, Picture};
use crate::win32::shell;
use crate::win32::window::{self, PopupAnchor, guarded, is_modal_command, stored};

/// A title and a close box; neither resized nor maximized.
const STYLE: WINDOW_STYLE =
    WINDOW_STYLE(WS_OVERLAPPED.0 | WS_CAPTION.0 | WS_SYSMENU.0 | WS_CLIPCHILDREN.0);
/// Black text and a blue link, as `0x00BBGGRR`.
const TEXT: COLORREF = COLORREF(0x0000_0000);
const LINK: COLORREF = COLORREF(0x00CC_6600);
/// The name of the product where the logo cannot be shown, in percent of the
/// height of the message font.
const NAME_SIZE: i32 = 250;

fn ex_style(attended: bool) -> WINDOW_EX_STYLE {
    if attended {
        WINDOW_EX_STYLE(0)
    } else {
        WS_EX_NOACTIVATE
    }
}

/// A font of our own, deleted when dropped.
struct Font(HFONT);

impl Font {
    /// The font of message boxes at `dpi`, `percent` of its height.
    fn message(dpi: u32, percent: i32, change: impl FnOnce(&mut LOGFONTW)) -> Result<Self, String> {
        let size = size_of::<NONCLIENTMETRICSW>() as u32;
        let mut metrics = NONCLIENTMETRICSW {
            cbSize: size,
            ..Default::default()
        };
        // SAFETY: for this action the pointer is to a `NONCLIENTMETRICSW` of
        // the size given, which is written.
        unsafe {
            SystemParametersInfoForDpi(
                SPI_GETNONCLIENTMETRICS.0,
                size,
                Some((&raw mut metrics).cast()),
                0,
                dpi,
            )
        }
        .map_err(|e| format!("reading the message font failed: {e}"))?;
        let mut face = metrics.lfMessageFont;
        face.lfHeight = face.lfHeight * percent / 100;
        change(&mut face);
        // SAFETY: `face` is a live local; the font is owned by the value made
        // here.
        let font = unsafe { CreateFontIndirectW(&face) };
        if font.is_invalid() {
            return Err("creating a font failed".to_owned());
        }
        Ok(Self(font))
    }
}

impl Drop for Font {
    fn drop(&mut self) {
        // SAFETY: our own font. A failure leaves nothing to do.
        let _ = unsafe { DeleteObject(HGDIOBJ(self.0.0)) };
    }
}

/// The device context of a window, released when dropped.
struct WindowDc {
    hwnd: HWND,
    dc: HDC,
}

impl WindowDc {
    fn of(hwnd: HWND) -> Result<Self, String> {
        // SAFETY: our own window; the context is released by `drop`.
        let dc = unsafe { GetDC(Some(hwnd)) };
        if dc.is_invalid() {
            return Err("getting a device context failed".to_owned());
        }
        Ok(Self { hwnd, dc })
    }
}

impl Drop for WindowDc {
    fn drop(&mut self) {
        // SAFETY: the context that `of` got for this window.
        unsafe {
            ReleaseDC(Some(self.hwnd), self.dc);
        }
    }
}

/// A font selected into a device context for as long as the value lives.
struct Selected {
    dc: HDC,
    before: HGDIOBJ,
}

impl Selected {
    fn new(dc: HDC, font: &Font) -> Self {
        // SAFETY: a live context and a live font; `drop` puts back what was
        // selected, before either goes.
        let before = unsafe { SelectObject(dc, HGDIOBJ(font.0.0)) };
        Self { dc, before }
    }
}

impl Drop for Selected {
    fn drop(&mut self) {
        // SAFETY: the object that was selected into this context.
        unsafe {
            SelectObject(self.dc, self.before);
        }
    }
}

/// What the window shows at one DPI.
struct Content {
    texts: Texts,
    layout: Layout,
    /// The logo on white, or why it cannot be shown.
    logo: Result<Picture, String>,
    font: Font,
    link_font: Font,
    name_font: Font,
}

impl Content {
    fn new(hwnd: HWND, png: &[u8], dpi: u32) -> Result<Self, String> {
        let font = Font::message(dpi, 100, |_| {})?;
        let link_font = Font::message(dpi, 100, |face| face.lfUnderline = 1)?;
        let name_font = Font::message(dpi, NAME_SIZE, |face| face.lfWeight = FW_SEMIBOLD.0 as i32)?;
        let texts = Texts::new(crate::win32::open_console_in_use());
        let mut source = (0, 0);
        let logo = picture::decode(png, |size| {
            source = size;
            about::logo_size(size, dpi)
        })
        .map(|(mut picture, _)| {
            about::over_white(&mut picture.pixels);
            picture
        });
        // The room of the logo, whatever goes into it.
        let source = if logo.is_ok() { source } else { (800, 154) };
        let measures = measure(hwnd, &texts, dpi, &font, &link_font)?;
        Ok(Self {
            layout: about::layout(dpi, source, measures),
            texts,
            logo,
            font,
            link_font,
            name_font,
        })
    }
}

/// The sizes of the texts, which only the fonts know.
fn measure(
    hwnd: HWND,
    texts: &Texts,
    dpi: u32,
    font: &Font,
    link_font: &Font,
) -> Result<Measures, String> {
    let window = WindowDc::of(hwnd)?;
    let failed = || "measuring the texts failed".to_owned();
    let (line, description) = {
        let _font = Selected::new(window.dc, font);
        let mut metrics = TEXTMETRICW::default();
        // SAFETY: a live context and a live structure to write.
        if !unsafe { GetTextMetricsW(window.dc, &mut metrics) }.as_bool() {
            return Err(failed());
        }
        let mut text: Vec<u16> = texts.description.encode_utf16().collect();
        let mut area = RECT {
            right: i32::try_from(about::text_width(dpi)).unwrap_or(i32::MAX),
            ..Default::default()
        };
        let format = DT_CALCRECT | DT_WORDBREAK | DT_CENTER | DT_NOPREFIX;
        // SAFETY: a live context, text and rectangle; nothing is drawn.
        let height = unsafe { DrawTextW(window.dc, &mut text, &mut area, format) };
        let height = u32::try_from(height).ok().filter(|&height| height > 0);
        let line = u32::try_from(metrics.tmHeight).unwrap_or(0);
        (line, height.ok_or_else(failed)?)
    };
    let _font = Selected::new(window.dc, link_font);
    let text: Vec<u16> = texts.link.encode_utf16().collect();
    let mut size = SIZE::default();
    // SAFETY: a live context, text and structure to write.
    if !unsafe { GetTextExtentPoint32W(window.dc, &text, &mut size) }.as_bool() {
        return Err(failed());
    }
    Ok(Measures {
        line,
        description,
        link_width: u32::try_from(size.cx).unwrap_or(0),
    })
}

fn area_of(part: PixelRect) -> RECT {
    let signed = |value| i32::try_from(value).unwrap_or(i32::MAX);
    RECT {
        left: signed(part.x),
        top: signed(part.y),
        right: signed(part.x.saturating_add(part.width)),
        bottom: signed(part.y.saturating_add(part.height)),
    }
}

/// Draws `text` into `part` of the context, with the selected font.
fn draw_text(dc: HDC, text: &str, part: PixelRect, format: DRAW_TEXT_FORMAT) {
    let mut units: Vec<u16> = text.encode_utf16().collect();
    let mut area = area_of(part);
    // SAFETY: a live context, text and rectangle. A failure leaves the part
    // empty.
    unsafe {
        DrawTextW(dc, &mut units, &mut area, format | DT_CENTER | DT_NOPREFIX);
    }
}

fn draw_picture(dc: HDC, picture: &Picture, part: PixelRect) {
    let (width, height) = (picture.width as i32, picture.height as i32);
    let info = BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: width,
            // Negative: the top row comes first.
            biHeight: -height,
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB.0,
            ..Default::default()
        },
        ..Default::default()
    };
    let area = area_of(part);
    // SAFETY: the pixels are `width` times `height` of four bytes each, as the
    // header says, and both live for the call. A decoded picture has no side
    // above what fits these numbers.
    unsafe {
        StretchDIBits(
            dc,
            area.left,
            area.top,
            width,
            height,
            0,
            0,
            width,
            height,
            Some(picture.pixels.as_ptr().cast()),
            &info,
            DIB_RGB_COLORS,
            SRCCOPY,
        );
    }
}

/// Draws all of the window but the button, which draws itself.
fn draw(dc: HDC, client: RECT, content: &Content) {
    let layout = &content.layout;
    // SAFETY: a live context and rectangle, and a brush of the system, which is
    // never deleted.
    unsafe {
        FillRect(dc, &client, HBRUSH(GetStockObject(WHITE_BRUSH).0));
        SetBkMode(dc, TRANSPARENT);
        SetTextColor(dc, TEXT);
    }
    match &content.logo {
        Ok(picture) => draw_picture(dc, picture, layout.logo),
        Err(_) => {
            let _font = Selected::new(dc, &content.name_font);
            draw_text(dc, APP_NAME, layout.logo, DT_SINGLELINE | DT_VCENTER);
        }
    }
    let texts = &content.texts;
    {
        let _font = Selected::new(dc, &content.font);
        draw_text(dc, &texts.version, layout.version, DT_SINGLELINE);
        draw_text(dc, texts.description, layout.description, DT_WORDBREAK);
        draw_text(dc, texts.licence, layout.licence, DT_SINGLELINE);
        draw_text(dc, texts.copyright, layout.copyright, DT_SINGLELINE);
    }
    let _font = Selected::new(dc, &content.link_font);
    // SAFETY: a live context.
    unsafe { SetTextColor(dc, LINK) };
    draw_text(dc, texts.link, layout.link, DT_SINGLELINE);
}

/// What the window procedure of the window works with.
struct State {
    hub: Rc<HubState>,
    png: &'static [u8],
    /// Whether the window takes the keyboard focus and follows its link: not
    /// if its owner is a window nobody attends to.
    attended: Cell<bool>,
    content: RefCell<Option<Content>>,
    /// The OK button as a number.
    button: Cell<isize>,
    /// The left button went down on the link.
    pressed: Cell<bool>,
    sizing: Cell<bool>,
    menu: Cell<bool>,
    /// Calls of `DefWindowProcW` that may run a modal loop.
    modal_calls: Cell<u32>,
    /// Whether the hub counts this window as being in a modal loop.
    counted: Cell<bool>,
    gone: Cell<bool>,
    raise_requests: Cell<u32>,
}

impl State {
    fn button(&self) -> Option<HWND> {
        match self.button.get() {
            0 => None,
            button => Some(HWND(button as *mut std::ffi::c_void)),
        }
    }

    /// Tells the hub whether this window is in a modal loop, and starts the
    /// calls that draw the terminal windows during one.
    fn sync_hub(&self) {
        let modal = self.sizing.get() || self.menu.get() || self.modal_calls.get() > 0;
        let modal = modal && !self.gone.get();
        self.hub.window_modal(&self.counted, modal);
        if modal {
            self.hub.arm_timer();
        }
    }

    /// The outer size that gives the client area the size of the content.
    fn outer_size(&self, dpi: u32) -> Result<(i32, i32), String> {
        let client = self
            .content
            .try_borrow()
            .ok()
            .and_then(|content| content.as_ref().map(|content| content.layout.client))
            .ok_or("the About window has nothing to show")?;
        let mut area = area_of(PixelRect {
            x: 0,
            y: 0,
            width: client.0,
            height: client.1,
        });
        let style = ex_style(self.attended.get());
        // SAFETY: a live rectangle.
        unsafe { AdjustWindowRectExForDpi(&mut area, STYLE, false, style, dpi) }
            .map_err(|e| format!("measuring the About window failed: {e}"))?;
        Ok((area.right - area.left, area.bottom - area.top))
    }

    /// Makes the content for `dpi` and gives the button its place and font.
    fn lay_out(&self, hwnd: HWND, dpi: u32) -> Result<(), String> {
        let content = Content::new(hwnd, self.png, dpi)?;
        if let Err(why) = &content.logo {
            log::record(why);
        }
        let (area, font) = (area_of(content.layout.button), content.font.0);
        let old = self
            .content
            .try_borrow_mut()
            .map_err(|_| "the About window is being drawn".to_owned())?
            .replace(content);
        if let Some(button) = self.button() {
            // SAFETY: our own child window; the font lives as long as the
            // content that holds it, which the button has until the next one.
            unsafe {
                SetWindowPos(
                    button,
                    None,
                    area.left,
                    area.top,
                    area.right - area.left,
                    area.bottom - area.top,
                    SWP_NOZORDER | SWP_NOACTIVATE,
                )
                .map_err(|e| format!("placing the button failed: {e}"))?;
                SendMessageW(
                    button,
                    WM_SETFONT,
                    Some(WPARAM(font.0 as usize)),
                    Some(LPARAM(1)),
                );
            }
        }
        // Only now: the button has let go of its font.
        drop(old);
        Ok(())
    }

    fn on_link(&self, lparam: LPARAM) -> bool {
        let signed = |word: isize| i32::from((word as u16).cast_signed());
        self.point_on_link(signed(lparam.0), signed(lparam.0 >> 16))
    }

    fn point_on_link(&self, x: i32, y: i32) -> bool {
        let content = self.content.try_borrow().ok();
        content.is_some_and(|content| {
            content
                .as_ref()
                .is_some_and(|content| content.layout.on_link(x, y))
        })
    }

    /// Opens the project's page. Only a click of the mouse on the link of an
    /// attended window comes here.
    fn follow_link(&self) {
        if !self.attended.get() {
            return;
        }
        let notifier = self.hub.notifier();
        if let Err(error) = shell::open_link(PROJECT_URL, move |error| notifier.tell(error)) {
            self.hub.notifier().tell(error);
        }
    }
}

/// What the About window shows, for the developer commands and the tests.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AboutView {
    /// The window handle of the owner as a number.
    pub owner: isize,
    /// The client area.
    pub size: (u32, u32),
    pub dpi: u32,
    /// Whether the logo is shown, and not the name in its place.
    pub logo: bool,
    pub lines: Vec<String>,
    /// How often it was asked for while it was open.
    pub raise_requests: u32,
    pub foreground: bool,
}

/// The About window, destroyed when dropped.
pub struct AboutWindow {
    hwnd: HWND,
    state: Rc<State>,
}

impl AboutWindow {
    /// Opens the window over `owner`, a terminal window, with `png` as its
    /// logo. It takes the focus only if the owner may.
    pub fn open(owner: PopupAnchor, hub: &Hub, png: &'static [u8]) -> Result<Self, String> {
        let (instance, class) = register_class()?;
        let attended = !owner.unattended();
        let state = Rc::new(State {
            hub: hub.shared(),
            png,
            attended: Cell::new(attended),
            content: RefCell::new(None),
            button: Cell::new(0),
            pressed: Cell::new(false),
            sizing: Cell::new(false),
            menu: Cell::new(false),
            modal_calls: Cell::new(0),
            counted: Cell::new(false),
            gone: Cell::new(false),
            raise_requests: Cell::new(0),
        });
        let owner_window = HWND(owner.hwnd as *mut std::ffi::c_void);
        // It starts on the monitor of its owner, whose DPI it then has.
        let around = window_rect(owner_window)?;
        // SAFETY: the class is registered; the create parameter is the pointer
        // the window procedure stores, and `state` lives as long as the window
        // because `AboutWindow` owns it and the procedure takes its own
        // reference for each message.
        let hwnd = unsafe {
            CreateWindowExW(
                ex_style(attended),
                &class,
                &HSTRING::from(ABOUT_TITLE),
                STYLE,
                around.left.midpoint(around.right),
                around.top.midpoint(around.bottom),
                0,
                0,
                Some(owner_window),
                None,
                Some(instance),
                Some(Rc::as_ptr(&state).cast()),
            )
        }
        .map_err(|e| format!("creating the About window failed: {e}"))?;
        // From here on the window goes if anything fails.
        let about = Self { hwnd, state };
        // SAFETY: a child of our own window; the class is one of the system and
        // the texts are NUL-terminated. It goes with its parent.
        let button = unsafe {
            CreateWindowExW(
                WINDOW_EX_STYLE(0),
                w!("BUTTON"),
                w!("OK"),
                WINDOW_STYLE(WS_CHILD.0 | WS_VISIBLE.0 | WS_TABSTOP.0 | BS_DEFPUSHBUTTON as u32),
                0,
                0,
                0,
                0,
                Some(hwnd),
                Some(HMENU(IDOK.0 as usize as *mut std::ffi::c_void)),
                Some(instance),
                None,
            )
        }
        .map_err(|e| format!("creating the button failed: {e}"))?;
        about.state.button.set(button.0 as isize);
        about.state.lay_out(hwnd, about.dpi()?)?;
        about.centre_over(owner_window)?;
        // SAFETY: our own window; the return value is the previous visibility.
        unsafe {
            if attended {
                let _ = ShowWindow(hwnd, SW_SHOW);
            } else {
                window::put_below_typed_in(hwnd);
                let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
            }
        }
        Ok(about)
    }

    /// Whether it has not been closed, by the user or with its owner.
    pub fn is_open(&self) -> bool {
        !self.state.gone.get()
    }

    fn dpi(&self) -> Result<u32, String> {
        // SAFETY: a query on our own window.
        match unsafe { GetDpiForWindow(self.hwnd) } {
            0 => Err("GetDpiForWindow failed".to_owned()),
            dpi => Ok(dpi),
        }
    }

    /// Puts it over the middle of `owner`, on the screen of that window.
    fn centre_over(&self, owner: HWND) -> Result<(), String> {
        // Twice: a move to a monitor of another DPI changes the size.
        for _ in 0..2 {
            let size = self.state.outer_size(self.dpi()?)?;
            let around = window_rect(owner)?;
            let mut monitor = MONITORINFO {
                cbSize: size_of::<MONITORINFO>() as u32,
                ..Default::default()
            };
            // SAFETY: `monitor` is a live local with its size set; a window
            // always has a nearest monitor.
            let known = unsafe {
                let nearest = MonitorFromWindow(owner, MONITOR_DEFAULTTONEAREST);
                GetMonitorInfoW(nearest, &mut monitor).as_bool()
            };
            if !known {
                return Err("the size of the screen is not known".to_owned());
            }
            let edges = |area: RECT| [area.left, area.top, area.right, area.bottom];
            let (x, y) = about::centred(edges(around), size, edges(monitor.rcWork));
            // SAFETY: our own window.
            unsafe {
                SetWindowPos(
                    self.hwnd,
                    None,
                    x,
                    y,
                    size.0,
                    size.1,
                    SWP_NOZORDER | SWP_NOACTIVATE,
                )
            }
            .map_err(|e| format!("placing the About window failed: {e}"))?;
        }
        Ok(())
    }

    /// Asked for again, by `owner`: moves it over that window, which owns it
    /// from now on, and brings it to the front. One nobody attends to is only
    /// moved.
    pub fn show_over(&self, owner: PopupAnchor) -> Result<(), String> {
        let requests = &self.state.raise_requests;
        requests.set(requests.get().saturating_add(1));
        let attended = !owner.unattended();
        self.state.attended.set(attended);
        let owner_window = HWND(owner.hwnd as *mut std::ffi::c_void);
        if self.owner() != owner.hwnd {
            // SAFETY: two windows of this thread; for an owned window this
            // value is its owner.
            unsafe { SetWindowLongPtrW(self.hwnd, GWLP_HWNDPARENT, owner.hwnd) };
            if self.owner() != owner.hwnd {
                return Err("moving the About window to this window failed".to_owned());
            }
        }
        self.centre_over(owner_window)?;
        if !attended {
            return Ok(());
        }
        // SAFETY: our own window. If the system refuses the foreground the
        // window is above its owner all the same.
        unsafe {
            let show = if IsIconic(self.hwnd).as_bool() {
                SW_RESTORE
            } else {
                SW_SHOW
            };
            let _ = ShowWindow(self.hwnd, show);
            let _ = SetForegroundWindow(self.hwnd);
        }
        Ok(())
    }

    /// The window handle of the owner as a number.
    pub fn owner(&self) -> isize {
        // SAFETY: a query on our own window.
        unsafe { GetWindow(self.hwnd, GW_OWNER) }.map_or(0, |owner| owner.0 as isize)
    }

    /// Why the name stands in place of the logo, if it does.
    pub fn logo_failure(&self) -> Option<String> {
        let content = self.state.content.try_borrow().ok()?;
        content.as_ref()?.logo.as_ref().err().cloned()
    }

    pub fn is_foreground(&self) -> bool {
        // SAFETY: a getter without arguments.
        self.is_open() && unsafe { GetForegroundWindow() } == self.hwnd
    }

    /// `None` once it has been closed.
    pub fn view(&self) -> Option<AboutView> {
        if !self.is_open() {
            return None;
        }
        let mut client = RECT::default();
        // SAFETY: `client` is a live local and the window is ours.
        unsafe { GetClientRect(self.hwnd, &mut client) }.ok()?;
        let content = self.state.content.try_borrow().ok()?;
        let content = content.as_ref()?;
        Some(AboutView {
            owner: self.owner(),
            size: (
                u32::try_from(client.right).unwrap_or(0),
                u32::try_from(client.bottom).unwrap_or(0),
            ),
            dpi: self.dpi().ok()?,
            logo: content.logo.is_ok(),
            lines: content.texts.lines().map(str::to_owned).to_vec(),
            raise_requests: self.state.raise_requests.get(),
            foreground: self.is_foreground(),
        })
    }

    #[cfg(test)]
    pub fn hwnd(&self) -> HWND {
        self.hwnd
    }
}

impl Drop for AboutWindow {
    fn drop(&mut self) {
        // A handle of a window that is gone may name another one by now.
        if self.is_open() {
            // SAFETY: our own window, on the thread that made it. There is
            // nothing to do about a failure.
            let _ = unsafe { DestroyWindow(self.hwnd) };
        }
    }
}

fn window_rect(hwnd: HWND) -> Result<RECT, String> {
    let mut area = RECT::default();
    // SAFETY: `area` is a live local; the system checks the handle.
    unsafe { GetWindowRect(hwnd, &mut area) }.map_err(|e| format!("GetWindowRect failed: {e}"))?;
    Ok(area)
}

/// Registers the class of the window; more than once is no error.
fn register_class() -> Result<(HINSTANCE, HSTRING), String> {
    let name = HSTRING::from(format!("{APP_ID}-about"));
    let failed = |e: Error| format!("registering the About window class failed: {e}");
    // SAFETY: the class name is NUL-terminated and copied by the call, the
    // window procedure has the required signature, the struct is fully
    // initialised and the icons are null or live ones.
    unsafe {
        let instance = HINSTANCE::from(GetModuleHandleW(None).map_err(failed)?);
        let icons = ClassIcons::load(instance);
        let mut class = WNDCLASSEXW {
            cbSize: size_of::<WNDCLASSEXW>() as u32,
            lpfnWndProc: Some(aboutproc),
            hInstance: instance,
            hCursor: LoadCursorW(None, IDC_ARROW).map_err(failed)?,
            lpszClassName: PCWSTR(name.as_ptr()),
            ..Default::default()
        };
        icons.put_into(&mut class);
        if RegisterClassExW(&class) == 0 {
            let error = Error::from_thread();
            if error.code() != ERROR_CLASS_ALREADY_EXISTS.to_hresult() {
                return Err(failed(error));
            }
        } else {
            icons.give_to_class();
        }
        Ok((instance, name))
    }
}

/// Lets an About window treat a key message as a dialog does: Enter presses the
/// button, Esc closes and Tab goes to the button. Returns whether the message
/// was for one and has been dealt with.
pub(super) fn dialog_message(message: &MSG) -> bool {
    if !(WM_KEYFIRST..=WM_KEYLAST).contains(&message.message) {
        return false;
    }
    // SAFETY: getters; the system checks the handles. A message of no window
    // has no ancestor, whose class then has no procedure.
    let (root, ours) = unsafe {
        let root = GetAncestor(message.hwnd, GA_ROOT);
        let procedure = GetClassLongPtrW(root, GCLP_WNDPROC);
        (root, procedure == aboutproc as *const () as usize)
    };
    // SAFETY: a window of this thread and a live message.
    ours && unsafe { IsDialogMessageW(root, message) }.as_bool()
}

extern "system" fn aboutproc(hwnd: HWND, message: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    if message == WM_NCCREATE {
        // SAFETY: for WM_NCCREATE, lparam points to the CREATESTRUCTW whose
        // create parameter is the `State` passed to CreateWindowExW.
        unsafe {
            if let Some(create) = (lparam.0 as *const CREATESTRUCTW).as_ref() {
                SetWindowLongPtrW(hwnd, GWLP_USERDATA, create.lpCreateParams as isize);
            }
        }
    }
    // Taken before the message is handled: the handler may destroy the window.
    // SAFETY: the slot of a window of this class holds zero or its `State`.
    let state = unsafe { stored::<State>(hwnd) };
    guarded(
        || match &state {
            Some(state) => handle(hwnd, state, message, wparam, lparam),
            // SAFETY: forwards the unchanged arguments.
            None => unsafe { DefWindowProcW(hwnd, message, wparam, lparam) },
        },
        || {
            // The panic hook has already logged it. End the message loop.
            if let Some(state) = &state {
                state.hub.fail(log::panic_notice("the About window"));
            }
            // SAFETY: ends the message loop of this thread.
            unsafe { PostQuitMessage(0) };
            LRESULT(0)
        },
    )
}

fn handle(hwnd: HWND, state: &State, message: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    let low_word = |value: usize| value & 0xFFFF;
    match message {
        WM_PAINT => {
            let mut paint = PAINTSTRUCT::default();
            let mut client = RECT::default();
            // SAFETY: `paint` and `client` are live locals; BeginPaint and
            // EndPaint are paired.
            unsafe {
                let dc = BeginPaint(hwnd, &mut paint);
                if !dc.is_invalid()
                    && GetClientRect(hwnd, &mut client).is_ok()
                    && let Ok(content) = state.content.try_borrow()
                    && let Some(content) = content.as_ref()
                {
                    draw(dc, client, content);
                }
                let _ = EndPaint(hwnd, &paint);
            }
            return LRESULT(0);
        }
        // All of the client area is painted.
        WM_ERASEBKGND => return LRESULT(1),
        // Behind the rounded corners of the button.
        WM_CTLCOLORBTN => {
            // SAFETY: a brush of the system, which is never deleted.
            return LRESULT(unsafe { GetStockObject(WHITE_BRUSH) }.0 as isize);
        }
        // The keyboard is for the button.
        WM_SETFOCUS => {
            if let Some(button) = state.button() {
                // SAFETY: our own child window.
                let _ = unsafe { SetFocus(Some(button)) };
                return LRESULT(0);
            }
        }
        // The button, Enter (`IDOK`) and Esc (`IDCANCEL`).
        WM_COMMAND
            if [IDOK.0, IDCANCEL.0]
                .iter()
                .any(|&id| low_word(wparam.0) == id as usize) =>
        {
            // SAFETY: our own window.
            let _ = unsafe { DestroyWindow(hwnd) };
            return LRESULT(0);
        }
        WM_CLOSE => {
            // SAFETY: our own window.
            let _ = unsafe { DestroyWindow(hwnd) };
            return LRESULT(0);
        }
        WM_SETCURSOR
            if wparam.0 == hwnd.0 as usize && low_word(lparam.0 as usize) == HTCLIENT as usize =>
        {
            let mut point = POINT::default();
            // SAFETY: getters that write into a live local, and a cursor of the
            // system, which is shared and never destroyed.
            unsafe {
                if GetCursorPos(&mut point).is_ok()
                    && ScreenToClient(hwnd, &mut point).as_bool()
                    && state.point_on_link(point.x, point.y)
                    && let Ok(hand) = LoadCursorW(None, IDC_HAND)
                {
                    SetCursor(Some(hand));
                    return LRESULT(1);
                }
            }
        }
        WM_LBUTTONDOWN => {
            let pressed = state.on_link(lparam);
            if pressed {
                // The release is ours wherever it happens, so a press that
                // ends outside the window does not wait for a later one.
                // SAFETY: our own window, on its thread.
                unsafe {
                    SetCapture(hwnd);
                }
            }
            // After the capture, which ends an earlier press.
            state.pressed.set(pressed);
        }
        WM_LBUTTONUP => {
            if state.pressed.replace(false) {
                // SAFETY: gives up what the press took; a failure leaves
                // nothing to give up.
                let _ = unsafe { ReleaseCapture() };
                if state.on_link(lparam) {
                    state.follow_link();
                }
            }
        }
        // Something else took the mouse: the press is over.
        WM_CAPTURECHANGED => state.pressed.set(false),
        WM_MOUSEACTIVATE if !state.attended.get() => return LRESULT(MA_NOACTIVATE as isize),
        WM_DPICHANGED => {
            let dpi = low_word(wparam.0) as u32;
            let moved = state.lay_out(hwnd, dpi).and_then(|()| {
                let (width, height) = state.outer_size(dpi)?;
                // SAFETY: for WM_DPICHANGED, lparam points to the suggested
                // RECT, valid for the duration of the message.
                let Some(suggested) = (unsafe { (lparam.0 as *const RECT).as_ref() }) else {
                    return Ok(());
                };
                // SAFETY: our own window.
                unsafe {
                    SetWindowPos(
                        hwnd,
                        None,
                        suggested.left,
                        suggested.top,
                        width,
                        height,
                        SWP_NOZORDER | SWP_NOACTIVATE,
                    )
                }
                .map_err(|e| format!("moving the About window failed: {e}"))
            });
            if let Err(error) = moved {
                log::record(&error);
                state.hub.notifier().tell(error);
            }
            // SAFETY: our own window.
            let _ = unsafe { InvalidateRect(Some(hwnd), None, false) };
            return LRESULT(0);
        }
        WM_ENTERSIZEMOVE | WM_EXITSIZEMOVE => {
            state.sizing.set(message == WM_ENTERSIZEMOVE);
            state.sync_hub();
        }
        WM_ENTERMENULOOP | WM_EXITMENULOOP => {
            state.menu.set(message == WM_ENTERMENULOOP);
            state.sync_hub();
        }
        // Holding the title bar or the close box, and the system menu: the
        // call below returns when the user lets go.
        WM_NCLBUTTONDOWN | WM_SYSCOMMAND
            if message == WM_NCLBUTTONDOWN || is_modal_command(wparam) =>
        {
            let calls = &state.modal_calls;
            calls.set(calls.get() + 1);
            state.sync_hub();
            // SAFETY: forwards the unchanged arguments.
            let result = unsafe { DefWindowProcW(hwnd, message, wparam, lparam) };
            calls.set(calls.get().saturating_sub(1));
            state.sync_hub();
            return result;
        }
        WM_NCDESTROY => {
            state.gone.set(true);
            state.button.set(0);
            state.sync_hub();
            // SAFETY: the window is going away; forget the pointer.
            unsafe { SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0) };
        }
        _ => {}
    }
    // SAFETY: forwards the unchanged arguments.
    unsafe { DefWindowProcW(hwnd, message, wparam, lparam) }
}

#[cfg(test)]
mod tests;
