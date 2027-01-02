//! The windows of these tests are unattended: nothing here takes the focus,
//! and nothing clicks the link.

use windows::Win32::Graphics::Gdi::{
    CreateCompatibleBitmap, CreateCompatibleDC, DeleteDC, GetPixel,
};
use windows::Win32::UI::Input::KeyboardAndMouse::{GetActiveWindow, VK_ESCAPE, VK_RETURN};
use windows::Win32::UI::WindowsAndMessaging::{
    FindWindowExW, GCLP_HICON, GCLP_HICONSM, GWL_EXSTYLE, GWL_STYLE, GetClassLongPtrW,
    GetWindowLongPtrW, IsWindow, IsWindowVisible, PostMessageW, WM_KEYDOWN, WS_MAXIMIZEBOX,
    WS_MINIMIZEBOX, WS_THICKFRAME,
};

use super::*;
use crate::platform::types::WindowOptions;
use crate::win32::window::{Class, Window, pump};

const UNATTENDED: WindowOptions = WindowOptions {
    activate: false,
    oversize: false,
};

fn on_own_thread(test: impl FnOnce() + Send + 'static) {
    std::thread::spawn(test).join().expect("the test thread");
}

/// The hub and the class of the terminal windows of a test.
struct Program {
    hub: Hub,
    class: Class,
}

impl Program {
    fn new() -> Self {
        Self {
            hub: Hub::create().expect("a hub"),
            class: Class::register().expect("a class"),
        }
    }

    /// A terminal window, shown as an unattended one is.
    fn terminal(&self) -> Window {
        let window = Window::create_in(&self.class, UNATTENDED, &self.hub).expect("a window");
        window.set_client_size(700, 500).expect("a size");
        window.show();
        window
    }

    fn about(&self, over: &Window) -> AboutWindow {
        AboutWindow::open(over.popup_anchor(), &self.hub, about::LOGO).expect("the About window")
    }
}

fn pumped() {
    let mut messages = 0;
    assert!(pump(&mut messages), "the loop was told to quit");
}

fn has_focus(about: &AboutWindow) -> bool {
    // SAFETY: getters without arguments.
    let (front, active) = unsafe { (GetForegroundWindow(), GetActiveWindow()) };
    front == about.hwnd() || active == about.hwnd()
}

fn button_of(about: &AboutWindow) -> HWND {
    // SAFETY: a query on our own window with a class of the system.
    unsafe { FindWindowExW(Some(about.hwnd()), None, w!("BUTTON"), None) }.expect("the button")
}

fn post_key(to: HWND, vk: u16) {
    // SAFETY: a message without pointers to a window of this thread.
    unsafe { PostMessageW(Some(to), WM_KEYDOWN, WPARAM(usize::from(vk)), LPARAM(1)) }
        .expect("posted");
}

fn send(about: &AboutWindow, message: u32, wparam: usize, lparam: isize) -> isize {
    // SAFETY: the pointers of the messages of these tests live for the call.
    unsafe {
        SendMessageW(
            about.hwnd(),
            message,
            Some(WPARAM(wparam)),
            Some(LPARAM(lparam)),
        )
    }
    .0
}

