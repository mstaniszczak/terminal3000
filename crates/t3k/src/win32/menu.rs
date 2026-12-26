//! Native menus built from the menu description of `t3k-core`: the bar of a
//! window and popup menus. Commands carry arguments, so a menu item has a
//! number of its own and a table maps it to its [`Command`].
//!
//! The shortcuts are only shown; the keyboard is handled by the application.

use std::cell::RefCell;

use windows::Win32::UI::WindowsAndMessaging::{
    AppendMenuW, CheckMenuItem, CreateMenu, CreatePopupMenu, DestroyMenu, EnableMenuItem, HMENU,
    MF_BYPOSITION, MF_CHECKED, MF_ENABLED, MF_GRAYED, MF_POPUP, MF_SEPARATOR, MF_STRING,
    MF_UNCHECKED, TPM_LEFTALIGN, TPM_RETURNCMD, TPM_RIGHTBUTTON, TPM_TOPALIGN, TrackPopupMenuEx,
};
use windows::core::{Error, HSTRING, PCWSTR, w};

use t3k_core::command::{Command, Info, Menu, MenuItem, State};

use crate::win32::window::PopupAnchor;

/// The number of the first item. Numbers from `0xF000` up are those of the
/// system menu.
const FIRST_ID: u16 = 0x100;
const LAST_ID: u16 = 0xEFFF;

/// The commands of a menu; the number of an item is `FIRST_ID` plus the place
/// of its command here. A command that is in the menu twice has one number.
#[derive(Debug, Default)]
struct Table(Vec<Command>);

impl Table {
    fn id(&self, command: Command) -> Option<u16> {
        let index = self.0.iter().position(|&known| known == command)?;
        u16::try_from(index).ok()?.checked_add(FIRST_ID)
    }

    fn command(&self, id: u16) -> Option<Command> {
        let index = id.checked_sub(FIRST_ID)?;
        self.0.get(usize::from(index)).copied()
    }

    fn assign(&mut self, command: Command) -> Result<u16, String> {
        if let Some(id) = self.id(command) {
            return Ok(id);
        }
        let id = u16::try_from(self.0.len())
            .ok()
            .and_then(|index| index.checked_add(FIRST_ID))
            .filter(|&id| id <= LAST_ID)
            .ok_or("the menu has too many commands")?;
        self.0.push(command);
        Ok(id)
    }
}

/// A menu that is ours to destroy, with its submenus.
struct Handle(HMENU);

impl Handle {
    fn popup() -> Result<Self, String> {
        // SAFETY: takes nothing; the result is owned by the value made here.
        unsafe { CreatePopupMenu() }.map(Self).map_err(failed)
    }

    fn bar() -> Result<Self, String> {
        // SAFETY: as above.
        unsafe { CreateMenu() }.map(Self).map_err(failed)
    }

    /// Gives the menu up to whoever destroys it now.
    fn release(self) {
        std::mem::forget(self);
    }
}

impl Drop for Handle {
    fn drop(&mut self) {
        // SAFETY: the menu is ours. A failure means that it is gone already.
        let _ = unsafe { DestroyMenu(self.0) };
    }
}

fn failed(error: Error) -> String {
    format!("building the menu failed: {error}")
}

/// A menu bar of one item, as high as any bar that is not wrapped: for a window
/// that is made only to be measured.
pub(super) struct MeasuringBar(Handle);

impl MeasuringBar {
    pub(super) fn new() -> Result<Self, String> {
        let bar = Handle::bar()?;
        // SAFETY: our own menu; the text is NUL-terminated and copied by the
        // call.
        unsafe { AppendMenuW(bar.0, MF_STRING, 0, w!("x")) }.map_err(failed)?;
        Ok(Self(bar))
    }

    pub(super) fn handle(&self) -> HMENU {
        self.0.0
    }

    /// Gives the menu up to the window it is attached to.
    pub(super) fn release(self) {
        self.0.release();
    }
}

/// The command items of one menu, by their position in it.
struct Items {
    menu: HMENU,
    items: Vec<(u32, Command)>,
}

