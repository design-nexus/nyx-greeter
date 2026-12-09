//! `org.gnome.keyring.SystemPrompter` on the session D-Bus (`/org/gnome/keyring/Prompter`).
//! Replaces `gcr-prompter` so `oo7-daemon` (when a keyring needs unlocking or creation)
//! shows a Nyx-themed GTK4 layer-shell card instead of GNOME's GTK3 dialog.

use crate::dialog;
use crate::secret_exchange::Exchange;
use gtk::gdk;
use gtk::gio;
use gtk::glib;
use gtk::prelude::*;
use std::cell::RefCell;
use std::collections::{HashMap, VecDeque};

const BUS_NAME: &str = "org.gnome.keyring.SystemPrompter";
const OBJ_PATH: &str = "/org/gnome/keyring/Prompter";
const PROMPTER_IFACE: &str = "org.gnome.keyring.internal.Prompter";
const CALLBACK_IFACE: &str = "org.gnome.keyring.internal.Prompter.Callback";

const XML: &str = r#"<node>
  <interface name="org.gnome.keyring.internal.Prompter">
    <method name="BeginPrompting">
      <arg type="o" name="callback" direction="in"/>
    </method>
    <method name="PerformPrompt">
      <arg type="o" name="callback" direction="in"/>
      <arg type="s" name="type" direction="in"/>
      <arg type="a{sv}" name="properties" direction="in"/>
      <arg type="s" name="exchange" direction="in"/>
    </method>
    <method name="StopPrompting">
      <arg type="o" name="callback" direction="in"/>
    </method>
  </interface>
</node>"#;

struct Session {
    sender: String,
    callback: String,
    exchange: Exchange,
}

struct PromptJob {
    callback: String,
    prompt_type: String,
    props: HashMap<String, glib::Variant>,
    peer_exchange: String,
}

struct ActiveUi {
    callback: String,
    window: gtk::Window,
}

thread_local! {
    static BUS: RefCell<Option<gio::DBusConnection>> = const { RefCell::new(None) };
    static SESSIONS: RefCell<HashMap<String, Session>> = RefCell::default();
    static QUEUE: RefCell<VecDeque<PromptJob>> = RefCell::default();
    static ACTIVE: RefCell<Option<ActiveUi>> = const { RefCell::new(None) };
}

fn unwrap_variant(mut v: glib::Variant) -> glib::Variant {
    while v.is_type(glib::VariantTy::VARIANT) {
        v = v.as_variant().unwrap_or(v);
    }
    v
}

fn prop_str(props: &HashMap<String, glib::Variant>, key: &str) -> Option<String> {
    props.get(key).and_then(|v| unwrap_variant(v.clone()).str().map(str::to_string)).filter(|s| !s.is_empty())
}

fn prop_bool(props: &HashMap<String, glib::Variant>, key: &str) -> bool {
    props.get(key).and_then(|v| unwrap_variant(v.clone()).get::<bool>()).unwrap_or(false)
}

fn parse_props(v: &glib::Variant) -> HashMap<String, glib::Variant> {
    let mut map = HashMap::new();
    for i in 0..v.n_children() {
        let entry = v.child_value(i);
        if let Some(k) = entry.child_value(0).str() {
            map.insert(k.to_string(), entry.child_value(1));
        }
    }
    map
}

fn empty_props() -> glib::Variant {
    glib::VariantDict::new(None).end()
}

fn prompt_ready_args(reply: &str, exchange: &str) -> glib::Variant {
    glib::Variant::tuple_from_iter([
        reply.to_variant(),
        empty_props(),
        exchange.to_variant(),
    ])
}

fn call_callback(sender: &str, callback: &str, method: &str, args: glib::Variant) {
    BUS.with(|b| {
        let Some(bus) = b.borrow().as_ref().cloned() else { return };
        bus.call(
            Some(sender),
            callback,
            CALLBACK_IFACE,
            method,
            Some(&args),
            None,
            gio::DBusCallFlags::NONE,
            5000,
            gio::Cancellable::NONE,
            |res| {
                if let Err(e) = res {
                    eprintln!("nyx-prompt: callback call failed: {e}");
                }
            },
        );
    });
}

fn finish_active_ui() {
    ACTIVE.with(|a| {
        if let Some(ui) = a.borrow_mut().take() {
            ui.window.close();
        }
    });
}

