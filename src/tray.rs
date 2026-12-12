//! A tray is app-scoped. Native callbacks send command IDs through the same
//! shell bridge as popup menus. Only JS owns the callbacks and window state.
use crate::{native::Item, render::Bridge, tree::HTML};
use gpui::App;
use serde::Deserialize;
use serde_json::json;

#[cfg(target_os = "linux")]
#[path = "tray/linux.rs"]
mod platform;
#[cfg(windows)]
#[path = "tray/windows.rs"]
mod platform;

#[derive(Clone, Debug, Deserialize)]
pub struct Spec {
    icon: String,
    tooltip: String,
    items: Vec<Item>,
}

#[cfg(any(target_os = "linux", windows))]
use futures::{StreamExt, channel::mpsc};
#[cfg(any(target_os = "linux", windows))]
use std::collections::HashMap;

#[cfg(any(target_os = "linux", windows))]
enum Event {
    Available(u64, bool),
    Click(u64),
    Menu(u64, u64),
    #[cfg(windows)]
    Popup(u64),
    #[cfg(windows)]
    Restart(u64),
}

#[cfg(any(target_os = "linux", windows))]
struct Trays {
    icons: HashMap<u64, platform::Icon>,
    events: mpsc::UnboundedSender<Event>,
}

#[cfg(any(target_os = "linux", windows))]
impl gpui::Global for Trays {}

#[cfg(any(target_os = "linux", windows))]
pub fn update(id: u64, state: Option<Spec>, bridge: &Bridge, cx: &mut App) {
    if !cx.has_global::<Trays>() {
        let (events, mut rx) = mpsc::unbounded();
        #[cfg(windows)]
        platform::listen(events.clone());
        cx.set_global(Trays {
            icons: HashMap::new(),
            events,
        });
        let bridge = bridge.clone();
        cx.spawn(async move |_cx| {
            while let Some(event) = rx.next().await {
                #[cfg(windows)]
                let event = match event {
                    Event::Popup(id) | Event::Restart(id) => {
                        let Ok(Some(owner)) =
                            _cx.read_global::<Trays, _>(|trays, _| trays.icons.get(&id).cloned())
                        else {
                            continue;
                        };
                        if matches!(event, Event::Popup(_)) {
                            let Some(item) = owner.popup() else { continue };
                            Event::Menu(id, item)
                        } else {
                            Event::Available(id, owner.register())
                        }
                    }
                    event => event,
                };
                match event {
                    #[cfg(windows)]
                    Event::Popup(_) | Event::Restart(_) => unreachable!(),
                    Event::Available(id, ready) => bridge.event(
                        HTML,
                        "tray",
                        json!({
                            "tray": id, "name": if ready { "ready" } else { "unavailable" }
                        }),
                    ),
                    Event::Click(id) => {
                        bridge.event(HTML, "tray", json!({"tray": id, "name": "click"}))
                    }
                    Event::Menu(id, item) => {
                        bridge.event(HTML, "menu", json!({"tray": id, "item": item}))
                    }
                }
            }
        })
        .detach();
    }
    let trays = cx.global_mut::<Trays>();
    if let Some(spec) = state {
        platform::update(trays, id, spec);
    } else {
        trays.icons.remove(&id);
    }
}

#[cfg(not(any(target_os = "linux", windows)))]
pub fn update(id: u64, _: Option<Spec>, bridge: &Bridge, _: &mut App) {
    bridge.event(HTML, "tray", json!({"tray": id, "name": "unavailable"}));
}

#[cfg(target_os = "linux")]
fn pixels(path: &str) -> image::ImageResult<image::RgbaImage> {
    // Bound the pixmap sent over D-Bus.
    let image = image::open(path)?;
    Ok(image.thumbnail(64, 64).to_rgba8())
}
