//! The icon of the program, which is among its resources, for its windows.

use std::sync::OnceLock;
use std::thread::JoinHandle;

use windows::Win32::Foundation::{HINSTANCE, HWND, LPARAM, WPARAM};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::WindowsAndMessaging::{
    DestroyIcon, GetSystemMetrics, HICON, ICON_BIG, ICON_SMALL, IMAGE_ICON, LR_DEFAULTCOLOR,
    LoadImageW, SM_CXICON, SM_CXSMICON, SM_CYICON, SM_CYSMICON, SYSTEM_METRICS_INDEX, SendMessageW,
    WM_SETICON, WNDCLASSEXW,
};
use windows::core::PCWSTR;

use crate::win32::window::Window;

/// The number of the icon group among the resources, as the build script
/// writes it.
const GROUP: u16 = 1;

/// An icon of our own, destroyed when dropped.
struct Icon(HICON);

// SAFETY: an icon is an object of the process, not of the thread that loaded
// it: any thread may use and destroy it.
unsafe impl Send for Icon {}

// SAFETY: the handle is only read, to name the icon to the system.
unsafe impl Sync for Icon {}

impl Icon {
    /// The frame of the program's icon for the size the system names with the
    /// two metrics, scaled from the nearest one if there is none of that size.
    fn load(
        instance: HINSTANCE,
        width: SYSTEM_METRICS_INDEX,
        height: SYSTEM_METRICS_INDEX,
    ) -> Option<Self> {
        // SAFETY: the metrics are constants; the name is the number of a
        // resource in the form of a pointer, which the call does not read
        // from. Without `LR_SHARED` the icon is the caller's, to destroy.
        let loaded = unsafe {
            LoadImageW(
                Some(instance),
                PCWSTR(usize::from(GROUP) as *const u16),
                IMAGE_ICON,
                GetSystemMetrics(width),
                GetSystemMetrics(height),
                LR_DEFAULTCOLOR,
            )
        };
        loaded.ok().map(|handle| Self(HICON(handle.0)))
    }
}

impl Drop for Icon {
    fn drop(&mut self) {
        // SAFETY: an icon that `load` made and nothing else destroys. There is
        // nothing to do about a failure.
        let _ = unsafe { DestroyIcon(self.0) };
    }
}

fn handle(icon: &Option<Icon>) -> HICON {
    icon.as_ref().map(|icon| icon.0).unwrap_or_default()
}

/// The big and the small icon of a window, or of a window class.
pub(super) struct ClassIcons {
    big: Option<Icon>,
    small: Option<Icon>,
}

impl ClassIcons {
    /// A program without the resource has none; its windows look as windows
    /// without an icon do.
    pub(super) fn load(instance: HINSTANCE) -> Self {
        Self {
            big: Icon::load(instance, SM_CXICON, SM_CYICON),
            small: Icon::load(instance, SM_CXSMICON, SM_CYSMICON),
        }
    }

    /// For a class that is about to be registered; see
    /// [`ClassIcons::give_to_class`].
    pub(super) fn put_into(&self, class: &mut WNDCLASSEXW) {
        class.hIcon = handle(&self.big);
        class.hIconSm = handle(&self.small);
    }

    /// Gives the icons to `hwnd`, a window of this thread, for its title bar
    /// and the task bar. They stay ours.
    fn give_to(&self, hwnd: HWND) {
        for (which, icon) in [(ICON_BIG, &self.big), (ICON_SMALL, &self.small)] {
            let Some(icon) = icon else {
                continue;
            };
            let (which, icon) = (WPARAM(which as usize), LPARAM(icon.0.0 as isize));
            // SAFETY: our own window, on its thread; the icon is not destroyed
            // as long as the process runs.
            unsafe {
                SendMessageW(hwnd, WM_SETICON, Some(which), Some(icon));
            }
        }
    }

