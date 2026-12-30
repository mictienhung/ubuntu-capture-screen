//! Screenshots on Wayland, where apps cannot read the screen themselves. The XDG
//! desktop portal offers the whole screen or GNOME's picker; `gnome-screenshot`
//! is also allowed to select and capture just an area.

use gtk4::gio::{self, DBusCallFlags, DBusSignalFlags, prelude::*};
use gtk4::glib::{self, Variant, VariantDict, VariantTy};
use std::cell::RefCell;
use std::ffi::OsStr;
use std::path::{Path, PathBuf};
use std::rc::Rc;

const TOOL: &str = "gnome-screenshot";
const PORTAL: &str = "org.freedesktop.portal.Desktop";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    /// Every monitor, without further questions.
    Full,
    /// An area that the user drags.
    Area,
    /// GNOME's picker, the only way to capture a single window on Wayland.
    Window,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Failure {
    /// No permission. GNOME also answers this when it could not ask the user,
    /// because it only does so for the app that has the focus.
    Refused,
    Broken(String),
}

impl Failure {
    /// What went wrong, and what else there is to say about it.
    pub fn explain(&self) -> (&str, &str) {
        match self {
            Failure::Refused => (
                "No permission to take screenshots",
                "Allow it in Settings → Apps → Capture Screen",
            ),
            Failure::Broken(message) => ("The screenshot failed", message),
        }
    }
}

/// `Ok(None)` means that the user cancelled.
pub type Outcome = Result<Option<PathBuf>, Failure>;

pub fn has_tool() -> bool {
    glib::find_program_in_path(TOOL).is_some()
}

/// Let the user drag an area of the live screen and save only that to `target`,
/// which must not exist yet. Letting go of the mouse captures.
pub fn area(target: &Path, done: impl FnOnce(Outcome) + 'static) {
    let target = target.to_owned();
    glib::spawn_future_local(async move { done(run_tool(&["-a"], target).await) });
}

/// Run `gnome-screenshot`. It leaves no copy in Pictures and needs no permission.
async fn run_tool(options: &[&str], target: PathBuf) -> Outcome {
    let mut args = vec![OsStr::new(TOOL)];
    args.extend(options.iter().map(OsStr::new));
    args.extend([OsStr::new("-f"), target.as_os_str()]);
    let result = match gio::Subprocess::newv(&args, gio::SubprocessFlags::NONE) {
        Ok(process) => process.wait_check_future().await,
        Err(e) => Err(e),
    };
    match result {
        Err(e) => Err(Failure::Broken(format!("{TOOL} failed: {}", e.message()))),
        // Cancelling is a success without a file.
        Ok(()) => Ok(target.is_file().then_some(target)),
    }
}

/// Whether `path` is our own scratch file, kept in memory by the system.
pub fn is_temporary(path: &Path) -> bool {
    path.parent() == Some(&glib::user_runtime_dir())
}

/// Capture the whole screen, or a window that the user picks. The caller owns
/// the resulting file.
pub fn screenshot(mode: Mode, done: impl FnOnce(Outcome) + 'static) {
    glib::spawn_future_local(async move {
        if mode != Mode::Window && has_tool() {
            let name = format!("capture-screen-{}.png", glib::uuid_string_random());
            match run_tool(&[], glib::user_runtime_dir().join(name)).await {
                Ok(Some(path)) => return done(Ok(Some(path))),
                // The portal below can still do it.
                other => eprintln!("capture-screen: {TOOL} gave no picture: {other:?}"),
            }
        }
        let bus = match gio::bus_get_future(gio::BusType::Session).await {
            Ok(bus) => bus,
            Err(e) => {
                let message = format!("Cannot connect to D-Bus: {e}");
                return done(Err(Failure::Broken(message)));
            }
        };
        request(&bus, mode, done).await;
    });
}

async fn request(bus: &gio::DBusConnection, mode: Mode, done: impl FnOnce(Outcome) + 'static) {
    let token = format!("capture_screen_{}", glib::random_int());
    let sender = bus.unique_name().unwrap_or_default().replace('.', "_");
    let path = format!(
        "/org/freedesktop/portal/desktop/request/{}/{token}",
        sender.trim_start_matches(':')
    );

    // Both the reply signal and a failing call can finish the request, once.
    let done = Rc::new(RefCell::new(Some(done)));
    let subscription = Rc::new(RefCell::new(None));

    // Subscribe before calling, or a fast answer could be missed.
    let handler = {
        let (done, subscription) = (done.clone(), subscription.clone());
        move |signal: gio::DBusSignalRef| {
            let outcome = parse_response(signal.parameters);
            if let Some(done) = done.borrow_mut().take() {
                // Unsubscribe after this handler returned.
                let subscription = subscription.clone();
                glib::idle_add_local_once(move || {
                    subscription.borrow_mut().take();
                    done(outcome);
                });
            }
        }
    };
    *subscription.borrow_mut() = Some(bus.subscribe_to_signal(
        Some(PORTAL),
        Some("org.freedesktop.portal.Request"),
        Some("Response"),
        Some(&path),
        None,
        DBusSignalFlags::NONE,
        handler,
    ));

    let options = VariantDict::new(None);
    options.insert("handle_token", &token);
    options.insert("interactive", mode == Mode::Window);
    let args = Variant::tuple_from_iter(["".to_variant(), options.end()]);
    let call = bus.call_future(
        Some(PORTAL),
        "/org/freedesktop/portal/desktop",
        "org.freedesktop.portal.Screenshot",
        "Screenshot",
        Some(&args),
        Some(VariantTy::new("(o)").unwrap()),
        DBusCallFlags::NONE,
        -1,
    );
    if let Err(mut e) = call.await {
        // Drop the technical name in front of the message.
        gio::DBusError::strip_remote_error(&mut e);
        subscription.borrow_mut().take();
        let done = done.borrow_mut().take();
        if let Some(done) = done {
            let message = format!("The screenshot portal failed: {}", e.message());
            done(Err(Failure::Broken(message)));
        }
    }
}

fn parse_response(parameters: &Variant) -> Outcome {
    let broken = |message: &str| Failure::Broken(message.into());
    let (code, results) = parameters
        .get::<(u32, VariantDict)>()
        .ok_or_else(|| broken("The portal sent an unexpected answer"))?;
    match code {
        0 => {
            let uri = results
                .lookup::<String>("uri")
                .ok()
                .flatten()
                .ok_or_else(|| broken("The portal sent no image"))?;
            let path = gio::File::for_uri(&uri)
                .path()
                .ok_or_else(|| broken("The portal sent an invalid image path"))?;
            Ok(Some(path))
        }
        1 => Ok(None),
        _ => Err(Failure::Refused),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn response(code: u32, uri: Option<&str>) -> Variant {
        let results = VariantDict::new(None);
        if let Some(uri) = uri {
            results.insert("uri", uri);
        }
        Variant::tuple_from_iter([code.to_variant(), results.end()])
    }

    #[test]
    fn portal_answers() {
        let ok = parse_response(&response(0, Some("file:///tmp/%E1%BA%A3nh%201.png")));
        assert_eq!(ok, Ok(Some(PathBuf::from("/tmp/ảnh 1.png"))));
        assert_eq!(parse_response(&response(1, None)), Ok(None));
        assert_eq!(parse_response(&response(2, None)), Err(Failure::Refused));
        assert!(parse_response(&response(0, None)).is_err());
    }
}