impl Items {
    /// Greys and checks the items as `state` says; `None` leaves an item as it
    /// is.
    fn apply(&self, state: &mut dyn FnMut(Command) -> Option<State>) {
        for &(position, command) in &self.items {
            let Some(state) = state(command) else {
                continue;
            };
            let enabled = if state.enabled { MF_ENABLED } else { MF_GRAYED };
            let checked = if state.checked {
                MF_CHECKED
            } else {
                MF_UNCHECKED
            };
            // SAFETY: the menu is owned by the value that holds `self`; the
            // position is that of an item appended to it.
            unsafe {
                let _ = EnableMenuItem(self.menu, position, MF_BYPOSITION | enabled);
                let _ = CheckMenuItem(self.menu, position, (MF_BYPOSITION | checked).0);
            }
        }
    }
}

/// The text of an item: the label, and after a tab, which the system aligns to
/// the right, the shortcut.
fn item_text(command: Command, info: Option<&Info>, shortcut: Option<String>) -> String {
    // A command without a row is shown by its name in the program, so that it
    // is noticed and still works.
    let mut text = info.map_or_else(|| format!("{command:?}"), |info| info.label.to_owned());
    if let Some(shortcut) = shortcut.filter(|shortcut| !shortcut.is_empty()) {
        text.push('\t');
        text.push_str(&shortcut);
    }
    text
}

struct Builder<'a> {
    info: &'a dyn Fn(Command) -> Option<&'static Info>,
    shortcut: &'a dyn Fn(Command) -> Option<String>,
    table: Table,
    menus: Vec<Items>,
}

impl<'a> Builder<'a> {
    fn new(
        info: &'a dyn Fn(Command) -> Option<&'static Info>,
        shortcut: &'a dyn Fn(Command) -> Option<String>,
    ) -> Self {
        Self {
            info,
            shortcut,
            table: Table::default(),
            menus: Vec::new(),
        }
    }

    fn fill(&mut self, menu: HMENU, items: &[MenuItem]) -> Result<(), String> {
        let mut commands = Vec::new();
        for (position, item) in (0..).zip(items) {
            match *item {
                MenuItem::Command(command) => {
                    let id = self.table.assign(command)?;
                    let text = item_text(command, (self.info)(command), (self.shortcut)(command));
                    // SAFETY: our own menu; the text is NUL-terminated and
                    // copied by the call.
                    unsafe { AppendMenuW(menu, MF_STRING, usize::from(id), &HSTRING::from(text)) }
                        .map_err(failed)?;
                    commands.push((position, command));
                }
                MenuItem::Separator => {
                    // SAFETY: our own menu; a separator has no text.
                    unsafe { AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null()) }
                        .map_err(failed)?;
                }
                MenuItem::Submenu(title, items) => self.submenu(menu, title, items)?,
            }
        }
        self.menus.push(Items {
            menu,
            items: commands,
        });
        Ok(())
    }

    fn submenu(&mut self, parent: HMENU, title: &str, items: &[MenuItem]) -> Result<(), String> {
        let child = Handle::popup()?;
        self.fill(child.0, items)?;
        // SAFETY: both menus are ours; the text is NUL-terminated and copied.
        unsafe {
            AppendMenuW(
                parent,
                MF_POPUP | MF_STRING,
                child.0.0 as usize,
                &HSTRING::from(title),
            )
        }
        .map_err(failed)?;
        // The parent destroys it from now on.
        child.release();
        Ok(())
    }
}

/// A menu bar, not yet or already attached to a window with
/// [`Window::set_menu_bar`]. A window has at most one and owns it.
pub struct MenuBar {
    handle: Handle,
    table: Table,
    menus: Vec<Items>,
}

impl MenuBar {
    /// Builds the bar. `info` gives the labels (in the program
    /// [`t3k_core::command::info`]), `shortcut` the text shown for the shortcut
    /// of a command.
    pub fn build(
        menus: &[Menu],
        info: impl Fn(Command) -> Option<&'static Info>,
        shortcut: impl Fn(Command) -> Option<String>,
    ) -> Result<Self, String> {
        let handle = Handle::bar()?;
        let mut builder = Builder::new(&info, &shortcut);
        for menu in menus {
            builder.submenu(handle.0, menu.title, menu.items)?;
        }
        Ok(Self {
            handle,
            table: builder.table,
            menus: builder.menus,
        })
    }

    /// The command of the item with the number `id`.
    pub fn command(&self, id: u16) -> Option<Command> {
        self.table.command(id)
    }

