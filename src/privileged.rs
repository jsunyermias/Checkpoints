//! Running external commands, with or without privileges (pkexec → polkit).

use std::ffi::OsStr;

use gtk::gio;
use gtk::gio::prelude::*;

/// How a process ended: `Some(code)` if it exited normally; `None` if
/// a signal killed it (then there is no code, and it is not a success).
fn exit_code(proc: &gio::Subprocess) -> Option<i32> {
    proc.has_exited().then(|| proc.exit_status())
}

/// The error of a process that did not end successfully.
pub(crate) const AUTH_CANCELLED: &str = crate::i18n::mark("Authentication cancelled");
pub(crate) const NOT_AUTHORIZED: &str = crate::i18n::mark("Not authorized");

pub(crate) fn display_error(error: &str) -> &str {
    match error {
        AUTH_CANCELLED => crate::i18n::tr(AUTH_CANCELLED),
        NOT_AUTHORIZED => crate::i18n::tr(NOT_AUTHORIZED),
        other => other,
    }
}

fn failure(cmd: &[&OsStr], code: Option<i32>, err: &str) -> String {
    if !err.is_empty() { return err.to_string(); }
    let cmd = cmd.iter().map(|a| a.to_string_lossy()).collect::<Vec<_>>().join(" ");
    match code {
        Some(c) => crate::trf!("{arg0} exited with code {c}", arg0 = cmd, c = c),
        None => crate::trf!("{arg0} was interrupted", arg0 = cmd),
    }
}

pub async fn run_as_admin<S: AsRef<OsStr>>(argv: &[S]) -> Result<String, String> {
    crate::admin::request("run", argv, |_| {}).await
}

/// How much is kept of what a program writes as errors, or without a line break.
const MAX_KEPT: usize = 1 << 22;

