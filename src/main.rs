mod capture;
mod document;
mod export;
mod render;
mod settings;
mod shapes;
mod ui;

use capture::Mode;
use gtk4::prelude::*;
use gtk4::{gio, glib};
use std::cell::RefCell;
use std::path::PathBuf;
use std::rc::Rc;
use std::time::Duration;
use ui::window::Window;

const HELP: &str = "\
Capture Screen: take a screenshot, then draw and write on it

Usage: capture-screen [OPTIONS] [IMAGE]

  --select         drag to select an area
  --window         pick a window with GNOME's own selector
  --full           capture the full screen right away
  --delay SECONDS  wait before capturing (with --full unless told otherwise)
  --help           show this help

Without options, the main window opens.";

#[derive(Debug, PartialEq)]
enum Start {
    Help,
    Empty,
    Open(PathBuf),
    Capture(Mode, Duration),
}

fn parse(args: impl IntoIterator<Item = std::ffi::OsString>) -> Result<Start, String> {
    let (mut mode, mut delay, mut image) = (None, None, None);
    let mut args = args.into_iter();
    while let Some(arg) = args.next() {
        match arg.to_str() {
            Some("--help" | "-h") => return Ok(Start::Help),
            Some("--full") => mode = Some(Mode::Full),
            Some("--select") => mode = Some(Mode::Area),
            Some("--window") => mode = Some(Mode::Window),
            Some("--delay") => {
                let value = args.next().and_then(|v| v.to_str()?.parse::<u32>().ok());
                delay =
                    Some(value.ok_or("--delay needs a number of seconds, for example: --delay 3")?);
            }
            Some(other) if other.starts_with('-') => {
                return Err(format!("Unknown option: {other}"));
            }
            _ => image = Some(PathBuf::from(arg)),
        }
    }
    match (mode, delay, image) {
        (None, None, None) => Ok(Start::Empty),
        (None, None, Some(path)) => Ok(Start::Open(path)),
        (_, _, Some(_)) => Err("Either capture or open an image, not both".into()),
        (mode, delay, None) => {
            let delay = Duration::from_secs(delay.unwrap_or(0).into());
            Ok(Start::Capture(mode.unwrap_or(Mode::Full), delay))
        }
    }
}

fn main() -> glib::ExitCode {
    let start = match parse(std::env::args_os().skip(1)) {
        Ok(Start::Help) => {
            println!("{HELP}");
            return glib::ExitCode::SUCCESS;
        }
        Ok(start) => start,
        Err(e) => {
            eprintln!("{e}\n\n{HELP}");
            return glib::ExitCode::from(2);
        }
    };

    // One running copy: later launches, such as those from the dash menu, hand
    // their arguments over to it.
    drop(start);
    let app = gtk4::Application::builder()
        .application_id("local.CaptureScreen")
        .flags(gio::ApplicationFlags::HANDLES_COMMAND_LINE)
        .build();
    let current: RefCell<Option<Rc<Window>>> = RefCell::default();
    app.connect_command_line(move |app, command| {
        let start = parse(command.arguments().into_iter().skip(1)).unwrap_or(Start::Empty);
        let window = current.take().filter(|w| !w.is_closed());
        let window = window.unwrap_or_else(|| Window::new(app));
        *current.borrow_mut() = Some(window.clone());
        match start {
            Start::Capture(mode, delay) => window.capture(mode, delay),
            // Relative paths belong to the folder of the calling process.
            Start::Open(path) => match command.create_file_for_arg(&path).path() {
                Some(path) => window.open_path(path),
                None => window.raise(),
            },
            Start::Help | Start::Empty => window.raise(),
        }
        glib::ExitCode::SUCCESS
    });
    app.run()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(args: &[&str]) -> Result<Start, String> {
        parse(args.iter().map(Into::into))
    }

    #[test]
    fn arguments() {
        let secs = Duration::from_secs;
        assert_eq!(run(&[]), Ok(Start::Empty));
        assert_eq!(run(&["--select"]), Ok(Start::Capture(Mode::Area, secs(0))));
        assert_eq!(
            run(&["--window"]),
            Ok(Start::Capture(Mode::Window, secs(0)))
        );
        assert_eq!(
            run(&["--full", "--delay", "3"]),
            Ok(Start::Capture(Mode::Full, secs(3)))
        );
        assert_eq!(
            run(&["--delay", "3"]),
            Ok(Start::Capture(Mode::Full, secs(3)))
        );
        assert_eq!(run(&["a.png"]), Ok(Start::Open("a.png".into())));
        for bad in [
            &["--delay"][..],
            &["--delay", "x"],
            &["--nope"],
            &["--full", "a.png"],
        ] {
            assert!(run(bad).is_err(), "{bad:?}");
        }
    }
}