    /// The number of the items of `command`, if it is in the menu.
    // For the tests, which look at items by their numbers.
    #[cfg(test)]
    pub fn id(&self, command: Command) -> Option<u16> {
        self.table.id(command)
    }

    pub(super) fn handle(&self) -> HMENU {
        self.handle.0
    }

    /// Sets the state of the items of the menu that is about to open.
    pub(super) fn refresh(&self, opening: HMENU, state: &mut dyn FnMut(Command) -> Option<State>) {
        if let Some(items) = self.menus.iter().find(|items| items.menu == opening) {
            items.apply(state);
        }
    }

    /// For a bar that was destroyed with its window.
    pub(super) fn forget(self) {
        self.handle.release();
    }
}

/// A popup (context) menu, ready to be shown.
///
/// Showing it runs a modal loop of the system, during which the application is
/// called back to draw. So it may only be shown while the application is not
/// borrowed: build the menu and take the [`PopupAnchor`] of the window (which
/// is done with the application at hand), let go of the application, then
/// [`PopupMenu::show`].
pub struct PopupMenu {
    handle: Handle,
    table: Table,
}

impl PopupMenu {
    /// A menu of `items`, greyed and checked as `state` says.
    pub fn build(
        items: &[MenuItem],
        info: impl Fn(Command) -> Option<&'static Info>,
        shortcut: impl Fn(Command) -> Option<String>,
        state: impl FnMut(Command) -> State,
    ) -> Result<Self, String> {
        let handle = Handle::popup()?;
        let mut builder = Builder::new(&info, &shortcut);
        builder.fill(handle.0, items)?;
        Ok(Self::finish(handle, builder, state))
    }

    /// The menus of the bar as submenus of one popup, for a window whose bar is
    /// hidden.
    pub fn of_menus(
        menus: &[Menu],
        info: impl Fn(Command) -> Option<&'static Info>,
        shortcut: impl Fn(Command) -> Option<String>,
        state: impl FnMut(Command) -> State,
    ) -> Result<Self, String> {
        let handle = Handle::popup()?;
        let mut builder = Builder::new(&info, &shortcut);
        for menu in menus {
            builder.submenu(handle.0, menu.title, menu.items)?;
        }
        Ok(Self::finish(handle, builder, state))
    }

    fn finish(
        handle: Handle,
        builder: Builder<'_>,
        mut state: impl FnMut(Command) -> State,
    ) -> Self {
        for items in &builder.menus {
            items.apply(&mut |command| Some(state(command)));
        }
        Self {
            handle,
            table: builder.table,
        }
    }

    // For the tests, as that of the bar.
    #[cfg(test)]
    pub fn command(&self, id: u16) -> Option<Command> {
        self.table.command(id)
    }

    #[cfg(test)]
    pub fn id(&self, command: Command) -> Option<u16> {
        self.table.id(command)
    }

    /// Shows the menu at `at`, in screen coordinates (see
    /// [`Window::screen_point`](crate::win32::window::Window::screen_point)),
    /// and returns what was chosen. `app` is only looked at: the call is
    /// refused while it is borrowed. Nothing is shown for an unattended window,
    /// for one that has been destroyed in the meantime, or for one that is not
    /// in the foreground: the menu would take the mouse from whatever the user
    /// is doing.
    pub fn show<A>(
        self,
        anchor: PopupAnchor,
        at: (i32, i32),
        app: &RefCell<A>,
    ) -> Result<Option<Command>, String> {
        if app.try_borrow_mut().is_err() {
            return Err("a menu cannot open while the application is in use".to_owned());
        }
        let Some(owner) = anchor.owner() else {
            return Ok(None);
        };
        let flags = TPM_RETURNCMD | TPM_RIGHTBUTTON | TPM_LEFTALIGN | TPM_TOPALIGN;
        // SAFETY: our own menu and window; no rectangle is passed.
        let chosen = unsafe { TrackPopupMenuEx(self.handle.0, flags.0, at.0, at.1, owner, None) };
        // Zero stands for "nothing chosen".
        Ok(u16::try_from(chosen.0)
            .ok()
            .and_then(|id| self.table.command(id)))
    }
}