fn show_next(app: &gtk::Application) {
    let active_cb = ACTIVE.with(|a| a.borrow().as_ref().map(|u| u.callback.clone()));
    if let Some(cb) = active_cb {
        // If the next job is a retry for the same callback (e.g. wrong password), replace it.
        let same_cb = QUEUE.with(|q| q.borrow().front().is_some_and(|j| j.callback == cb));
        if !same_cb {
            return;
        }
        finish_active_ui();
    }
    let Some(job) = QUEUE.with(|q| q.borrow_mut().pop_front()) else { return };
    let is_confirm = job.prompt_type == "confirm";
    let is_new = prop_bool(&job.props, "password-new");

    let heading_text = prop_str(&job.props, "message")
        .or_else(|| prop_str(&job.props, "title"))
        .unwrap_or_else(|| "Unlock Keyring".into());
    let body_text = prop_str(&job.props, "description").unwrap_or_default();
    let warning_text = prop_str(&job.props, "warning").unwrap_or_default();
    let ok_label = prop_str(&job.props, "continue-label")
        .unwrap_or_else(|| if is_confirm { "Continue".into() } else { "Unlock".into() });
    let cancel_label = prop_str(&job.props, "cancel-label").unwrap_or_else(|| "Cancel".into());

    let w = dialog::overlay_window(app, &heading_text, false);
    let backdrop = gtk::Box::new(gtk::Orientation::Vertical, 0);
    backdrop.add_css_class("backdrop");
    let card = gtk::Box::new(gtk::Orientation::Vertical, 16);
    card.add_css_class("card");
    card.add_css_class("dialog-card");
    card.set_halign(gtk::Align::Center);
    card.set_valign(gtk::Align::Center);
    card.set_vexpand(true);
    card.set_size_request(380, -1);
    backdrop.append(&card);

    let header = gtk::Box::new(gtk::Orientation::Horizontal, 12);
    let badge = gtk::Box::new(gtk::Orientation::Horizontal, 0);
    badge.add_css_class("badge");
    badge.set_valign(gtk::Align::Start);
    let icon = gtk::Image::from_icon_name("system-lock-screen-symbolic");
    icon.set_pixel_size(18);
    badge.append(&icon);
    header.append(&badge);

    let headings = gtk::Box::new(gtk::Orientation::Vertical, 3);
    headings.set_hexpand(true);
    let title = gtk::Label::new(Some(&heading_text));
    title.add_css_class("title");
    title.set_wrap(true);
    title.set_max_width_chars(32);
    title.set_xalign(0.0);
    headings.append(&title);

    if !body_text.is_empty() {
        let sub = gtk::Label::new(Some(&body_text));
        sub.add_css_class("subtitle");
        sub.set_wrap(true);
        sub.set_max_width_chars(36);
        sub.set_xalign(0.0);
        headings.append(&sub);
    }
    header.append(&headings);
    card.append(&header);

    let entry = (!is_confirm).then(|| {
        let e = gtk::PasswordEntry::new();
        e.set_show_peek_icon(true);
        e.add_css_class("password");
        e.set_property("placeholder-text", if is_new { "New password" } else { "Password" });
        if !warning_text.is_empty() {
            e.add_css_class("error");
        }
        card.append(&e);
        e
    });
    let confirm_entry = (is_new && !is_confirm).then(|| {
        let e = gtk::PasswordEntry::new();
        e.set_show_peek_icon(true);
        e.add_css_class("password");
        e.set_property("placeholder-text", "Confirm password");
        card.append(&e);
        e
    });

    let status = gtk::Label::new(if warning_text.is_empty() { None } else { Some(&warning_text) });
    status.add_css_class("status");
    if !warning_text.is_empty() {
        status.add_css_class("error");
    }
    status.set_wrap(true);
    status.set_xalign(0.0);
    status.set_max_width_chars(38);
    status.set_visible(!warning_text.is_empty());
    card.append(&status);

    let footer = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    footer.add_css_class("footer");
    footer.set_halign(gtk::Align::End);
    let cancel = gtk::Button::with_label(&cancel_label);
    cancel.add_css_class("flat");
    let ok = gtk::Button::with_label(&ok_label);
    ok.add_css_class("suggested-action");
    footer.append(&cancel);
    footer.append(&ok);
    card.append(&footer);

    let cb_submit = job.callback.clone();
    let peer_ex = job.peer_exchange.clone();
    let app_s = app.clone();
    let e_s = entry.clone();
    let c_s = confirm_entry.clone();
    let st_s = status.clone();
    let submit = std::rc::Rc::new(move || {
        if let (Some(e), Some(ce)) = (&e_s, &c_s)
            && e.text() != ce.text()
        {
            st_s.set_text("Passwords do not match.");
            st_s.add_css_class("error");
            st_s.set_visible(true);
            return;
        }
        let reply_exchange = if let Some(e) = &e_s {
            let pw = e.text().to_string();
            let res = SESSIONS.with(|s| {
                let s = s.borrow();
                let sess = s.get(&cb_submit).ok_or_else(|| "missing prompter session".to_string())?;
                let enc = sess.exchange.encrypt_reply(&peer_ex, &pw)?;
                Ok::<_, String>((sess.sender.clone(), enc))
            });
            match res {
                Ok((sender, enc)) => {
                    finish_active_ui();
                    call_callback(&sender, &cb_submit, "PromptReady", prompt_ready_args("yes", &enc));
                }
                Err(err) => {
                    st_s.set_text(&err);
                    st_s.add_css_class("error");
                    st_s.set_visible(true);
                    return;
                }
            }
        } else {
            let sender = SESSIONS.with(|s| s.borrow().get(&cb_submit).map(|x| x.sender.clone()));
            finish_active_ui();
            if let Some(sender) = sender {
                call_callback(&sender, &cb_submit, "PromptReady", prompt_ready_args("yes", ""));
            }
        };
        let _ = reply_exchange;
        show_next(&app_s);
    });

    let cb_cancel = job.callback.clone();
    let app_c = app.clone();
    let dismiss = std::rc::Rc::new(move || {
        let sender = SESSIONS.with(|s| s.borrow().get(&cb_cancel).map(|x| x.sender.clone()));
        finish_active_ui();
        if let Some(sender) = sender {
            call_callback(&sender, &cb_cancel, "PromptReady", prompt_ready_args("no", ""));
        }
        show_next(&app_c);
    });

    let s1 = submit.clone();
    ok.connect_clicked(move |_| s1());
    if let Some(e) = &entry {
        let s2 = submit.clone();
        e.connect_activate(move |_| s2());
    }
    if let Some(ce) = &confirm_entry {
        let s3 = submit.clone();
        ce.connect_activate(move |_| s3());
    }
    let d1 = dismiss.clone();
    cancel.connect_clicked(move |_| d1());

    let keys = gtk::EventControllerKey::new();
    let d2 = dismiss.clone();
    keys.connect_key_pressed(move |_, key, _, _| {
        if key == gdk::Key::Escape {
            d2();
            return glib::Propagation::Stop;
        }
        glib::Propagation::Proceed
    });
    w.add_controller(keys);

    w.set_child(Some(&backdrop));
    ACTIVE.with(|a| *a.borrow_mut() = Some(ActiveUi { callback: job.callback, window: w.clone() }));
    w.present();
    if let Some(e) = &entry {
        e.grab_focus();
    } else {
        ok.grab_focus();
    }
}