/// Runs `argv` (in the shared session if `admin`), handing over each line of standard
/// output as it arrives, as bytes and without the line break. Returns the
/// error output; any code other than 0 is an error.
pub async fn run_streaming<S: AsRef<OsStr>>(
    argv: &[S],
    admin: bool,
    mut on_line: impl FnMut(&[u8]),
) -> Result<String, String> {
    if admin {
        return crate::admin::request("run", argv, on_line).await;
    }
    let os: Vec<&OsStr> = argv.iter().map(AsRef::as_ref).collect();
    let proc = gio::Subprocess::newv(
        &os,
        gio::SubprocessFlags::STDOUT_PIPE | gio::SubprocessFlags::STDERR_PIPE,
    )
    .map_err(|e| e.to_string())?;

    // stderr is read alongside stdout so that neither pipe fills up and blocks.
    // An error reading either of them is not treated as the end: the
    // output would be incomplete, so it is not a success.
    let stderr_done = {
        let err = proc.stderr_pipe();
        gtk::glib::spawn_future_local(async move {
            let Some(err) = err else { return Err(crate::i18n::tr("no error output").to_string()) };
            let (mut data, mut cut) = (Vec::new(), false);
            loop {
                let chunk = err.read_bytes_future(64 * 1024, gtk::glib::Priority::DEFAULT)
                    .await.map_err(|e| e.to_string())?;
                if chunk.is_empty() {
                    return Ok(String::from_utf8_lossy(&data).trim().to_owned());
                }
                // Read to the end, or the program would wait, but not all of it is kept
                let room = MAX_KEPT.saturating_sub(data.len());
                data.extend_from_slice(&chunk[..chunk.len().min(room)]);
                if chunk.len() > room && !std::mem::replace(&mut cut, true) {
                    data.extend_from_slice(b"\n[...]");
                }
            }
        })
    };

    let mut read_error = None;
    if let Some(out) = proc.stdout_pipe() {
        let mut tail = Vec::new();
        loop {
            match out.read_bytes_future(64 * 1024, gtk::glib::Priority::DEFAULT).await {
                Ok(chunk) if chunk.is_empty() => {
                    if !tail.is_empty() {
                        on_line(&tail);
                    }
                    break;
                }
                Ok(chunk) => {
                    for part in chunk.split_inclusive(|&byte| byte == b'\n') {
                        if let Some(line) = part.strip_suffix(b"\n") {
                            if tail.is_empty() {
                                on_line(line);
                            } else {
                                let room = MAX_KEPT.saturating_sub(tail.len());
                                tail.extend_from_slice(&line[..line.len().min(room)]);
                                on_line(&tail);
                                tail.clear();
                            }
                        } else {
                            // The program goes on: only what is shown is cut
                            let room = MAX_KEPT.saturating_sub(tail.len());
                            tail.extend_from_slice(&part[..part.len().min(room)]);
                        }
                    }
                }
                Err(e) => {
                    read_error = Some(e.to_string());
                    break;
                }
            }
        }
    } else {
        read_error = Some(crate::i18n::tr("no output").into());
    }
    let stderr = stderr_done.await;
    proc.wait_future().await.map_err(|e| e.to_string())?;
    let err = stderr.map_err(|_| crate::i18n::tr("no error output").to_string())??;
    if let Some(e) = read_error {
        return Err(crate::trf!("Could not read the response: {e}", e = e));
    }
    if proc.is_successful() {
        return Ok(err);
    }
    Err(failure(&os, exit_code(&proc), &err))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn block<T>(f: impl std::future::Future<Output = T>) -> T {
        // One per test: tests run on separate threads
        gtk::glib::MainContext::new().block_on(f)
    }

    #[test]
    fn streaming_preserves_long_empty_and_unterminated_lines() {
        let mut lines = Vec::new();
        block(run_streaming(&["sh", "-c", r"printf '%080000d\n\nfin' 0"], false,
            |line| lines.push(line.to_vec()))).unwrap();
        assert_eq!(lines, vec![vec![b'0'; 80000], vec![], b"fin".to_vec()]);
    }

    #[test]
    fn signal_is_not_success_nor_a_code() {
        // Killed by a signal: an error, without inventing a code
        let r = block(run_streaming(&["sh", "-c", "kill -9 $$"], false, |_| {}));
        assert!(r.as_ref().is_err_and(|e| e.contains("interrupted")), "{r:?}");
        let mut lines = Vec::new();
        let r = block(run_streaming(&["sh", "-c", "echo one; kill -9 $$"], false, |l| lines.push(l.to_vec())));
        assert!(r.is_err(), "{r:?}");
        assert_eq!(lines, vec![b"one".to_vec()]);
    }

    #[test]
    fn drains_stderr_after_the_last_visible_line() {
        let mut lines = Vec::new();
        let result = block(run_streaming(&["sh", "-c", "echo visible; printf '%0100000d' 0 >&2; exit 1"],
            false, |line| lines.push(line.to_vec())));
        assert_eq!(lines, vec![b"visible".to_vec()]);
        assert_eq!(result.unwrap_err().len(), 100000);
    }

    #[test]
    fn exit_codes_and_output() {
        // A long line without an end does not stop the program: it is cut
        let mut lines = Vec::new();
        let r = block(run_streaming(&["sh", "-c", r"printf '%05000000d' 0; sleep .1; printf 'x\nend\n'"], false, |l| lines.push(l.len())));
        assert!(r.is_ok(), "{r:?}");
        assert_eq!(lines, [MAX_KEPT, 3]);
        let r = block(run_streaming(&["sh", "-c", "exit 3"], false, |_| {}));
        assert!(r.as_ref().is_err_and(|e| e.contains("code 3")), "{r:?}");
        let r = block(run_streaming(&["sh", "-c", "echo malo >&2; exit 1"], false, |_| {}));
        assert_eq!(r, Err("malo".to_string()));
        let mut n = 0;
        assert!(block(run_streaming(&["sh", "-c", "printf 'a\\nb\\n'"], false, |_| n += 1)).is_ok());
        assert_eq!(n, 2);
    }
}