    /// Leaves the icons to the class that was registered with them. A class is
    /// never unregistered, so they stay as long as the process does. A class
    /// that was not registered drops them.
    pub(super) fn give_to_class(self) {
        std::mem::forget(self);
    }
}

/// The icons of the windows of the program, loaded once and kept as long as
/// the process runs.
static LOADED: OnceLock<ClassIcons> = OnceLock::new();

/// Gives `hwnd`, a window of this thread, the icons of the program if they are
/// loaded. Each window gets them itself: a change to the class would wait for
/// every window of the class, those of other threads too.
pub(super) fn give(hwnd: HWND) {
    if let Some(icons) = LOADED.get() {
        icons.give_to(hwnd);
    }
}

/// The icons while they are loaded beside the start of the program, which must
/// not wait for them: the system takes milliseconds over each one.
pub struct LoadingIcons(Option<JoinHandle<()>>);

impl LoadingIcons {
    /// Starts a thread that loads both icons and ends, unless they are loaded
    /// already. One that cannot be started leaves the windows without them.
    pub fn start() -> Self {
        if LOADED.get().is_some() {
            return Self(None);
        }
        let load = || {
            // SAFETY: the module of the running program.
            if let Ok(module) = unsafe { GetModuleHandleW(None) } {
                // Of two starts at once the icons of one stay; those of the
                // other are destroyed.
                let _ = LOADED.set(ClassIcons::load(HINSTANCE::from(module)));
            }
        };
        let thread = std::thread::Builder::new().name("icons".to_owned());
        Self(thread.spawn(load).ok())
    }

    /// Gives the icons to `window`, waiting for them if they are not there
    /// yet. The windows made after this get them as they are made.
    pub fn give_to(self, window: &Window) {
        if let Some(thread) = self.0 {
            let _ = thread.join();
        }
        give(window.hwnd());
    }
}

/// The writer of the build script, for the test of what it wrote.
#[cfg(test)]
#[path = "../../ico_res.rs"]
mod ico_res;

#[cfg(test)]
mod tests {
    use windows::Win32::Foundation::HMODULE;
    use windows::Win32::System::LibraryLoader::{
        FindResourceW, GetModuleHandleW, LoadResource, LockResource, SizeofResource,
    };
    use windows::Win32::UI::WindowsAndMessaging::{RT_GROUP_ICON, RT_ICON};

    use super::*;

    const ICO: &[u8] = include_bytes!("../../assets/t3k.ico");
    const SIDES: [u32; 10] = [16, 20, 24, 32, 40, 48, 64, 96, 128, 256];

    /// The bytes of a resource of the running program.
    fn resource(kind: PCWSTR, number: u16) -> Option<Vec<u8>> {
        // SAFETY: the module is that of the program, the names are numbers, and
        // the pointer and length of a loaded resource stay valid as long as the
        // module does; the bytes are copied out.
        unsafe {
            let module = HMODULE(GetModuleHandleW(None).ok()?.0);
            let name = PCWSTR(usize::from(number) as *const u16);
            let found = FindResourceW(Some(module), name, kind);
            if found.is_invalid() {
                return None;
            }
            let loaded = LoadResource(Some(module), found).ok()?;
            let data = LockResource(loaded).cast::<u8>();
            let length = SizeofResource(Some(module), found) as usize;
            (!data.is_null()).then(|| std::slice::from_raw_parts(data, length).to_vec())
        }
    }

    #[test]
    fn the_icon_file_holds_every_size() {
        let frames = ico_res::frames(ICO).expect("an icon");
        let sides: Vec<_> = frames
            .iter()
            .map(|frame| (frame.width, frame.height))
            .collect();
        assert_eq!(sides, SIDES.map(|side| (side, side)));
        // The sizes a window asks for at a start, up to a scale of 300 %, are
        // plain bitmaps, which the system reads without loading its picture
        // decoder; only the large ones are compressed.
        for frame in frames {
            let plain = frame.data.starts_with(&40u32.to_le_bytes());
            let png = frame.data.starts_with(b"\x89PNG");
            assert!(
                if frame.width <= 96 { plain } else { png },
                "{}",
                frame.width
            );
        }
    }

