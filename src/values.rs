//! What can be written in the settings and in a new configuration.

use std::collections::HashMap;

pub(crate) fn valid_limit(s: &str) -> bool {
    let num = |p: &str| p.parse::<u64>().ok().filter(|_| p.bytes().all(|c| c.is_ascii_digit()));
    match s.split_once('-') {
        Some((a, b)) => matches!((num(a), num(b)), (Some(a), Some(b)) if a <= b),
        None => num(s).is_some(),
    }
}

/// A fraction of the filesystem, or a size with its unit (`20GiB`, `1.5 T`) that fits in 64 bits.
pub(crate) fn valid_size(s: &str) -> bool {
    let end = s.find(|c: char| !c.is_ascii_digit() && c != '.').unwrap_or(s.len());
    let (number, unit) = (s[..end].parse::<f64>(), s[end..].trim().to_ascii_lowercase());
    let Ok(number) = number else { return false };
    if unit.is_empty() {
        return number <= 1.0;
    }
    let power = unit.chars().next().and_then(|c| "bkmgtpe".find(c)).filter(|p| match &unit[1..] {
        "" => true,
        "b" | "ib" => *p > 0,
        _ => false,
    });
    power.is_some_and(|p| number * 1024f64.powi(p as i32) < 18_446_744_073_709_551_616.0)
}

pub(crate) fn snapshots_path(subvolume: &str) -> String {
    format!("{}/.snapshots", subvolume.trim_end_matches('/'))
}

/// “root” for “/”: Debian's and others' package managers look for that name. Otherwise, the
/// last folder.
pub(crate) fn config_name(subvolume: &str) -> String {
    let name = match subvolume.trim_end_matches('/').rsplit('/').next() {
        None | Some("") => return "root".into(),
        Some("root") => return "root-home".into(),
        Some(last) => last,
    };
    let name: String = name.chars().map(|c| if c.is_ascii_alphanumeric() || matches!(c, '_' | '.') { c } else { '-' }).collect();
    // Nothing is left of a name in another alphabet: it is up to the user
    name.trim_matches(['.', '-']).to_owned()
}

/// Those the helper accepts (NAME).
pub(crate) fn valid_name(name: &str) -> bool {
    name.starts_with(|c: char| c.is_ascii_alphanumeric() || c == '_')
        && name.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
}

/// Names as snapper takes them: separated by spaces (also accepted: commas).
pub(crate) fn name_list(text: &str) -> String {
    text.replace(',', " ").split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Access of a new configuration. Without users or groups, that of the template stays.
pub(crate) fn access_changes(users: &str, groups: &str, files: bool) -> HashMap<String, String> {
    let mut changes: HashMap<String, String> = [("ALLOW_USERS", users), ("ALLOW_GROUPS", groups)]
        .into_iter()
        .map(|(key, text)| (key.to_owned(), name_list(text)))
        .filter(|(_, names)| !names.is_empty())
        .collect();
    if !changes.is_empty() {
        changes.insert("SYNC_ACL".into(), if files { "yes" } else { "no" }.into());
    }
    changes
}

/// Whether a configuration can be created with this.
pub(crate) fn can_create(name: &str, path: &str) -> bool {
    valid_name(name) && path.starts_with('/')
}

/// The path of a subvolume without the slashes at the end.
pub(crate) fn clean_path(path: &str) -> &str {
    Some(path.trim_end_matches('/')).filter(|p| !p.is_empty()).unwrap_or("/")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn suggested_names() {
        assert_eq!(["/", "/root", "/home", "/var/log", "/srv/my data", "/home/me/.cache", "/data/", "/srv/ñu.x", "/srv/数据"].map(config_name),
            ["root", "root-home", "home", "log", "my-data", "cache", "data", "u.x", ""]);
        assert!(["root", "my-data", "a.b", "_x"].iter().all(|n| valid_name(n)));
        assert!(["", "-x", ".x", "a b", "a/b", "ñu"].iter().all(|n| !valid_name(n)));
    }

    #[test]
    fn limits_that_snapper_understands() {
        assert!(["0", "10", "2-10", "5-5"].iter().all(|l| valid_limit(l)));
        assert!(["", "-", "10-2", "a", "+1", "1-", "18446744073709551616", "18446744073709551616-1"].iter().all(|l| !valid_limit(l)));
        assert!(["0.5", "1", "20GiB", "1.5 TiB", "300 mb", "15.9 E", "5 B"].iter().all(|l| valid_size(l)));
        assert!(["", "a lot", "GiB", "20 apples", "1000", "-1", "nan", "16EiB", "20000 PB", "1 i", "1 bb", "1 ñ"].iter().all(|l| !valid_size(l)));
    }

    #[test]
    fn access_of_a_new_configuration() {
        use super::access_changes;
        assert!(access_changes("", " , ", true).is_empty());
        let changes = access_changes(" jo,maria  ana ", "", true);
        assert_eq!(changes.len(), 2);
        assert_eq!(changes["ALLOW_USERS"], "jo maria ana");
        assert_eq!(changes["SYNC_ACL"], "yes");
        let changes = access_changes("", "wheel", false);
        assert_eq!((changes["ALLOW_GROUPS"].as_str(), changes["SYNC_ACL"].as_str()), ("wheel", "no"));
    }

    #[test]
    fn data_of_a_new_configuration() {
        assert!(can_create("home", "/home") && can_create("root", "/"));
        assert!(!can_create("home", "home") && !can_create("", "/home") && !can_create("a b", "/home") && !can_create("home", ""));
        assert_eq!(["/", "//", "/home", "/home//", "/a/b/"].map(clean_path), ["/", "/", "/home", "/home", "/a/b"]);
    }
}
