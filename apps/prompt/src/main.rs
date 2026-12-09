//! Nyx Administrator Prompt: NyxOS's polkit authentication agent, keyring prompter
//! (`org.gnome.keyring.SystemPrompter`), and `SSH_ASKPASS` dialog (`--askpass`).

mod agent;
mod askpass;
mod dialog;
mod helper;
mod prompter;
mod secret_exchange;

use gtk::prelude::*;

pub const APP_ID: &str = "io.github.design_nexus.nyx.Prompt";

fn main() -> std::process::ExitCode {
    let raw_args: Vec<String> = std::env::args().collect();
    let invoked_askpass = raw_args
        .first()
        .is_some_and(|a| a.ends_with("nyx-askpass"));
    let args: Vec<String> = raw_args.into_iter().skip(1).collect();
    if args.iter().any(|a| a == "-h" || a == "--help") {
        println!(
            "Usage: nyx-prompt [--demo | --askpass [PROMPT]]\n\n\
             The polkit authentication agent and keyring prompter for this graphical session.\n\
             --demo              show the card once without polkit; the password is \"nyx\"\n\
             --askpass [PROMPT]  show an SSH_ASKPASS prompt and print the answer to stdout"
        );
        return std::process::ExitCode::SUCCESS;
    }

    let askpass_mode = invoked_askpass || args.iter().any(|a| a == "--askpass");
    let askpass_prompt = if askpass_mode {
        let joined = args
            .iter()
            .filter(|a| a.as_str() != "--askpass")
            .cloned()
            .collect::<Vec<_>>()
            .join(" ");
        if joined.is_empty() { "Password:".to_string() } else { joined }
    } else {
        String::new()
    };

    let demo = !askpass_mode && args.iter().any(|a| a == "--demo");
    let id = std::env::var("NYX_PROMPT_APP_ID")
        .ok()
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| {
            if askpass_mode {
                format!("{APP_ID}.Askpass.{}", std::process::id())
            } else {
                APP_ID.into()
            }
        });
    let app = gtk::Application::builder()
        .application_id(id)
        .flags(gtk::gio::ApplicationFlags::NON_UNIQUE)
        .build();
    app.connect_startup(|_| dialog::install_css());
    let code = std::rc::Rc::new(std::cell::Cell::new(0u8));
    let c = code.clone();
    app.connect_activate(move |app| {
        std::mem::forget(app.hold());
        if askpass_mode {
            askpass::run(app, askpass_prompt.clone(), c.clone());
        } else if demo {
            dialog::demo(app);
        } else {
            if let Err(e) = agent::register(app) {
                eprintln!("nyx-prompt: {e}");
                c.set(1);
                app.quit();
                return;
            }
            if let Err(e) = prompter::register(app) {
                eprintln!("nyx-prompt: session prompter unavailable: {e}");
            }
        }
    });
    app.run_with_args::<&str>(&[]);
    std::process::ExitCode::from(code.get())
}