#[test]
fn it_opens_over_its_owner_without_the_focus() {
    on_own_thread(|| {
        let program = Program::new();
        let owner = program.terminal();
        let about = program.about(&owner);
        assert!(about.is_open());
        assert_eq!(about.logo_failure(), None);
        let view = about.view().expect("open");
        assert_eq!(view.owner, owner.hwnd().0 as isize);
        assert!(view.logo);
        // The first line also names the console host, which a test of a pane
        // may change meanwhile: it loads `conpty.dll` into this process.
        assert_eq!(view.lines[1..], Texts::new(false).lines()[1..]);
        let version = concat!("Version ", env!("CARGO_PKG_VERSION"), ", ");
        assert!(view.lines[0].starts_with(version), "{}", view.lines[0]);
        assert_eq!(view.raise_requests, 0);
        assert!(!view.foreground);
        assert!(!has_focus(&about));
        // SAFETY: queries on our own window.
        let (style, extended, visible) = unsafe {
            (
                GetWindowLongPtrW(about.hwnd(), GWL_STYLE) as u32,
                GetWindowLongPtrW(about.hwnd(), GWL_EXSTYLE) as u32,
                IsWindowVisible(about.hwnd()).as_bool(),
            )
        };
        assert!(visible);
        assert_ne!(extended & WS_EX_NOACTIVATE.0, 0);
        assert_eq!(
            style & (WS_THICKFRAME.0 | WS_MAXIMIZEBOX.0 | WS_MINIMIZEBOX.0),
            0
        );
        // The layout of its DPI fills the client area.
        let dpi = about.dpi().expect("a DPI");
        assert_eq!(view.dpi, dpi);
        let content = about.state.content.borrow();
        let content = content.as_ref().expect("content");
        assert_eq!(view.size, content.layout.client);
        assert_eq!(content.layout.logo.width, about::scaled(400, dpi));
        // Every text has the room the font asks for.
        let layout = content.layout;
        assert!(layout.version.height > 0);
        assert!(layout.description.height >= layout.version.height);
        assert!(layout.link.width > 0 && layout.link.width < layout.client.0);
        // Its class has the icon of the program.
        for which in [GCLP_HICON, GCLP_HICONSM] {
            // SAFETY: a query on our own window.
            let icon = unsafe { GetClassLongPtrW(about.hwnd(), which) };
            assert_ne!(icon, 0, "{which:?}");
        }
    });
}

#[test]
fn asked_again_it_moves_to_the_window_that_asked_and_goes_with_it() {
    on_own_thread(|| {
        let program = Program::new();
        let (first, second) = (program.terminal(), program.terminal());
        let about = program.about(&first);
        let hwnd = about.hwnd();
        about.show_over(first.popup_anchor()).expect("shown");
        assert_eq!(about.view().expect("open").raise_requests, 1);
        about.show_over(second.popup_anchor()).expect("moved");
        let view = about.view().expect("open");
        assert_eq!(view.owner, second.hwnd().0 as isize);
        assert_eq!(view.raise_requests, 2);
        assert!(!has_focus(&about));
        // The former owner takes nothing with it any more.
        drop(first);
        pumped();
        assert!(about.is_open());
        drop(second);
        pumped();
        assert!(!about.is_open());
        assert_eq!(about.view(), None);
        // SAFETY: a query; the handle may be stale.
        assert!(!unsafe { IsWindow(Some(hwnd)) }.as_bool());
    });
}

#[test]
fn dropping_it_destroys_it() {
    on_own_thread(|| {
        let program = Program::new();
        let owner = program.terminal();
        let about = program.about(&owner);
        let hwnd = about.hwnd();
        drop(about);
        // SAFETY: queries; the handle may be stale.
        let (gone, owner_stays) = unsafe {
            (
                !IsWindow(Some(hwnd)).as_bool(),
                IsWindow(Some(owner.hwnd())).as_bool(),
            )
        };
        assert!(gone && owner_stays);
    });
}

#[test]
fn enter_escape_and_the_close_box_close_it_and_its_keys_stay_its_own() {
    on_own_thread(|| {
        let program = Program::new();
        let owner = program.terminal();
        pumped();
        owner.events().take_input();
        for (key, to_button) in [
            (VK_RETURN, false),
            (VK_RETURN, true),
            (VK_ESCAPE, false),
            (VK_ESCAPE, true),
        ] {
            let about = program.about(&owner);
            let target = if to_button {
                button_of(&about)
            } else {
                about.hwnd()
            };
            // Another key does nothing.
            post_key(target, u16::from(b'W'));
            pumped();
            assert!(about.is_open());
            post_key(target, key.0);
            pumped();
            assert!(!about.is_open(), "{key:?} {to_button}");
            assert!(owner.events().take_input().is_empty(), "{key:?}");
        }
        let about = program.about(&owner);
        send(&about, WM_CLOSE, 0, 0);
        assert!(!about.is_open());
    });
}

