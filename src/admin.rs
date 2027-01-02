//! One Polkit-authorized helper for the lifetime of the GTK application.
use crate::privileged::{AUTH_CANCELLED, NOT_AUTHORIZED};
use futures_util::lock::Mutex;
use gio::prelude::*;
use gtk::{gio, glib};
use std::cell::RefCell;
use std::ffi::OsStr;
use std::os::fd::OwnedFd;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::net::UnixStream;
use std::rc::Rc;

const HELPER: &str = include_str!("admin_helper.py");
thread_local! {
    static SESSION: Rc<Mutex<Option<Session>>> = Rc::new(Mutex::new(None));
    static ROOTS: RefCell<Vec<String>> = const { RefCell::new(Vec::new()) };
    /// Those the session was given: it asks snapper for them again when they are others
    static KNOWN: RefCell<Vec<String>> = const { RefCell::new(Vec::new()) };
}

pub fn set_roots(configs: &[crate::snapper::Config]) {
    let mut roots: Vec<String> = configs.iter().map(|c| c.subvolume.clone()).collect();
    roots.sort();
    ROOTS.with(|r| *r.borrow_mut() = roots);
}

fn closed() -> String {
    crate::i18n::tr("The administrator session has closed").into()
}

/// A program with one end of a private socket as its input and output, and the other end. Not
/// pipes: any process of the user could open them again through `/proc/PID/fd` of this one, and
/// write requests in the session. Sockets cannot be opened there.
fn launch(args: &[&OsStr]) -> Result<(gio::Subprocess, gio::SocketConnection), String> {
    let (ours, theirs) = UnixStream::pair().map_err(|e| e.to_string())?;
    let output = theirs.try_clone().map_err(|e| e.to_string())?;
    let socket = gio::Socket::from_fd(OwnedFd::from(ours)).map_err(|e| e.to_string())?;
    let launcher = gio::SubprocessLauncher::new(gio::SubprocessFlags::NONE);
    launcher.take_stdin_fd(Some(theirs.into()));
    launcher.take_stdout_fd(Some(output.into()));
    let child = launcher.spawn(args).map_err(|e| e.to_string())?;
    Ok((child, socket.connection_factory_create_connection()))
}

/// The helper ended, maybe without reading what it was sent (then the kernel says that the connection
/// was reset, the same error for GIO), or something else.
fn broken(e: glib::Error) -> String {
    match e.kind::<gio::IOErrorEnum>() {
        Some(gio::IOErrorEnum::BrokenPipe) => closed(),
        _ => e.to_string(),
    }
}

struct Session {
    child: gio::Subprocess,
    /// Closed when it is dropped, and the helper ends
    #[cfg_attr(not(test), allow(dead_code))]
    connection: gio::SocketConnection,
    input: gio::OutputStream,
    output: gio::DataInputStream,
}

impl Session {
    async fn open(args: &[&OsStr]) -> Result<Self, String> {
        let (child, connection) = launch(args)?;
        let input = connection.output_stream();
        let output = gio::DataInputStream::new(&connection.input_stream());
        if output
            .read_line_utf8_future(glib::Priority::DEFAULT)
            .await
            .map_err(|e| e.to_string())?
            .as_deref()
            != Some("READY")
        {
            let _ = connection.close(gio::Cancellable::NONE);
            child.wait_future().await.map_err(|e| e.to_string())?;
            return Err(match child.has_exited().then(|| child.exit_status()) {
                Some(126) => AUTH_CANCELLED.into(),
                Some(127) => NOT_AUTHORIZED.into(),
                _ => closed(),
            });
        }
        Ok(Self {
            child,
            connection,
            input,
            output,
        })
    }

