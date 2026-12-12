//! Native menu bars and popup menus. Each window owns a separate HMENU tree.
use crate::{Action, OwnedMenuItem};
use windows::{
    Win32::{
        Foundation::*,
        UI::{HiDpi::GetDpiForWindow, WindowsAndMessaging::*},
    },
    core::{HSTRING, PCWSTR, Result},
};

struct MenuHandle(HMENU);

impl Drop for MenuHandle {
    fn drop(&mut self) {
        unsafe {
            let _ = DestroyMenu(self.0);
        }
    }
}

impl MenuHandle {
    fn build(
        items: &[OwnedMenuItem],
        bar: bool,
        actions: &mut Vec<Box<dyn Action>>,
    ) -> Result<Self> {
        unsafe {
            let menu = Self(if bar {
                CreateMenu()?
            } else {
                CreatePopupMenu()?
            });
            for item in items {
                match item {
                    OwnedMenuItem::Separator => {
                        AppendMenuW(menu.0, MF_SEPARATOR, 0, PCWSTR::null())?
                    }
                    OwnedMenuItem::Submenu(sub) => {
                        let child = Self::build(&sub.items, false, actions)?;
                        let label = HSTRING::from(sub.name.replace('&', "&&"));
                        AppendMenuW(menu.0, MF_POPUP, child.0.0 as usize, &label)?;
                        std::mem::forget(child); // owned by parent
                    }
                    OwnedMenuItem::Action {
                        name,
                        action,
                        checked,
                        disabled,
                        ..
                    } => {
                        let mut flags = MF_STRING;
                        if *checked {
                            flags |= MF_CHECKED;
                        }
                        if *disabled {
                            flags |= MF_GRAYED;
                        }
                        let label = HSTRING::from(name.replace('&', "&&"));
                        actions.push(action.boxed_clone());
                        AppendMenuW(menu.0, flags, actions.len(), &label)?;
                    }
                    OwnedMenuItem::SystemMenu(_) => {} // macOS Services
                }
            }
            Ok(menu)
        }
    }
}

pub(super) fn set_bar(hwnd: HWND, items: &[OwnedMenuItem]) -> Result<Vec<Box<dyn Action>>> {
    let mut actions = Vec::new();
    let bar = if items.is_empty() {
        None
    } else {
        Some(MenuHandle::build(items, true, &mut actions)?)
    };
    unsafe {
        let previous = GetMenu(hwnd);
        SetMenu(hwnd, bar.as_ref().map(|menu| menu.0))?;
        std::mem::forget(bar); // owned by window until replaced
        if !previous.is_invalid() {
            drop(MenuHandle(previous));
        }
        DrawMenuBar(hwnd)?;
    }
    Ok(actions)
}

pub(super) fn popup(
    hwnd: HWND,
    items: &[OwnedMenuItem],
    at: Option<(f64, f64)>,
) -> Result<Option<Box<dyn Action>>> {
    let mut actions = Vec::new();
    let popup = MenuHandle::build(items, false, &mut actions)?;
    unsafe {
        let mut pos = POINT::default();
        if let Some((x, y)) = at {
            let scale = GetDpiForWindow(hwnd) as f64 / 96.;
            pos.x = (x * scale).round() as i32;
            pos.y = (y * scale).round() as i32;
        } else {
            GetCursorPos(&mut pos)?;
        }
        let id = TrackPopupMenu(
            popup.0,
            TPM_RIGHTBUTTON | TPM_RETURNCMD,
            pos.x,
            pos.y,
            None,
            hwnd,
            None,
        )
        .0;
        Ok(if id > 0 {
            actions.into_iter().nth(id as usize - 1)
        } else {
            None
        })
    }
}