pub fn register(app: &gtk::Application) -> Result<(), String> {
    let bus = gio::bus_get_sync(gio::BusType::Session, gio::Cancellable::NONE)
        .map_err(|e| format!("session bus: {}", e.message()))?;
    let node = gio::DBusNodeInfo::for_xml(XML).map_err(|e| e.message().to_string())?;
    let iface = node.lookup_interface(PROMPTER_IFACE).ok_or("missing prompter interface")?;
    let a = app.clone();
    bus.register_object(OBJ_PATH, &iface)
        .method_call(move |_, sender, _, _, method, params, invocation| {
            let sender = sender.map(str::to_string).unwrap_or_default();
            match method {
                "BeginPrompting" => {
                    let callback = params.child_value(0).str().unwrap_or_default().to_string();
                    match Exchange::new() {
                        Ok(exchange) => {
                            SESSIONS.with(|s| {
                                s.borrow_mut().insert(
                                    callback.clone(),
                                    Session { sender: sender.clone(), callback: callback.clone(), exchange },
                                );
                            });
                            invocation.return_value(None);
                            call_callback(&sender, &callback, "PromptReady", prompt_ready_args("", ""));
                        }
                        Err(e) => {
                            invocation.return_error(gio::IOErrorEnum::Failed, &e);
                        }
                    }
                }
                "PerformPrompt" => {
                    let callback = params.child_value(0).str().unwrap_or_default().to_string();
                    let prompt_type = params.child_value(1).str().unwrap_or_default().to_string();
                    let props = parse_props(&params.child_value(2));
                    let peer_exchange = params.child_value(3).str().unwrap_or_default().to_string();
                    invocation.return_value(None);
                    QUEUE.with(|q| {
                        q.borrow_mut().push_back(PromptJob { callback, prompt_type, props, peer_exchange });
                    });
                    show_next(&a);
                }
                "StopPrompting" => {
                    let callback = params.child_value(0).str().unwrap_or_default().to_string();
                    invocation.return_value(None);
                    QUEUE.with(|q| q.borrow_mut().retain(|j| j.callback != callback));
                    let was_active = ACTIVE.with(|ac| ac.borrow().as_ref().is_some_and(|u| u.callback == callback));
                    if was_active {
                        finish_active_ui();
                    }
                    let removed = SESSIONS.with(|s| s.borrow_mut().remove(&callback));
                    if let Some(sess) = removed {
                        call_callback(&sess.sender, &sess.callback, "PromptDone", ().to_variant());
                    }
                    if was_active {
                        show_next(&a);
                    }
                }
                _ => {}
            }
        })
        .build()
        .map_err(|e| format!("register prompter object: {}", e.message()))?;

    let owner_id = gio::bus_own_name_on_connection(
        &bus,
        BUS_NAME,
        gio::BusNameOwnerFlags::ALLOW_REPLACEMENT | gio::BusNameOwnerFlags::REPLACE,
        |_, _| {},
        |_, name| eprintln!("nyx-prompt: lost D-Bus name {name}"),
    );
    std::mem::forget(owner_id);
    BUS.with(|b| *b.borrow_mut() = Some(bus));
    Ok(())
}


#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dbus_signatures_match_gcr_prompter() {
        assert_eq!(empty_props().type_().as_str(), "a{sv}");
        assert_eq!(prompt_ready_args("yes", "ex").type_().as_str(), "(sa{sv}s)");
        assert_eq!(().to_variant().type_().as_str(), "()");
    }
}
