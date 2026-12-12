use super::*;
use ksni::{Tray, TrayMethods, menu::*};

// Drop the last sender on destroy. All D-Bus calls, including shutdown,
// are serialized off the GPUI event loop.
pub(super) type Icon = mpsc::UnboundedSender<Spec>;

pub(super) fn update(trays: &mut Trays, id: u64, spec: Spec) {
    if let Some(icon) = trays.icons.get(&id) {
        let _ = icon.unbounded_send(spec);
        return;
    }
    let (tx, mut rx) = mpsc::unbounded();
    trays.icons.insert(id, tx);
    let events = trays.events.clone();
    std::thread::spawn(move || {
        futures::executor::block_on(async move {
            // The pixmap is prepared once: the spec's icon is fixed for the tray's life.
            // A missing icon no longer forfeits the tray; the item spawns without one.
            let mut icon_name = spec.icon.clone();
            let mut pixmaps = Vec::new();
            let path = std::path::Path::new(&spec.icon);
            if path.is_file() || path.is_absolute() || path.components().count() > 1 {
                match pixels(&spec.icon) {
                    Ok(rgba) => {
                        icon_name.clear();
                        pixmaps.push(pixmap(rgba));
                    }
                    Err(err) => {
                        eprintln!("[gpuijs tray] icon load failed for {:?}: {err}", spec.icon);
                    }
                }
            }
            let mut cur = spec;
            let mut backoff = std::time::Duration::from_millis(500);
            let mut unavailable_sent = false;
            loop {
                // `spawn` consumes the item, so each attempt (or respawn after the panel
                // restarts) rebuilds it from the latest spec.
                let mut item = Indicator {
                    id,
                    spec: cur.clone(),
                    pixmaps: pixmaps.clone(),
                    events: events.clone(),
                };
                item.spec.icon = icon_name.clone();
                let handle = match item.spawn().await {
                    Ok(handle) => handle,
                    Err(err) => {
                        if !unavailable_sent {
                            eprintln!("[gpuijs tray] spawn failed: {err}; retrying in the background");
                            let _ = events.unbounded_send(Event::Available(id, false));
                            unavailable_sent = true;
                        }
                        // Apps commonly start before the panel does (login ordering), and a
                        // host can appear at any time: retry with capped backoff while still
                        // applying spec updates and noticing destroy.
                        let mut waited = 0u64;
                        let slice = backoff.as_millis() as u64;
                        while waited < slice {
                            std::thread::sleep(std::time::Duration::from_millis(100));
                            waited += 100;
                            loop {
                                use futures::channel::mpsc::TryRecvError;
                                match rx.try_recv() {
                                    Ok(next) => {
                                        cur.tooltip = next.tooltip;
                                        cur.items = next.items;
                                    }
                                    Err(TryRecvError::Closed) => return, // destroyed while waiting
                                    Err(TryRecvError::Empty) => break,   // empty for now; keep waiting
                                }
                            }
                        }
                        backoff = (backoff * 2).min(std::time::Duration::from_secs(10));
                        continue;
                    }
                };
                backoff = std::time::Duration::from_millis(500);
                if unavailable_sent {
                    unavailable_sent = false;
                }
                let _ = events.unbounded_send(Event::Available(id, true));
                let mut lost = false;
                while let Some(next) = rx.next().await {
                    cur.tooltip = next.tooltip.clone();
                    cur.items = next.items.clone();
                    if handle
                        .update(|item| {
                            item.spec.tooltip = next.tooltip;
                            item.spec.items = next.items;
                        })
                        .await
                        .is_none()
                    {
                        // The D-Bus connection or the registration died, typically a panel
                        // or watcher restart: respawn instead of giving up for good.
                        eprintln!("[gpuijs tray] connection lost; respawning");
                        let _ = events.unbounded_send(Event::Available(id, false));
                        unavailable_sent = true;
                        lost = true;
                        break;
                    }
                }
                if !lost {
                    handle.shutdown().await;
                    return;
                }
            }
        })
    });
}

fn pixmap(mut rgba: image::RgbaImage) -> ksni::Icon {
    for pixel in rgba.pixels_mut() {
        pixel.0.rotate_right(1); // StatusNotifierItem uses network-order ARGB.
    }
    ksni::Icon {
        width: rgba.width() as i32,
        height: rgba.height() as i32,
        data: rgba.into_raw(),
    }
}

struct Indicator {
    id: u64,
    spec: Spec,
    pixmaps: Vec<ksni::Icon>,
    events: mpsc::UnboundedSender<Event>,
}

impl Tray for Indicator {
    fn id(&self) -> String {
        format!("gpuijs-{}", self.id)
    }

    fn title(&self) -> String {
        self.spec.tooltip.clone()
    }

    fn tool_tip(&self) -> ksni::ToolTip {
        ksni::ToolTip {
            title: self.title(),
            ..Default::default()
        }
    }

    fn icon_name(&self) -> String {
        self.spec.icon.clone()
    }

    fn icon_pixmap(&self) -> Vec<ksni::Icon> {
        self.pixmaps.clone()
    }

    fn activate(&mut self, _: i32, _: i32) {
        let _ = self.events.unbounded_send(Event::Click(self.id));
    }

    fn watcher_offline(&self, _: ksni::OfflineReason) -> bool {
        let _ = self.events.unbounded_send(Event::Available(self.id, false));
        true
    }

    fn watcher_online(&self) {
        let _ = self.events.unbounded_send(Event::Available(self.id, true));
    }

    fn menu(&self) -> Vec<MenuItem<Self>> {
        menu(&self.spec.items)
    }
}

fn menu(items: &[Item]) -> Vec<MenuItem<Indicator>> {
    items
        .iter()
        .map(|item| {
            let label = item.label.replace('_', "__");
            let enabled = item.enabled;
            let command = item.id;
            let activate = Box::new(move |tray: &mut Indicator| {
                if enabled {
                    let _ = tray.events.unbounded_send(Event::Menu(tray.id, command));
                }
            });
            match item.kind.as_str() {
                "separator" => MenuItem::Separator,
                "submenu" => SubMenu {
                    label,
                    enabled,
                    submenu: menu(&item.submenu),
                    ..Default::default()
                }
                .into(),
                "checkbox" | "radio" => CheckmarkItem {
                    label,
                    enabled,
                    checked: item.checked,
                    activate,
                    ..Default::default()
                }
                .into(),
                _ => StandardItem {
                    label,
                    enabled,
                    activate,
                    ..Default::default()
                }
                .into(),
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn status_notifier_pixmap_uses_argb() {
        let rgba = image::RgbaImage::from_pixel(1, 1, image::Rgba([12, 34, 56, 78]));
        assert_eq!(pixmap(rgba).data, [78, 12, 34, 56]);
    }
}
