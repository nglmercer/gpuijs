//! Windows toasts for an unpackaged desktop app. WinRT callbacks can run on any thread,
//! so only send the result through the channel. GPUI and the JS bridge stay on the UI thread.
use super::{Spec, escape_markup};
use crate::{render::Bridge, tree::HTML};
use ::windows::{
    Data::Xml::Dom::XmlDocument,
    Foundation::TypedEventHandler,
    UI::Notifications::{
        ToastDismissalReason, ToastDismissedEventArgs, ToastNotification, ToastNotificationManager,
        ToastNotifier,
    },
    core::HSTRING,
};
use futures::{StreamExt, channel::mpsc};
use gpui::{AnyWindowHandle, App, Window};
use serde_json::json;
use std::{
    cell::RefCell,
    collections::HashMap,
    hash::{DefaultHasher, Hash, Hasher},
};

struct Live {
    notifier: ToastNotifier,
    toast: ToastNotification,
    tag: String,
}

thread_local! {
    static LIVE: RefCell<HashMap<u64, Live>> = RefCell::default();
}

fn identifier(name: &str) -> String {
    let mut hash = DefaultHasher::new();
    name.hash(&mut hash);
    format!("{:016x}", hash.finish())
}

fn toast_xml(spec: &Spec) -> String {
    let audio = if spec.silent {
        r#"<audio silent="true"/>"#
    } else {
        ""
    };
    let icon = if std::path::Path::new(&spec.icon).is_absolute() {
        format!(
            r#"<image placement="appLogoOverride" src="file:///{}"/>"#,
            escape_markup(&spec.icon.replace('\\', "/"))
        )
    } else {
        String::new()
    };
    format!(
        r#"<toast><visual><binding template="ToastGeneric"><text>{}</text><text>{}</text>{icon}</binding></visual>{audio}</toast>"#,
        escape_markup(&spec.title),
        escape_markup(&spec.body)
    )
}

pub(super) fn close(nid: u64) {
    if let Some(entry) = LIVE.with(|live| live.borrow_mut().remove(&nid)) {
        let _ = entry.notifier.Hide(&entry.toast);
    }
}

pub(super) fn show(
    req: u64,
    nid: u64,
    spec: Spec,
    window: Option<AnyWindowHandle>,
    bridge: &Bridge,
    cx: &mut App,
) -> anyhow::Result<()> {
    let app_id = format!("Gpuijs.{}", identifier(&spec.app_name));
    let key = windows_registry::CURRENT_USER
        .create(format!(r"Software\Classes\AppUserModelId\{app_id}"))?;
    key.set_string("DisplayName", &spec.app_name)?;
    let notifier = ToastNotificationManager::CreateToastNotifierWithId(&HSTRING::from(app_id))?;
    let doc = XmlDocument::new()?;
    doc.LoadXml(&HSTRING::from(toast_xml(&spec)))?;
    let toast = ToastNotification::CreateToastNotification(&doc)?;
    if !spec.tag.is_empty() {
        toast.SetTag(&HSTRING::from(identifier(&spec.tag)))?;
    }
    let (tx, mut rx) = mpsc::unbounded();
    let clicked = tx.clone();
    toast.Activated(&TypedEventHandler::new(move |_, _| {
        let _ = clicked.unbounded_send(("click", 2));
        Ok(())
    }))?;
    let dismissed = tx.clone();
    toast.Dismissed(&TypedEventHandler::<
        ToastNotification,
        ToastDismissedEventArgs,
    >::new(move |_, args| {
        let reason = match args.ok()?.Reason()? {
            ToastDismissalReason::TimedOut => 1,
            ToastDismissalReason::ApplicationHidden => 3,
            _ => 2,
        };
        let _ = dismissed.unbounded_send(("close", reason));
        Ok(())
    }))?;
    toast.Failed(&TypedEventHandler::new(move |_, _| {
        let _ = tx.unbounded_send(("error", 0));
        Ok(())
    }))?;
    notifier.Show(&toast)?;
    let displaced = LIVE.with(|live| {
        let mut live = live.borrow_mut();
        let replaced = live
            .iter()
            .find(|(_, entry)| !spec.tag.is_empty() && entry.tag == spec.tag)
            .map(|(&id, _)| id);
        if let Some(id) = replaced {
            live.remove(&id);
        }
        live.insert(
            nid,
            Live {
                notifier,
                toast,
                tag: spec.tag,
            },
        );
        replaced
    });
    if let Some(old) = displaced {
        bridge.event(
            HTML,
            "notification",
            json!({"nid":old,"name":"close","replaced":true}),
        );
    }
    bridge.event(
        HTML,
        "notification",
        json!({"req":req,"nid":nid,"nativeId":nid}),
    );
    let bridge = bridge.clone();
    cx.spawn(async move |cx| {
        let Some((name, reason)) = rx.next().await else {
            return;
        };
        if LIVE.with(|live| live.borrow_mut().remove(&nid)).is_none() {
            return;
        }
        if name == "click" {
            let _ = cx.update(|cx| match window {
                Some(handle) => {
                    let _ = handle.update(cx, |_, window: &mut Window, _| window.activate_window());
                }
                None => cx.activate(true),
            });
            bridge.event(
                HTML,
                "notification",
                json!({"nid":nid,"name":"click","action":"default"}),
            );
        }
        let name = if name == "error" { "error" } else { "close" };
        bridge.event(
            HTML,
            "notification",
            json!({"nid":nid,"name":name,"reason":reason}),
        );
    })
    .detach();
    Ok(())
}

#[test]
fn toast_text_is_literal_and_respects_silent() {
    let xml = toast_xml(&Spec {
        title: "<title>".into(),
        body: "a & b".into(),
        silent: true,
        ..Default::default()
    });
    assert!(xml.contains("<text>&lt;title&gt;</text><text>a &amp; b</text>"));
    assert!(xml.contains(r#"<audio silent="true"/>"#));
}
