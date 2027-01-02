//! What is installed on top of Checkpoints in packages of their own (the extension and the panels of the
//! system tray), and their new versions. PackageKit does it, with the repositories that the system
//! already has: on Debian and Ubuntu, that of Checkpoints (see packaging/build-apt-repo.sh).
//! Nothing else is downloaded, and only signed packages are installed.
use futures_util::{future, StreamExt};
use zbus::zvariant::OwnedObjectPath;
use zbus::{proxy, Connection};

/// Those that need Checkpoints.
const COMPANIONS: [&str; 3] = ["checkpoints-extension", "checkpoints-tray-gtk", "checkpoints-tray-qt"];

// PackageKit, pk-enum.h: filters and flags are bits, the rest are numbers
const FILTER_NONE: u64 = 1 << 1;
const FILTER_INSTALLED: u64 = 1 << 2;
const ONLY_TRUSTED: u64 = 1 << 1;
const EXIT_SUCCESS: u32 = 1;
const ERROR_NO_PACKAGES_TO_UPDATE: u32 = 27;
const ERROR_NOT_AUTHORIZED: u32 = 48;

#[proxy(
    interface = "org.freedesktop.PackageKit",
    default_service = "org.freedesktop.PackageKit",
    default_path = "/org/freedesktop/PackageKit",
    gen_blocking = false
)]
trait PackageKit {
    fn create_transaction(&self) -> zbus::Result<OwnedObjectPath>;
}

#[proxy(
    interface = "org.freedesktop.PackageKit.Transaction",
    default_service = "org.freedesktop.PackageKit",
    gen_blocking = false
)]
trait Transaction {
    fn set_hints(&self, hints: &[&str]) -> zbus::Result<()>;
    fn resolve(&self, filter: u64, packages: &[&str]) -> zbus::Result<()>;
    fn refresh_cache(&self, force: bool) -> zbus::Result<()>;
    fn get_updates(&self, filter: u64) -> zbus::Result<()>;
    fn update_packages(&self, flags: u64, packages: &[&str]) -> zbus::Result<()>;
}

enum Work<'a> {
    Resolve(&'a [&'a str]),
    Refresh,
    Updates,
    Update(&'a [&'a str]),
}

/// The packages that it answers, as `name;version;architecture;origin`.
async fn run(bus: &Connection, work: Work<'_>) -> zbus::Result<Vec<String>> {
    let path = PackageKitProxy::new(bus).await?.create_transaction().await?;
    let transaction = TransactionProxy::builder(bus).path(path)?.cache_properties(zbus::proxy::CacheProperties::No).build().await?;
    // Before asking: the answer may arrive at once
    let mut signals = transaction.inner().receive_all_signals().await?;
    let mut owner = transaction.inner().receive_owner_changed().await?;
    // Only what the user asks for may ask for the password
    let interactive = format!("interactive={}", matches!(work, Work::Update(_)));
    transaction.set_hints(&["background=false", &interactive]).await?;
    match work {
        Work::Resolve(names) => transaction.resolve(FILTER_INSTALLED, names).await?,
        Work::Refresh => transaction.refresh_cache(false).await?,
        Work::Updates => transaction.get_updates(FILTER_NONE).await?,
        Work::Update(packages) => transaction.update_packages(ONLY_TRUSTED, packages).await?,
    }
    let (mut found, mut error) = (Vec::new(), None);
    loop {
        let signal = match future::select(signals.next(), owner.next()).await {
            future::Either::Left((Some(signal), _)) => signal,
            _ => return Err(zbus::Error::Failure("PackageKit has stopped".into())),
        };
        let (header, body) = (signal.header(), signal.body());
        match header.member().map(|name| name.as_str()) {
            Some("Package") => found.push(body.deserialize::<(u32, String, String)>()?.1),
            Some("ErrorCode") => error = Some(body.deserialize::<(u32, String)>()?),
            Some("Finished") => {
                let (exit, _) = body.deserialize::<(u32, u32)>()?;
                return match error {
                    Some((ERROR_NO_PACKAGES_TO_UPDATE, _)) => Ok(Vec::new()),
                    Some((ERROR_NOT_AUTHORIZED, _)) => Err(zbus::Error::Failure(crate::i18n::tr("Not authorized").into())),
                    Some((_, details)) => Err(zbus::Error::Failure(details)),
                    None if exit == EXIT_SUCCESS => Ok(found),
                    None => Err(zbus::Error::Failure(format!("PackageKit: {exit}"))),
                };
            }
            _ => {}
        }
    }
}

/// The name and the version, without what each distribution adds to it.
fn parts(package: &str) -> Option<(&str, Vec<u32>)> {
    let (name, rest) = package.split_once(';')?;
    Some((name, number(rest.split([';', '-']).next()?)?))
}

/// To compare versions. `None` if it is not one of ours.
pub fn number(version: &str) -> Option<Vec<u32>> {
    version.split('.').map(|n| n.parse().ok()).collect()
}

/// The new versions of the installed ones, for `update`. `own` is the version of Checkpoints:
/// if one is older, what the repositories have is read again.
pub async fn updates(own: &str) -> zbus::Result<Vec<String>> {
    let bus = Connection::system().await?;
    let installed = run(&bus, Work::Resolve(&COMPANIONS)).await?;
    if installed.is_empty() {
        return Ok(installed);
    }
    if installed.iter().any(|p| parts(p).is_some_and(|(_, version)| Some(version) < number(own))) {
        // Without network, with what was known
        if let Err(e) = run(&bus, Work::Refresh).await {
            glib::g_debug!("snapper-gtk", "RefreshCache: {e}");
        }
    }
    Ok(newer(&installed, run(&bus, Work::Updates).await?))
}

fn newer(installed: &[String], available: Vec<String>) -> Vec<String> {
    available.into_iter().filter(|new| {
        parts(new).is_some_and(|(name, version)| {
            COMPANIONS.contains(&name) && installed.iter().filter_map(|p| parts(p)).any(|(n, v)| n == name && v < version)
        })
    }).collect()
}

/// As they are called for the user.
pub fn names(packages: &[String]) -> String {
    packages.iter().filter_map(|p| p.split(';').next())
        .map(|name| if name == COMPANIONS[0] { "Checkpoints Extension" } else { name })
        .collect::<Vec<_>>().join(", ")
}

/// With what they need: a newer Checkpoints too, if it is the case.
pub async fn update(packages: &[String]) -> zbus::Result<()> {
    let packages: Vec<&str> = packages.iter().map(String::as_str).collect();
    run(&Connection::system().await?, Work::Update(&packages)).await.map(drop)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_newer_versions_of_what_is_installed() {
        let list = |packages: &[&str]| packages.iter().map(|p| p.to_string()).collect::<Vec<_>>();
        let installed = list(&["checkpoints-extension;0.3.0;all;installed", "checkpoints-tray-qt;0.3.1-1.fc44;x86_64;installed"]);
        let available = list(&[
            "bash;9.9.9;amd64;debian", "checkpoints;0.3.1;amd64;checkpoints", "checkpoints-extension;0.3.10;all;checkpoints",
            "checkpoints-tray-qt;0.3.1-1.fc44;x86_64;x", "checkpoints-tray-gtk;0.3.1;amd64;checkpoints", "odd",
        ]);
        let found = newer(&installed, available);
        assert_eq!(found, ["checkpoints-extension;0.3.10;all;checkpoints"]);
        assert_eq!(names(&found), "Checkpoints Extension");
        assert!(number("0.3.10") > number("0.3.9") && number("0.3.1~rc").is_none());
    }
}