#[test]
fn without_its_logo_it_shows_the_name_in_the_same_room() {
    on_own_thread(|| {
        let program = Program::new();
        let owner = program.terminal();
        let whole = program.about(&owner).view().expect("open");
        let about = AboutWindow::open(owner.popup_anchor(), &program.hub, b"no picture")
            .expect("open all the same");
        let why = about.logo_failure().expect("said");
        assert!(why.starts_with("decoding a picture failed: "), "{why}");
        let view = about.view().expect("open");
        assert!(!view.logo);
        assert_eq!(view.size, whole.size);
    });
}

#[test]
fn it_is_laid_out_anew_for_another_dpi() {
    on_own_thread(|| {
        let program = Program::new();
        let owner = program.terminal();
        let about = program.about(&owner);
        for dpi in [96, 192] {
            let suggested = RECT {
                left: 10,
                top: 10,
                right: 500,
                bottom: 400,
            };
            let word = (dpi << 16 | dpi) as usize;
            send(&about, WM_DPICHANGED, word, &raw const suggested as isize);
            let content = about.state.content.borrow();
            let content = content.as_ref().expect("content");
            let picture = content.logo.as_ref().expect("a logo");
            assert_eq!(
                (picture.width, picture.height),
                (content.layout.logo.width, content.layout.logo.height)
            );
            assert_eq!(picture.width, about::scaled(400, dpi as u32));
            let mut button = RECT::default();
            // SAFETY: a live rectangle and our own child window.
            unsafe { GetClientRect(button_of(&about), &mut button) }.expect("its size");
            assert_eq!(button.right as u32, content.layout.button.width);
        }
    });
}

/// What is drawn: the logo and dark text on white, and a blue link.
#[test]
fn it_is_drawn_black_and_blue_on_white() {
    on_own_thread(|| {
        let program = Program::new();
        let owner = program.terminal();
        let about = program.about(&owner);
        let content = about.state.content.borrow();
        let content = content.as_ref().expect("content");
        let layout = content.layout;
        let window = WindowDc::of(about.hwnd()).expect("a context");
        let (width, height) = (layout.client.0 as i32, layout.client.1 as i32);
        // SAFETY: a memory context with a bitmap of the size of the client
        // area, used on this thread and deleted below.
        let (dc, bitmap) = unsafe {
            (
                CreateCompatibleDC(Some(window.dc)),
                CreateCompatibleBitmap(window.dc, width, height),
            )
        };
        assert!(!dc.is_invalid() && !bitmap.is_invalid());
        // SAFETY: as above.
        let before = unsafe { SelectObject(dc, HGDIOBJ(bitmap.0)) };
        draw(
            dc,
            area_of(PixelRect {
                x: 0,
                y: 0,
                width: layout.client.0,
                height: layout.client.1,
            }),
            content,
        );
        let pixels = |part: PixelRect| {
            let area = area_of(part);
            (area.top..area.bottom).flat_map(move |y| {
                // SAFETY: as above.
                (area.left..area.right).map(move |x| unsafe { GetPixel(dc, x, y) }.0)
            })
        };
        let white = 0x00FF_FFFF;
        // SAFETY: as above.
        assert_eq!(unsafe { GetPixel(dc, 0, 0) }.0, white);
        let channels = |c: u32| (c & 0xFF, c >> 8 & 0xFF, c >> 16 & 0xFF);
        let dark = |c| {
            let (r, g, b) = channels(c);
            r + g + b < 300
        };
        for part in [
            layout.logo,
            layout.version,
            layout.description,
            layout.licence,
            layout.copyright,
        ] {
            assert!(pixels(part).any(dark), "{part:?}");
        }
        let blue = |c| {
            let (r, _, b) = channels(c);
            b > r + 80
        };
        assert!(pixels(layout.link).any(blue));
        // SAFETY: as above; the bitmap is deselected before it is deleted.
        unsafe {
            SelectObject(dc, before);
            let _ = DeleteObject(HGDIOBJ(bitmap.0));
            let _ = DeleteDC(dc);
        }
    });
}
