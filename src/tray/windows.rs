// The hidden top-level owner receives both Shell_NotifyIcon callbacks and
// TaskbarCreated after Explorer restarts. There is no dependency on a visible
// app window or on the shell supporting Shell_NotifyIconGetRect.
use super::*;
use std::{rc::Rc, sync::OnceLock};
use windows::{
    Win32::{
        Foundation::{HWND, LPARAM, LRESULT, POINT, WPARAM},
        UI::{Shell::*, WindowsAndMessaging::*},
    },
    core::{HSTRING, PCWSTR, w},
};

static EVENTS: OnceLock<mpsc::UnboundedSender<Event>> = OnceLock::new();
static RESTART: OnceLock<u32> = OnceLock::new();
const CALLBACK: u32 = WM_APP + 1;

pub(super) fn listen(events: mpsc::UnboundedSender<Event>) {
    let _ = EVENTS.set(events);
    let _ = RESTART.set(unsafe { RegisterWindowMessageW(w!("TaskbarCreated")) });
}

// No pointers to Rust objects cross the native callback boundary. GPUI looks
// up the tray by ID after this callback returns.
unsafe extern "system" fn callback(
    hwnd: HWND,
    message: u32,
    w: WPARAM,
    l: LPARAM,
    id: usize,
    _: usize,
) -> LRESULT {
    let event = match message {
        CALLBACK if l.0 as u32 == WM_LBUTTONUP => Event::Click(id as u64),
        CALLBACK if l.0 as u32 == WM_RBUTTONUP => Event::Popup(id as u64),
        msg if msg != 0 && Some(&msg) == RESTART.get() => Event::Restart(id as u64),
        _ => return unsafe { DefSubclassProc(hwnd, message, w, l) },
    };
    if let Some(events) = EVENTS.get() {
        let _ = events.unbounded_send(event);
    }
    LRESULT(0)
}

pub(super) type Icon = Rc<Owner>;

pub(super) struct Owner {
    id: u64,
    data: NOTIFYICONDATAW,
    items: Vec<Item>,
}

impl Drop for Owner {
    fn drop(&mut self) {
        unsafe {
            let _ = Shell_NotifyIconW(NIM_DELETE, &self.data);
            let _ = RemoveWindowSubclass(self.data.hWnd, Some(callback), self.id as usize);
            let _ = DestroyWindow(self.data.hWnd);
            let _ = DestroyIcon(self.data.hIcon);
        }
    }
}

impl Owner {
    fn new(id: u64, path: &str) -> anyhow::Result<Self> {
        unsafe {
            let icon = if path.to_ascii_lowercase().ends_with(".ico") {
                HICON(
                    LoadImageW(
                        None,
                        &HSTRING::from(path),
                        IMAGE_ICON,
                        0,
                        0,
                        LR_LOADFROMFILE | LR_DEFAULTSIZE,
                    )?
                    .0,
                )
            } else {
                let png = std::fs::read(path)?;
                anyhow::ensure!(png.starts_with(b"\x89PNG\r\n\x1a\n"), "expected PNG");
                CreateIconFromResourceEx(&png, true, 0x30000, 32, 32, LR_DEFAULTCOLOR)?
            };
            let mut owner = Self {
                id,
                items: Vec::new(),
                data: NOTIFYICONDATAW {
                    cbSize: size_of::<NOTIFYICONDATAW>() as u32,
                    uID: 1,
                    uFlags: NIF_ICON | NIF_MESSAGE | NIF_TIP,
                    uCallbackMessage: CALLBACK,
                    hIcon: icon,
                    ..Default::default()
                },
            };
            owner.data.hWnd = CreateWindowExW(
                WS_EX_TOOLWINDOW,
                w!("STATIC"),
                PCWSTR::null(),
                WS_POPUP,
                0,
                0,
                0,
                0,
                None,
                None,
                None,
                None,
            )?;
            SetWindowSubclass(owner.data.hWnd, Some(callback), id as usize, 0).ok()?;
            Ok(owner)
        }
    }

    pub(super) fn register(&self) -> bool {
        unsafe {
            Shell_NotifyIconW(NIM_ADD, &self.data).as_bool()
                // Explorer can still know the icon while its taskbar is being recreated;
                // then the add fails as a duplicate even though no visible icon survived.
                || Shell_NotifyIconW(NIM_MODIFY, &self.data).as_bool()
        }
    }

    pub(super) fn popup(&self) -> Option<u64> {
        if self.items.is_empty() {
            return None;
        }
        let menu = Popup::new(&self.items).ok()?;
        unsafe {
            let hwnd = self.data.hWnd;
            let mut point = POINT::default();
            GetCursorPos(&mut point).ok()?;
            let _ = SetForegroundWindow(hwnd);
            let command = TrackPopupMenu(
                menu.0,
                TPM_RIGHTBUTTON | TPM_RETURNCMD,
                point.x,
                point.y,
                None,
                hwnd,
                None,
            )
            .0;
            let _ = PostMessageW(Some(hwnd), WM_NULL, WPARAM(0), LPARAM(0));
            (command > 0).then_some(command as u64)
        }
    }
}

pub(super) fn update(trays: &mut Trays, id: u64, spec: Spec) {
    use std::collections::hash_map::Entry;
    let (icon, new) = match trays.icons.entry(id) {
        Entry::Occupied(entry) => (entry.into_mut(), false),
        Entry::Vacant(entry) => {
            let Ok(icon) = Owner::new(id, &spec.icon) else {
                let _ = trays.events.unbounded_send(Event::Available(id, false));
                return;
            };
            (entry.insert(Rc::new(icon)), true)
        }
    };
    // The popup runs on this same thread after the GPUI update has returned.
    let Some(owner) = Rc::get_mut(icon) else {
        return;
    };
    owner.items = spec.items;
    owner.data.szTip = [0; 128];
    for (dest, src) in owner.data.szTip[..127]
        .iter_mut()
        .zip(spec.tooltip.encode_utf16())
    {
        *dest = src;
    }
    let ready = (!new && unsafe { Shell_NotifyIconW(NIM_MODIFY, &owner.data).as_bool() })
        || owner.register();
    let _ = trays.events.unbounded_send(Event::Available(id, ready));
}

struct Popup(HMENU);

impl Drop for Popup {
    fn drop(&mut self) {
        unsafe {
            let _ = DestroyMenu(self.0);
        }
    }
}

impl Popup {
    fn new(items: &[Item]) -> windows::core::Result<Self> {
        unsafe {
            let menu = Self(CreatePopupMenu()?);
            for item in items {
                let label = HSTRING::from(item.label.replace('&', "&&"));
                let mut flags = MF_STRING;
                if item.checked {
                    flags |= MF_CHECKED;
                }
                if !item.enabled {
                    flags |= MF_GRAYED;
                }
                match item.kind.as_str() {
                    "separator" => AppendMenuW(menu.0, MF_SEPARATOR, 0, PCWSTR::null())?,
                    "submenu" => {
                        let sub = Self::new(&item.submenu)?;
                        AppendMenuW(menu.0, flags | MF_POPUP, sub.0.0 as usize, &label)?;
                        std::mem::forget(sub); // parent owns the submenu
                    }
                    _ => AppendMenuW(menu.0, flags, item.id as usize, &label)?,
                }
            }
            Ok(menu)
        }
    }
}
