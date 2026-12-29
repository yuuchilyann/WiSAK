//! WiSAK in the terminal: the same graph, advice and list as the window.

use std::io::stdout;
use std::process::ExitCode;
use std::sync::Arc;
use std::sync::mpsc::{RecvTimeoutError, channel};
use std::time::Duration;

use ratatui::crossterm::event::{self, DisableMouseCapture, EnableMouseCapture, Event};
use ratatui::crossterm::execute;
use wisak::i18n::Lang;
use wisak::session::Session;

rust_i18n::i18n!("locales", fallback = "en");

mod app;
mod chart;
mod look;
mod view;

const USAGE: &str = "\
Usage: wisak-tui [options]
  --lang=CODE    zh-TW, en, ja or ko; otherwise WISAK_LANG or the system language
  --hide-names   start with SSIDs and BSSIDs hidden
  --plain        16 colors and simple characters, for old terminals
  --demo[=KIND]  made-up networks; KIND: off, disabled, none, switch, two, mixed
Press ? inside for the menu, q to quit.";

enum Message {
    Input(Event),
    /// The worker has something new.
    Update,
}

fn main() -> ExitCode {
    let (mut demo, mut lang, mut plain, mut hide) = (None, None, false, false);
    for arg in std::env::args().skip(1) {
        match arg.split_once('=').unwrap_or((&arg, "")) {
            ("--demo", kind) => demo = Some(kind.to_string()),
            ("--lang", code) if Lang::from_code(code).is_some() => lang = Lang::from_code(code),
            ("--plain", "") => plain = true,
            ("--hide-names", "") => hide = true,
            ("--help" | "-h", "") => {
                println!("{USAGE}");
                return ExitCode::SUCCESS;
            }
            _ => {
                eprintln!("{USAGE}");
                return ExitCode::from(2);
            }
        }
    }
    let look = look::Look::detect(plain);
    let lang = match std::env::var("WISAK_LANG").ok().and_then(|c| Lang::from_code(&c)) {
        // Its fonts have no Chinese, Japanese or Korean.
        _ if look.console => Lang::En,
        from_env => lang.or(from_env).unwrap_or_else(Lang::detect),
    };
    match run(look, lang, hide, demo) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("The terminal failed: {e}");
            ExitCode::FAILURE
        }
    }
}

fn run(look: look::Look, lang: Lang, hide: bool, demo: Option<String>) -> std::io::Result<()> {
    let mut terminal = ratatui::try_init()?;
    // `try_init` restores the rest after a panic, but does not know the mouse.
    let hook = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let _ = execute!(stdout(), DisableMouseCapture);
        hook(info);
    }));
    let _ = execute!(stdout(), EnableMouseCapture);

    let (sender, inbox) = channel();
    let updates = sender.clone();
    let mut session = Session::new(
        Arc::new(move || {
            let _ = updates.send(Message::Update);
        }),
        demo,
    );
    session.hide_names = hide;
    std::thread::spawn(move || {
        while let Ok(e) = event::read() {
            if sender.send(Message::Input(e)).is_err() {
                return;
            }
        }
    });

    let mut app = app::App::new(session, look, lang);
    let result = loop {
        if let Err(e) = terminal.draw(|frame| app.draw(frame.area(), frame.buffer_mut())) {
            break Err(e);
        }
        // Wakes up every second to keep "updated N s ago" counting.
        match inbox.recv_timeout(Duration::from_secs(1)) {
            Ok(message) => {
                // Take everything that is waiting before drawing again.
                for m in std::iter::once(message).chain(inbox.try_iter()) {
                    if let Message::Input(e) = m {
                        app.input(e);
                    }
                }
                app.session.receive();
            }
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => break Ok(()),
        }
        if app.quit {
            break Ok(());
        }
    };
    let _ = execute!(stdout(), DisableMouseCapture);
    ratatui::restore();
    result
}