#[cfg(test)]
pub(super) mod tests {
    use windows::Win32::UI::WindowsAndMessaging::{
        GetMenuItemCount, GetMenuItemInfoW, GetSubMenu, IsMenu, MENUITEMINFOW, MFS_CHECKED,
        MFS_GRAYED, MFT_SEPARATOR, MIIM_FTYPE, MIIM_ID, MIIM_STATE, MIIM_STRING, MIIM_SUBMENU,
    };
    use windows::core::PWSTR;

    use super::*;
    use crate::win32::window::Window;

    const EDIT: &[MenuItem] = &[
        MenuItem::Command(Command::Copy),
        MenuItem::Command(Command::Paste),
        MenuItem::Separator,
        MenuItem::Submenu(
            "&Scroll",
            &[
                MenuItem::Command(Command::ScrollTop),
                MenuItem::Command(Command::ScrollBottom),
            ],
        ),
    ];
    const VIEW: &[MenuItem] = &[
        MenuItem::Command(Command::TabGo(2)),
        MenuItem::Command(Command::TabGo(3)),
        MenuItem::Command(Command::Copy),
    ];
    pub(in crate::win32) const MENUS: &[Menu] = &[
        Menu {
            title: "&Edit",
            items: EDIT,
        },
        Menu {
            title: "&View",
            items: VIEW,
        },
    ];

    static COPY: Info = Info {
        id: "copy",
        label: "&Copy",
        defaults: &[],
    };
    static PASTE: Info = Info {
        id: "paste",
        label: "Paste",
        defaults: &[],
    };

