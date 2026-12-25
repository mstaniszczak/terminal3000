//! Question 5: the client size of a window with a menu bar, asked for through
//! `AdjustWindowRectExForDpi`, at the DPI of every monitor present.

use std::time::{Duration, Instant};

use windows::Win32::Foundation::{HWND, RECT};
use windows::Win32::UI::HiDpi::GetSystemMetricsForDpi;
use windows::Win32::UI::WindowsAndMessaging::{
    GetMenuBarInfo, GetMenuItemRect, GetWindowRect, HMENU, MENUBARINFO, OBJID_MENU, SM_CXMINTRACK,
    SM_CXPADDEDBORDER, SM_CYCAPTION, SM_CYMENU, SW_SHOWNOACTIVATE, SWP_NOACTIVATE, SWP_NOMOVE,
    SWP_NOZORDER, SetWindowPos, ShowWindow, WINDOW_EX_STYLE, WS_EX_APPWINDOW, WS_EX_NOACTIVATE,
    WS_OVERLAPPEDWINDOW,
};

use crate::idle::idle_until;
use crate::json::Json;
use crate::output::Output;
use crate::window::{self, Menu, Window};

const EX_STYLE: WINDOW_EX_STYLE = WINDOW_EX_STYLE(WS_EX_APPWINDOW.0 | WS_EX_NOACTIVATE.0);

/// Client sizes at 96 DPI, from wide to narrower than the menu bar.
const SIZES: [(u32, u32); 12] = [
    (1200, 600),
    (800, 500),
    (500, 400),
    (400, 300),
    (360, 300),
    (320, 300),
    (300, 300),
    (250, 300),
    (200, 300),
    (150, 300),
    (120, 300),
    // Wide again: the bar unwraps.
    (1200, 600),
];

struct Measured {
    client: (u32, u32),
    window: (i32, i32),
    bar_height: i32,
    /// Distinct rows the menu items lie in.
    rows: usize,
    /// Right edge of the last item minus left edge of the first, in one row.
    items_width: i32,
}

fn measure(hwnd: HWND, menu: HMENU) -> Result<Measured, String> {
    idle_until(Instant::now() + Duration::from_millis(30))?;
    let client = window::client_size(hwnd)?;
    let mut outer = RECT::default();
    let mut info = MENUBARINFO {
        cbSize: size_of::<MENUBARINFO>() as u32,
        ..Default::default()
    };
    // SAFETY: our own window and live out structs.
    unsafe {
        GetWindowRect(hwnd, &mut outer).map_err(|e| format!("GetWindowRect: {e}"))?;
        GetMenuBarInfo(hwnd, OBJID_MENU, 0, &mut info)
            .map_err(|e| format!("GetMenuBarInfo: {e}"))?;
    }
    let mut tops = Vec::new();
    let (mut left, mut right) = (i32::MAX, i32::MIN);
    for item in 0..window::MENU_TITLES.len() as u32 {
        let mut rect = RECT::default();
        // SAFETY: our own window and menu, a live out struct.
        unsafe { GetMenuItemRect(Some(hwnd), menu, item, &mut rect) }
            .map_err(|e| format!("GetMenuItemRect: {e}"))?;
        if !tops.contains(&rect.top) {
            tops.push(rect.top);
        }
        left = left.min(rect.left);
        right = right.max(rect.right);
    }
    Ok(Measured {
        client,
        window: (outer.right - outer.left, outer.bottom - outer.top),
        bar_height: info.rcBar.bottom - info.rcBar.top,
        rows: tops.len(),
        items_width: right - left,
    })
}

fn resize(hwnd: HWND, size: (i32, i32)) -> Result<(), String> {
    // SAFETY: our own window; nothing is activated.
    unsafe {
        SetWindowPos(
            hwnd,
            None,
            0,
            0,
            size.0,
            size.1,
            SWP_NOMOVE | SWP_NOZORDER | SWP_NOACTIVATE,
        )
    }
    .map_err(|e| format!("SetWindowPos: {e}"))
}