    #[test]
    fn a_resource_file_has_an_empty_first_entry_and_aligned_entries() {
        let res = ico_res::res_file(ICO, GROUP).expect("a resource file");
        let number = |at: usize| u32::from_le_bytes(res[at..at + 4].try_into().expect("four"));
        let mut at = 0;
        let mut entries = Vec::new();
        while at < res.len() {
            let (length, header) = (number(at) as usize, number(at + 4) as usize);
            assert_eq!(header, 32);
            entries.push((number(at + 8) >> 16, number(at + 12) >> 16, length));
            at = (at + header + length).next_multiple_of(4);
        }
        assert_eq!(at, res.len());
        let frames = ico_res::frames(ICO).expect("an icon");
        let mut expected = vec![(0, 0, 0)];
        expected.extend(
            (1..)
                .zip(&frames)
                .map(|(id, frame)| (3, id, frame.data.len())),
        );
        expected.push((14, u32::from(GROUP), 6 + 14 * frames.len()));
        assert_eq!(entries, expected);
    }

    #[test]
    fn what_is_no_icon_file_is_refused() {
        for (bytes, why) in [
            (&[][..], "cut short"),
            (&[1, 0, 1, 0, 1, 0], "not an icon"),
            (&[0, 0, 2, 0, 1, 0], "not an icon"),
            (&[0, 0, 1, 0, 0, 0], "no picture"),
            (&[0, 0, 1, 0, 1, 0, 16, 16], "cut short"),
            (&ICO[..200], "cut short"),
        ] {
            let error = ico_res::res_file(bytes, GROUP).expect_err("refused");
            assert!(error.contains(why), "{error}");
        }
        // One picture of no bytes, and one that starts in the list of them.
        let entry = |length: u32, offset: u32| {
            let mut file = vec![0, 0, 1, 0, 1, 0, 16, 16, 0, 0, 1, 0, 32, 0];
            file.extend(length.to_le_bytes());
            file.extend(offset.to_le_bytes());
            file.extend([0; 8]);
            file
        };
        for (file, why) in [
            (entry(0, 22), "empty picture"),
            (entry(8, 21), "inside its list"),
            (entry(8, 0), "inside its list"),
        ] {
            let error = ico_res::res_file(&file, GROUP).expect_err("refused");
            assert!(error.contains(why), "{error}");
        }
        assert!(ico_res::res_file(&entry(8, 22), GROUP).is_ok());
    }

    /// The build links the resource into the programs of the package, this one
    /// included.
    #[test]
    fn the_program_holds_the_group_and_every_frame() {
        let group = resource(RT_GROUP_ICON, GROUP).expect("the group");
        let frames = ico_res::frames(ICO).expect("an icon");
        assert_eq!(group.len(), 6 + 14 * frames.len());
        assert_eq!(group[..4], [0, 0, 1, 0]);
        for (entry, frame) in group[6..].as_chunks::<14>().0.iter().zip(&frames) {
            assert_eq!(&entry[..12], frame.entry);
            let id = u16::from_le_bytes([entry[12], entry[13]]);
            assert_eq!(resource(RT_ICON, id).as_deref(), Some(frame.data));
        }
    }

    #[test]
    fn the_icons_of_a_class_load() {
        // SAFETY: the module of the running program.
        let module = unsafe { GetModuleHandleW(None) }.expect("the module");
        let icons = ClassIcons::load(HINSTANCE::from(module));
        let mut class = WNDCLASSEXW::default();
        icons.put_into(&mut class);
        assert!(!class.hIcon.is_invalid() && !class.hIconSm.is_invalid());
        assert_ne!(class.hIcon, class.hIconSm);
    }
}