    pub(in crate::win32) fn info(command: Command) -> Option<&'static Info> {
        match command {
            Command::Copy => Some(&COPY),
            Command::Paste => Some(&PASTE),
            _ => None,
        }
    }

    pub(in crate::win32) fn shortcut(command: Command) -> Option<String> {
        match command {
            Command::Copy => Some("Ctrl+Shift+C".to_owned()),
            Command::Paste => Some(String::new()),
            _ => None,
        }
    }

    /// What the system says about one item.
    #[derive(Debug)]
    pub(in crate::win32) struct Item {
        pub text: String,
        pub id: u32,
        pub greyed: bool,
        pub checked: bool,
        pub separator: bool,
        pub submenu: HMENU,
    }

    pub(in crate::win32) fn item(menu: HMENU, position: u32) -> Item {
        let mut text = [0u16; 128];
        let mut info = MENUITEMINFOW {
            cbSize: size_of::<MENUITEMINFOW>() as u32,
            fMask: MIIM_STRING | MIIM_ID | MIIM_STATE | MIIM_FTYPE | MIIM_SUBMENU,
            dwTypeData: PWSTR(text.as_mut_ptr()),
            cch: text.len() as u32,
            ..Default::default()
        };
        // SAFETY: `info` and the buffer it points to live for the call.
        unsafe { GetMenuItemInfoW(menu, position, true, &mut info) }.expect("an item");
        let length = text.iter().position(|&unit| unit == 0).unwrap_or(0);
        Item {
            text: String::from_utf16_lossy(&text[..length]),
            id: info.wID,
            greyed: info.fState.0 & MFS_GRAYED.0 != 0,
            checked: info.fState.0 & MFS_CHECKED.0 != 0,
            separator: info.fType.0 & MFT_SEPARATOR.0 != 0,
            submenu: info.hSubMenu,
        }
    }

    pub(in crate::win32) fn count(menu: HMENU) -> i32 {
        // SAFETY: a query; the system checks the handle.
        unsafe { GetMenuItemCount(Some(menu)) }
    }

    pub(in crate::win32) fn submenu(menu: HMENU, position: i32) -> HMENU {
        // SAFETY: as above.
        unsafe { GetSubMenu(menu, position) }
    }

    pub(in crate::win32) fn exists(menu: HMENU) -> bool {
        // SAFETY: as above.
        unsafe { IsMenu(menu) }.as_bool()
    }

    #[test]
    fn a_bar_has_the_described_menus_and_items() {
        let bar = MenuBar::build(MENUS, info, shortcut).expect("menu");
        let root = bar.handle();
        assert_eq!(count(root), 2);
        assert_eq!(item(root, 0).text, "&Edit");
        assert_eq!(item(root, 1).text, "&View");

        let edit = submenu(root, 0);
        assert_eq!(count(edit), 4);
        assert_eq!(item(edit, 0).text, "&Copy\tCtrl+Shift+C");
        assert_eq!(item(edit, 1).text, "Paste", "an empty shortcut");
        assert!(item(edit, 2).separator);
        assert_eq!(item(edit, 3).text, "&Scroll");
        let scroll = item(edit, 3).submenu;
        assert_eq!(count(scroll), 2);
        assert_eq!(item(scroll, 0).text, "ScrollTop", "no row in the table");

        let view = submenu(root, 1);
        assert_eq!(count(view), 3);
        assert_eq!(item(view, 0).text, "TabGo(2)");

        // Numbers and commands, both ways.
        for (menu, position, command) in [
            (edit, 0, Command::Copy),
            (edit, 1, Command::Paste),
            (scroll, 1, Command::ScrollBottom),
            (view, 0, Command::TabGo(2)),
            (view, 1, Command::TabGo(3)),
            // In two places, one number.
            (view, 2, Command::Copy),
        ] {
            let id = u16::try_from(item(menu, position).id).expect("a number");
            assert_eq!(bar.command(id), Some(command));
            assert_eq!(bar.id(command), Some(id));
        }
        assert_eq!(bar.command(0), None);
        assert_eq!(bar.command(u16::MAX), None);
        assert_eq!(bar.id(Command::WindowNew), None);
    }

    #[test]
    fn dropping_a_bar_destroys_its_menus() {
        let bar = MenuBar::build(MENUS, info, shortcut).expect("menu");
        let root = bar.handle();
        let scroll = item(submenu(root, 0), 3).submenu;
        assert!(exists(root) && exists(scroll));
        drop(bar);
        assert!(!exists(root) && !exists(scroll));
    }

    #[test]
    fn the_state_of_a_popup_is_set_when_it_is_built() {
        let state = |command| State {
            enabled: command != Command::Paste,
            checked: command == Command::ScrollTop,
        };
        let popup = PopupMenu::build(EDIT, info, shortcut, state).expect("menu");
        let root = popup.handle.0;
        assert_eq!(count(root), 4);
        assert!(!item(root, 0).greyed);
        assert!(item(root, 1).greyed);
        let scroll = item(root, 3).submenu;
        assert!(item(scroll, 0).checked);
        assert!(!item(scroll, 1).checked);
        let id = popup.id(Command::Paste).expect("in the menu");
        assert_eq!(popup.command(id), Some(Command::Paste));

        let all = PopupMenu::of_menus(MENUS, info, shortcut, state).expect("menu");
        let root = all.handle.0;
        assert_eq!(count(root), 2);
        assert_eq!(item(root, 1).text, "&View");
        assert!(item(submenu(root, 0), 1).greyed);
    }

    #[test]
    fn a_popup_is_refused_while_the_application_is_borrowed() {
        std::thread::spawn(|| {
            let class = crate::win32::window::Class::register().expect("class");
            let options = crate::win32::window::WindowOptions {
                activate: false,
                oversize: false,
            };
            let window = Window::create(&class, options).expect("window");
            // As in the program: the window lives inside the application.
            let app = RefCell::new(Some(window));
            let popup =
                || PopupMenu::build(EDIT, info, shortcut, |_| State::default()).expect("menu");
            let borrowed = app.borrow_mut();
            let anchor = borrowed.as_ref().map(Window::popup_anchor).expect("window");
            assert!(popup().show(anchor, (0, 0), &app).is_err());
            drop(borrowed);
            // Unattended: nothing opens, so this returns at once.
            assert_eq!(popup().show(anchor, (0, 0), &app), Ok(None));
            // A window that is gone, even if it might have opened menus.
            app.borrow_mut().take();
            let gone = PopupAnchor {
                activate: true,
                ..anchor
            };
            assert_eq!(gone.owner(), None);
            assert_eq!(popup().show(gone, (0, 0), &app), Ok(None));
        })
        .join()
        .expect("the test thread");
    }

    #[test]
    fn numbers_run_out_instead_of_reaching_the_system_menu() {
        let mut table = Table(vec![Command::Copy; usize::from(LAST_ID - FIRST_ID)]);
        assert_eq!(table.assign(Command::Paste), Ok(LAST_ID));
        assert!(table.assign(Command::WindowNew).is_err());
    }
}