pub fn run(out: &mut Output) -> Result<(), String> {
    let class = window::register_class(window::MEASURE_CLASS, Some(window::measure_procedure))?;
    for (index, monitor) in window::monitors()?.iter().enumerate() {
        let window = Window::create(
            &class,
            "t3k spike: menu size",
            EX_STYLE,
            WS_OVERLAPPEDWINDOW,
            (monitor.work.left + 40, monitor.work.top + 40),
            None,
        )?;
        let menu = Menu::bar()?.attach(window.0)?;
        // SAFETY: our own window.
        unsafe {
            let _ = ShowWindow(window.0, SW_SHOWNOACTIVATE);
        }
        let dpi = window.dpi();
        // SAFETY: queries without pointers.
        let metrics = unsafe {
            [
                GetSystemMetricsForDpi(SM_CYMENU, dpi),
                GetSystemMetricsForDpi(SM_CYCAPTION, dpi),
                GetSystemMetricsForDpi(SM_CXMINTRACK, dpi),
                GetSystemMetricsForDpi(SM_CXPADDEDBORDER, dpi),
            ]
        };
        let mut json = Json::kind("monitor");
        json.raw("index", index)
            .raw("primary", monitor.primary)
            .raw("dpi", monitor.dpi)
            .raw("window_dpi", dpi)
            .raw("width", monitor.rect.right - monitor.rect.left)
            .raw("height", monitor.rect.bottom - monitor.rect.top)
            .raw("sm_cymenu", metrics[0])
            .raw("sm_cycaption", metrics[1])
            .raw("sm_cxmintrack", metrics[2])
            .raw("sm_cxpaddedborder", metrics[3]);
        out.line(&json.finish())?;

        for (width, height) in SIZES {
            let requested = (window::scaled(width, dpi), window::scaled(height, dpi));
            for with_menu in [true, false] {
                let outer =
                    window::outer_size(requested, WS_OVERLAPPEDWINDOW, EX_STYLE, with_menu, dpi)?;
                resize(window.0, outer)?;
                let first = measure(window.0, menu)?;
                // The correction: add what is missing and measure again.
                let missing = requested.1 as i32 - first.client.1 as i32;
                let corrected = if missing == 0 {
                    None
                } else {
                    resize(window.0, (first.window.0, first.window.1 + missing))?;
                    Some(measure(window.0, menu)?)
                };
                let fixed = corrected.as_ref().unwrap_or(&first);
                let mut json = Json::kind("menu_size");
                json.raw("monitor", index)
                    .raw("dpi", dpi)
                    .raw("adjust_menu_flag", with_menu)
                    .raw("asked_width", requested.0)
                    .raw("asked_height", requested.1)
                    .raw("adjusted_outer_width", outer.0)
                    .raw("adjusted_outer_height", outer.1)
                    .raw("window_width", first.window.0)
                    .raw("window_height", first.window.1)
                    .raw("client_width", first.client.0)
                    .raw("client_height", first.client.1)
                    .raw("bar_height", first.bar_height)
                    .raw("menu_rows", first.rows)
                    .raw("items_width", first.items_width)
                    .raw("height_missing", missing)
                    .raw("client_height_after_correction", fixed.client.1)
                    .raw("client_width_after_correction", fixed.client.0);
                out.line(&json.finish())?;
            }
        }
    }
    // What the function predicts at other DPIs; no window exists at them.
    for dpi in [96, 120, 144, 192] {
        let none = window::outer_size((1000, 500), WS_OVERLAPPEDWINDOW, EX_STYLE, false, dpi)?;
        let with = window::outer_size((1000, 500), WS_OVERLAPPEDWINDOW, EX_STYLE, true, dpi)?;
        // SAFETY: a query without pointers.
        let menu_height = unsafe { GetSystemMetricsForDpi(SM_CYMENU, dpi) };
        let mut json = Json::kind("predicted_only");
        json.raw("dpi", dpi)
            .raw("non_client_width", none.0 - 1000)
            .raw("non_client_height", none.1 - 500)
            .raw("menu_adds", with.1 - none.1)
            .raw("sm_cymenu", menu_height);
        out.line(&json.finish())?;
    }
    Ok(())
}