    async fn request(
        &self,
        op: &str,
        args: &[&OsStr],
        mut line: impl FnMut(&[u8]),
    ) -> Result<(bool, String), String> {
        use std::fmt::Write;
        let mut data = op.to_owned();
        for arg in args {
            data.push(':');
            for byte in arg.as_bytes() {
                write!(data, "{byte:02x}").unwrap();
            }
        }
        data.push('\n');
        let (_, _, err) = self
            .input
            .write_all_future(data.into_bytes(), glib::Priority::DEFAULT)
            .await
            .map_err(|(_, e)| broken(e))?;
        if let Some(e) = err {
            return Err(broken(e));
        }
        loop {
            let response = self
                .output
                .read_line_utf8_future(glib::Priority::DEFAULT)
                .await
                .map_err(broken)?
                .ok_or_else(closed)?;
            let (kind, hex) = response.split_once(' ').ok_or_else(closed)?;
            let bytes = unhex(hex).ok_or_else(closed)?;
            match kind {
                "OUT" => line(&bytes),
                "OK" | "ERR" => {
                    return Ok((kind == "OK", String::from_utf8_lossy(&bytes).into_owned()))
                }
                _ => return Err(closed()),
            }
        }
    }
}

pub fn unhex(s: &str) -> Option<Vec<u8>> {
    if !s.len().is_multiple_of(2) {
        return None;
    }
    (0..s.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(s.get(i..i + 2)?, 16).ok())
        .collect()
}

/// Whether the installed helper is the one this program was built with: another version may not
/// know the same operations. The first line, how to run it, is added when building.
fn same_helper(installed: &[u8]) -> bool {
    installed.starts_with(b"#!") && installed.splitn(2, |b| *b == b'\n').nth(1) == Some(HELPER.as_bytes())
}

async fn start() -> Result<Session, String> {
    let roots = ROOTS.with(|r| r.borrow().clone());
    let program = crate::helper_path();
    // Polkit only has a proper message for the installed one; otherwise it shows the command
    let command: &[&str] = if std::fs::read(&program).is_ok_and(|installed| same_helper(&installed)) {
        &["/usr/bin/pkexec", &program]
    } else {
        &["/usr/bin/pkexec", "/usr/bin/python3", "-IS", "-c", HELPER]
    };
    KNOWN.with(|k| *k.borrow_mut() = roots.clone());
    let mut args: Vec<&OsStr> = command.iter()
        .map(OsStr::new)
        .collect();
    args.extend(roots.iter().map(OsStr::new));
    Session::open(&args).await
}

pub async fn authorize() -> Result<(), String> {
    let session = SESSION.with(Clone::clone);
    let mut slot = session.lock().await;
    if slot.as_ref().is_none_or(|s| s.child.identifier().is_none()) {
        *slot = Some(start().await?);
    }
    Ok(())
}

pub async fn request<S: AsRef<OsStr>>(
    op: &str,
    argv: &[S],
    line: impl FnMut(&[u8]),
) -> Result<String, String> {
    authorize().await?;
    let session = SESSION.with(Clone::clone);
    let mut slot = session.lock().await;
    // On cancellation or a broken pipe discard the session. Never replay a mutation.
    let helper = slot.take().ok_or_else(closed)?;
    let roots = ROOTS.with(|r| r.borrow().clone());
    if KNOWN.with(|k| *k.borrow() != roots) {
        let (ok, detail) = helper.request("roots", &[], |_| {}).await?;
        if !ok {
            *slot = Some(helper);
            return Err(detail);
        }
        KNOWN.with(|k| *k.borrow_mut() = roots);
    }
    let args: Vec<_> = argv.iter().map(AsRef::as_ref).collect();
    let (ok, detail) = helper.request(op, &args, line).await?;
    *slot = Some(helper);
    if ok {
        Ok(detail)
    } else {
        Err(detail)
    }
}

