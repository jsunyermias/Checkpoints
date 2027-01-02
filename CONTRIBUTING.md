# Contributing to Checkpoints

[README](README.md) · [User guide](docs/GUIDE.md) · [Screenshots](docs/SCREENSHOTS.md) · [Reference](docs/DETAILS.md) · [Architecture](docs/ARCHITECTURE.md) · [Security](SECURITY.md) · [Translations](TRANSLATIONS.md) · **Contributing**

---

> [!NOTE]
> AI coding agents have written and maintained this project under human
> supervision.

Review the actual change, its test evidence and the effect on
user data before accepting a contribution.

Start with [the architecture](docs/ARCHITECTURE.md). Describe the user-visible
problem, supported backend versions and verification steps in the pull request.
For a regression, add a test that would have failed before the change.

## Checks

Run from the repository root with the dependencies in README.md. The tests of the
extension need `gjs`, and are skipped without it.

```sh
python3 -B tools/version.py check
python3 -B tools/test-release.py
make check
bash tests/install.sh
cargo clippy --locked --all-targets -- -D warnings
desktop-file-validate data/*.desktop
appstreamcli validate --no-net data/*.metainfo.xml
```

The release test regenerates the template and builds translations in a temporary
versioned folder. It leaves the working tree unchanged. For an offline build,
use `cargo vendor --locked` with a prepared cache and the source configuration
printed by Cargo. Pass `CARGOFLAGS="--locked --offline"` to make.

## Documentation

Update it in the same change as the behavior:

- `docs/GUIDE.md`: how to use it and common problems. For those who use the application.
- `docs/DETAILS.md`: what each part does, its limits and the source files.
- `docs/ARCHITECTURE.md` and `SECURITY.md`: processes, the helper and its operations.
- `docs/SCREENSHOTS.md`: in English, with sample data, never with real names or paths.
- `TRANSLATIONS.md`: after changing a text, update every catalog.

## Packaging and releases

1. Run `python3 tools/version.py set X.Y.Z` once for a new version. Review the
   lockfile, gettext template, AppStream release entry (describe the changes in it), RPM changelog, PKGBUILD and metadata of
   the extension. Check with
   `python3 tools/version.py check X.Y.Z`.
2. Build from a clean tree. Inspect a staged installation before installing it.

   ```sh
   make PREFIX=/usr
   stage=$(mktemp -d)
   make install PREFIX=/usr DESTDIR="$stage"
   find "$stage" -type f
   ```

3. Inspect the package artifacts from the branch workflow. Verify installation,
   launch, authentication, translations and removal in disposable systems.
   Checkpoints Extension has its own `.deb`, which depends on the one of the application, and a zip.
   There is no RPM or Arch package of it. The panels of the system tray have their own packages in the three.
   Fedora uses the spec in `packaging/`. Arch uses its PKGBUILD. The Debian build runs
   `packaging/build-deb.sh` on Ubuntu 24.04. When the Fedora of the workflow changes, update the
   README and the guide.
4. After approval, a pushed `vX.Y.Z` tag runs the publishing job in
   `.github/workflows/packages.yml`. Confirm that all expected packages and
   the source archive appear in the release.
5. Then `.github/workflows/apt.yml` publishes its `.deb` packages in the APT repository, in GitHub Pages, with
   `packaging/build-apt-repo.sh`. It only has the latest version. It signs with the secret `APT_SIGNING_KEY`, an
   armored GnuPG secret key without a passphrase. Keep a copy of it outside GitHub: with another key, those who
   already use the repository would have to install `checkpoints-repository` again by hand.
