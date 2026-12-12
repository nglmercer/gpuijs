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
            let mut item = Indicator {
                id,
                spec,
                pixmaps: Vec::new(),
                events: events.clone(),
            };
            let path = std::path::Path::new(&item.spec.icon);
            if path.is_file() || path.is_absolute() || path.components().count() > 1 {
                let Ok(rgba) = pixels(&item.spec.icon) else {
                    let _ = events.unbounded_send(Event::Available(id, false));
                    return;
                };
                item.spec.icon.clear();
                item.pixmaps.push(pixmap(rgba));
            }
            let Ok(handle) = item.spawn().await else {
                let _ = events.unbounded_send(Event::Available(id, false));
                return;
            };
            let _ = events.unbounded_send(Event::Available(id, true));
            while let Some(next) = rx.next().await {
                if handle
                    .update(|item| {
                        item.spec.tooltip = next.tooltip;
                        item.spec.items = next.items;
                    })
                    .await
                    .is_none()
                {
                    let _ = events.unbounded_send(Event::Available(id, false));
                    return;
                }
            }
            handle.shutdown().await;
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
