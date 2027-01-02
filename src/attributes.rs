//! The properties and the extended attributes of a file, read by the administrator helper.

use std::cell::RefCell;
use std::collections::HashMap;

use crate::admin::unhex;

#[derive(Clone, PartialEq)]
pub(crate) struct Props {
    pub(crate) kind: String,
    pub(crate) size: u64,
    /// Permissions (without the type bits)
    pub(crate) mode: u32,
    pub(crate) uid: u32,
    pub(crate) gid: u32,
    pub(crate) mtime: i64,
    pub(crate) target: Option<String>,
}

pub(crate) enum Lookup {
    Found(Props),
    Missing,
    Denied,
}

pub(crate) async fn props_admin(paths: [Option<std::path::PathBuf>; 2]) -> Result<[Lookup; 2], String> {
    let args = paths.map(|p| p.unwrap_or_default().into_os_string());
    let mut response = String::new();
    crate::admin::request("props", &args, |line| {
        response.push_str(&String::from_utf8_lossy(line));
        response.push('\n');
    }).await?;
    Ok(parse_admin(&response))
}

/// Extended attributes of a version: name and value.
pub(crate) type Attributes = std::collections::BTreeMap<String, Vec<u8>>;

/// None if that version does not have the item. An error is not the same as not having any.
pub(crate) async fn attributes(path: &Option<std::path::PathBuf>, item: &Lookup) -> Result<Attributes, String> {
    let mut out = Attributes::new();
    let (Some(path), Lookup::Found(_)) = (path, item) else { return Ok(out) };
    crate::admin::request("xattrs", &[path], |line| {
        if let Some(end) = line.iter().position(|b| *b == 0) {
            out.insert(String::from_utf8_lossy(&line[..end]).into_owned(), line[end + 1..].to_vec());
        }
    }).await?;
    Ok(out)
}

/// Text if it is text (they usually end in NUL); otherwise its bytes.
pub(crate) fn attribute_value(value: &[u8]) -> String {
    let text = value.strip_suffix(b"\0").unwrap_or(value);
    match std::str::from_utf8(text) {
        Ok(t) if !t.chars().any(char::is_control) => t.to_owned(),
        _ => {
            let hex: String = value.iter().take(32).map(|b| format!("{b:02x}")).collect();
            if value.len() > 32 { format!("0x{hex}…") } else { format!("0x{hex}") }
        }
    }
}

pub(crate) fn parse_admin(out: &str) -> [Lookup; 2] {
    let mut lines = out.lines();
    let mut parse = || -> Lookup {
        let Some(line) = lines.next() else { return Lookup::Denied };
        match line {
            "DENIED" => return Lookup::Denied,
            "MISSING" => return Lookup::Missing,
            _ => {}
        }
        let f: Vec<&str> = line.split('\t').collect();
        // The link line always goes last, even if this one cannot be parsed
        let link = lines.next();
        if f.len() != 6 {
            return Lookup::Denied;
        }
        let target = match link {
            Some("NOLINK") => None,
            Some(l) => match l.strip_prefix("LINK\t").and_then(unhex) {
                Some(bytes) => {
                    use std::os::unix::ffi::OsStringExt;
                    Some(std::ffi::OsString::from_vec(bytes).to_string_lossy().into_owned())
                }
                None => return Lookup::Denied,
            },
            None => return Lookup::Denied,
        };
        let kind = match f[0] {
            "directory" => crate::i18n::tr("Folder"),
            "symbolic link" => crate::i18n::tr("Symbolic link"),
            "regular file" | "regular empty file" => crate::i18n::tr("File"),
            "fifo" => crate::i18n::tr("Pipe (FIFO)"),
            "socket" => "Socket",
            k if k.contains("device") => crate::i18n::tr("Device"),
            _ => crate::i18n::tr("Other"),
        };
        let (Ok(size), Ok(mode), Ok(uid), Ok(gid), Ok(mtime)) =
            (f[1].parse(), u32::from_str_radix(f[2], 8), f[3].parse(), f[4].parse(), f[5].parse())
        else {
            return Lookup::Denied;
        };
        Lookup::Found(Props { kind: kind.into(), size, mode, uid, gid, mtime, target })
    };
    let first = parse();
    let second = parse();
    [first, second]
}

/// uid/gid → name, from the current system's /etc/passwd and /etc/group.
pub(crate) fn id_name(file: &str, id: u32) -> String {
    thread_local! {
        static CACHE: RefCell<HashMap<(String, u32), String>> = RefCell::new(HashMap::new());
    }
    CACHE.with(|c| {
        if let Some(n) = c.borrow().get(&(file.to_string(), id)) {
            return n.clone();
        }
        let name = std::fs::read_to_string(file)
            .ok()
            .and_then(|t| {
                t.lines().find_map(|l| {
                    let mut it = l.split(':');
                    let name = it.next()?;
                    let _ = it.next();
                    (it.next()?.parse::<u32>().ok()? == id).then(|| name.to_string())
                })
            })
            .map(|n| format!("{n} ({id})"))
            .unwrap_or_else(|| id.to_string());
        c.borrow_mut().insert((file.to_string(), id), name.clone());
        name
    })
}