#[cfg(test)]
pub(crate) use tests::local;

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn cancelled_session_does_not_start() {
        glib::MainContext::new().block_on(async {
            for (code, expected) in [("exit 126", AUTH_CANCELLED), ("exit 127", NOT_AUTHORIZED)] {
                let cmd = ["/bin/sh", "-c", code].map(OsStr::new);
                assert_eq!(Session::open(&cmd).await.err().as_deref(), Some(expected));
            }
        });
    }

    #[test]
    fn only_the_helper_of_this_version() {
        assert!(same_helper(format!("#!/usr/bin/python3 -IS\n{HELPER}").as_bytes()));
        for other in [String::new(), HELPER.to_string(), format!("#!/usr/bin/python3 -IS\n{HELPER}#")] {
            assert!(!same_helper(other.as_bytes()));
        }
    }

    #[test]
    fn one_session_for_different_requests() {
        glib::MainContext::new().block_on(async {
            let cmd = ["/usr/bin/python3", "-IS", "-c", HELPER, "/tmp"].map(OsStr::new);
            let session = Session::open(&cmd).await.unwrap();
            let pid = session.child.identifier();
            SESSION.with(|s| *s.try_lock().unwrap() = Some(session));
            authorize().await.unwrap();
            let mut rows = vec![];
            request("props", &["/tmp", "/etc/passwd"], |b| rows.push(b.to_vec()))
                .await
                .unwrap();
            assert!(rows[0].starts_with(b"directory"));
            assert_eq!(rows[1], b"DENIED");
            let root = std::path::Path::new("/tmp").join(format!("checkpoints-admin-test-{}",std::process::id()));
            std::fs::create_dir(&root).unwrap();
            std::fs::create_dir(root.join("folder")).unwrap();
            let mut names = Vec::new();
            request("directory", &[&root], |b| names.push(b.to_vec())).await.unwrap();
            assert_eq!(names, [b"dfolder"]);
            assert!(request("directory", &["/etc"], |_| {}).await.is_err());
            std::fs::remove_dir(root.join("folder")).unwrap();
            std::fs::remove_dir(root).unwrap();
            for args in [
                vec!["sh", "-c", "true"],
                vec!["systemctl", "start", "--no-block", "other.service"],
                vec!["snapper", "-c", "home", "set-config", "SUBVOLUME=/"],
            ] {
                assert!(request("run", &args, |_| {}).await.is_err());
            }
            authorize().await.unwrap();
            let helper = SESSION.with(|s| s.try_lock().unwrap().take().unwrap());
            assert_eq!(helper.child.identifier(), pid);
            helper.connection.close(gio::Cancellable::NONE).unwrap();
            helper.child.wait_future().await.unwrap();
            assert!(helper.child.is_successful());
        });
    }

    /// Another process of the user cannot open the ends of the session again, as it could with pipes.
    #[test]
    fn the_session_cannot_be_opened_again() {
        glib::MainContext::new().block_on(async {
            use std::os::fd::AsRawFd;
            let cmd = ["/usr/bin/python3", "-IS", "-c", HELPER].map(OsStr::new);
            let session = Session::open(&cmd).await.unwrap();
            let pid = session.child.identifier().unwrap();
            let ours = format!("/proc/{}/fd/{}", std::process::id(), session.connection.socket().as_raw_fd());
            for path in [ours, format!("/proc/{pid}/fd/0"), format!("/proc/{pid}/fd/1")] {
                let result = std::process::Command::new("/bin/sh").args(["-c", "printf 'roots\\n' > \"$0\"", &path])
                    .stderr(std::process::Stdio::null()).status().unwrap();
                assert!(!result.success(), "{path}");
            }
            // And the helper does not take anything else
            let proc = gio::Subprocess::newv(&cmd, gio::SubprocessFlags::STDIN_PIPE | gio::SubprocessFlags::STDOUT_PIPE
                | gio::SubprocessFlags::STDERR_SILENCE).unwrap();
            let (out, _) = proc.communicate_future(Some(&glib::Bytes::from_static(b"roots\n"))).await.unwrap();
            assert!(!proc.is_successful() && out.is_none_or(|o| o.is_empty()));
        });
    }

    /// When the helper ends by itself, the next request asks for authorization again: it is not
    /// sent to the old session.
    #[test]
    fn an_expired_session_is_closed() {
        glib::MainContext::new().block_on(async {
            let short = HELPER.replace("IDLE = 300", "IDLE = 0.2");
            let cmd = ["/usr/bin/python3", "-IS", "-c", &short].map(OsStr::new);
            let session = Session::open(&cmd).await.unwrap();
            session.child.wait_future().await.unwrap();
            assert!(session.child.is_successful() && session.child.identifier().is_none());
            assert_eq!(session.request("roots", &[], |_| {}).await, Err(closed()));
        });
    }

    #[cfg(test)]
    pub(crate) async fn local(root: &str) {
        let cmd = ["/usr/bin/python3", "-IS", "-c", HELPER, root].map(OsStr::new);
        let session = Session::open(&cmd).await.unwrap();
        SESSION.with(|s| *s.try_lock().unwrap() = Some(session));
    }
}
