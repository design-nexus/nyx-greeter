//! `SSH_ASKPASS` mode (`nyx-prompt --askpass [PROMPT]`): replaces `zenity` in `nyx-askpass`
//! with a Nyx-themed GTK4 layer-shell card. Prints only the user's answer to stdout.

use crate::dialog;
use gtk::gdk;
use gtk::glib;
use gtk::prelude::*;
use std::cell::Cell;
use std::io::Write;
use std::rc::Rc;

enum Kind {
    Confirm,
    Info,
    Text,
    Secret,
}

fn kind_for(prompt: &str) -> Kind {
    match std::env::var("SSH_ASKPASS_PROMPT").as_deref() {
        Ok("confirm") => return Kind::Confirm,
        Ok("none") => return Kind::Info,
        _ => {}
    }
    let lower = prompt.to_ascii_lowercase();
    if lower.starts_with("username") || prompt.contains("(yes/no") {
        Kind::Text
    } else {
        Kind::Secret
    }
}

pub fn run(app: &gtk::Application, prompt: String, exit_code: Rc<Cell<u8>>) {
    let kind = kind_for(&prompt);
    let w = dialog::overlay_window(app, "Sign in", false);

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
    let icon = gtk::Image::from_icon_name("dialog-password-symbolic");
    icon.set_pixel_size(18);
    badge.append(&icon);
    header.append(&badge);

    let headings = gtk::Box::new(gtk::Orientation::Vertical, 3);
    headings.set_hexpand(true);
    let title = gtk::Label::new(Some("Sign in"));
    title.add_css_class("title");
    title.set_xalign(0.0);
    headings.append(&title);

    let msg = gtk::Label::new(Some(&prompt));
    msg.add_css_class("subtitle");
    msg.set_wrap(true);
    msg.set_max_width_chars(36);
    msg.set_xalign(0.0);
    headings.append(&msg);
    header.append(&headings);
    card.append(&header);

    let secret_entry: Option<gtk::PasswordEntry>;
    let text_entry: Option<gtk::Entry>;
    match kind {
        Kind::Secret => {
            let e = gtk::PasswordEntry::new();
            e.set_show_peek_icon(true);
            e.add_css_class("password");
            e.set_property("placeholder-text", "Password");
            card.append(&e);
            secret_entry = Some(e);
            text_entry = None;
        }
        Kind::Text => {
            let e = gtk::Entry::new();
            e.add_css_class("password");
            card.append(&e);
            secret_entry = None;
            text_entry = Some(e);
        }
        Kind::Confirm | Kind::Info => {
            secret_entry = None;
            text_entry = None;
        }
    }

    let footer = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    footer.add_css_class("footer");
    footer.set_halign(gtk::Align::End);

    let ok_label = match kind {
        Kind::Info => "OK",
        Kind::Confirm | Kind::Text | Kind::Secret => "Continue",
    };
    let ok = gtk::Button::with_label(ok_label);
    ok.add_css_class("suggested-action");

    if !matches!(kind, Kind::Info) {
        let cancel = gtk::Button::with_label("Cancel");
        cancel.add_css_class("flat");
        let w_c = w.clone();
        let app_c = app.clone();
        let code_c = exit_code.clone();
        cancel.connect_clicked(move |_| {
            code_c.set(1);
            w_c.close();
            app_c.quit();
        });
        footer.append(&cancel);
    }
    footer.append(&ok);
    card.append(&footer);

    let finish_ok = {
        let w_o = w.clone();
        let app_o = app.clone();
        let code_o = exit_code.clone();
        let s_e = secret_entry.clone();
        let t_e = text_entry.clone();
        Rc::new(move || {
            if let Some(e) = &s_e {
                let text = e.text();
                let mut out = std::io::stdout().lock();
                let _ = writeln!(out, "{text}");
                let _ = out.flush();
            } else if let Some(e) = &t_e {
                let text = e.text();
                let mut out = std::io::stdout().lock();
                let _ = writeln!(out, "{text}");
                let _ = out.flush();
            }
            code_o.set(0);
            w_o.close();
            app_o.quit();
        })
    };

    let f_btn = finish_ok.clone();
    ok.connect_clicked(move |_| f_btn());

    if let Some(e) = &secret_entry {
        let f = finish_ok.clone();
        e.connect_activate(move |_| f());
    }
    if let Some(e) = &text_entry {
        let f = finish_ok.clone();
        e.connect_activate(move |_| f());
    }

    let keys = gtk::EventControllerKey::new();
    let w_k = w.clone();
    let app_k = app.clone();
    let code_k = exit_code.clone();
    keys.connect_key_pressed(move |_, key, _, _| {
        if key == gdk::Key::Escape {
            code_k.set(1);
            w_k.close();
            app_k.quit();
            return glib::Propagation::Stop;
        }
        glib::Propagation::Proceed
    });
    w.add_controller(keys);

    w.set_child(Some(&backdrop));
    w.present();
    if let Some(e) = &secret_entry {
        e.grab_focus();
    } else if let Some(e) = &text_entry {
        e.grab_focus();
    } else {
        ok.grab_focus();
    }
}