pub(crate) fn mode_string(mode: u32) -> String {
    let mut s = String::new();
    for (i, c) in "rwxrwxrwx".chars().enumerate() {
        let bit = 0o400 >> i;
        let special = match i {
            2 if mode & 0o4000 != 0 => Some(if mode & bit != 0 { 's' } else { 'S' }),
            5 if mode & 0o2000 != 0 => Some(if mode & bit != 0 { 's' } else { 'S' }),
            8 if mode & 0o1000 != 0 => Some(if mode & bit != 0 { 't' } else { 'T' }),
            _ => None,
        };
        s.push(special.unwrap_or(if mode & bit != 0 { c } else { '-' }));
    }
    format!("{s} ({:o})", mode)
}



#[cfg(test)]
mod tests {
    use super::*;

    /// The real program (without pkexec), with a link whose target has
    /// line breaks (also at the end) and a file after it.
    #[test]
    fn link_targets_with_newlines() {
        let dir = std::env::temp_dir().join(format!("checkpoints-props-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let link = dir.join("enlace");
        let file = dir.join("file");
        std::os::unix::fs::symlink("a\nMISSING\nb\n", &link).unwrap();
        std::fs::write(&file, "1234").unwrap();
        let context = gtk::glib::MainContext::new();
        context.block_on(crate::admin::local(dir.to_str().unwrap()));
        let [l, f] = context.block_on(props_admin([Some(link.clone()), Some(file)])).unwrap();
        let [outside, traversal] = context.block_on(props_admin([Some("/etc/passwd".into()), Some(dir.join("../other"))])).unwrap();
        assert!(matches!((outside, traversal), (Lookup::Denied, Lookup::Denied)));
        let [missing, blocked] = context.block_on(props_admin([Some(dir.join("missing")), Some(link.join("file"))])).unwrap();
        assert!(matches!((missing, blocked), (Lookup::Missing, Lookup::Denied)));
        // Contents: through the same helper
        let other = dir.join("other-file");
        std::fs::write(&other, "1235").unwrap();
        let mut response = Vec::new();
        context.block_on(crate::admin::request("blocks", &[dir.join("file").as_os_str(), other.as_os_str(), "0".as_ref()],
            |line| response = line.to_vec())).unwrap();
        assert_eq!((&response[..16], &response[96..]), (&[4u64.to_le_bytes(), 1u64.to_le_bytes()].concat()[..], &[0b1000][..]));
        let Lookup::Found(l) = l else { panic!("the link could not be read") };
        assert_eq!(l.kind, "Symbolic link");
        assert_eq!(l.target.as_deref(), Some("a\nMISSING\nb\n"));
        // The second one has not been displaced
        let Lookup::Found(f) = f else { panic!("the file could not be read") };
        assert_eq!((f.kind.as_str(), f.size, f.target), ("File", 4, None));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn attribute_values_are_text_or_bytes() {
        assert_eq!(attribute_value(b"system_u:object_r:etc_t:s0\0"), "system_u:object_r:etc_t:s0");
        assert_eq!(attribute_value(b"\x02\0\0\0"), "0x02000000");
        assert_eq!(attribute_value(&[255; 40]), format!("0x{}…", "ff".repeat(32)));
    }

    #[test]
    fn unreadable_output_is_not_zero() {
        // Fields that cannot be parsed: unreadable (not size 0, nor permissions 0)
        let [a, b] = parse_admin("regular file\tx\t644\t0\t0\t1\nNOLINK\nMISSING\n");
        assert!(matches!(a, Lookup::Denied));
        assert!(matches!(b, Lookup::Missing));
        let [a, _] = parse_admin("symbolic link\t3\t777\t0\t0\t1\nLINK\tzz\n");
        assert!(matches!(a, Lookup::Denied));
        assert_eq!(unhex("610a62"), Some(b"a\nb".to_vec()));
        assert_eq!(unhex("6"), None);
    }

    #[test]
    fn permissions_as_ls_shows_them() {
        assert_eq!([0o644, 0o4755, 0o2644, 0o1777, 0o1776].map(mode_string),
            ["rw-r--r-- (644)", "rwsr-xr-x (4755)", "rw-r-Sr-- (2644)", "rwxrwxrwt (1777)", "rwxrwxrwT (1776)"]);
    }
}
