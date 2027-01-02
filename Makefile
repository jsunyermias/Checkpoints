# Build and install Checkpoints.
#   make                     build (release) and compile the translations
#   make check               run the tests and check the translations
#   make install             install under PREFIX (default /usr/local)
#   make uninstall
# Checkpoints Extension, for GNOME Shell, is installed separately and needs the application:
#   make extension           package it, to be installed by each user
#   make install-extension   install it under PREFIX, for every user
#   make uninstall-extension
# The panel of the system tray is another program, with Qt for KDE Plasma and with GTK 3 for XFCE and LXDE:
#   make tray-qt             build it (and check-tray-qt)
#   make install-tray-qt     install it under PREFIX
#   make uninstall-tray-qt
#   make tray-gtk, check-tray-gtk, install-tray-gtk, uninstall-tray-gtk
# Packages: make PREFIX=/usr && make install PREFIX=/usr DESTDIR="$pkgdir"
# PREFIX, LIBEXECDIR and LOCALEDIR are built into the program: give the same
# values to make and to make install.

PREFIX ?= /usr/local
BINDIR ?= $(PREFIX)/bin
LIBEXECDIR ?= $(PREFIX)/libexec
DATADIR ?= $(PREFIX)/share
LOCALEDIR ?= $(DATADIR)/locale
# polkit only reads /usr/share and /etc: a local install uses /etc
ifeq ($(PREFIX),/usr)
POLKITDIR ?= $(DATADIR)/polkit-1/actions
else
POLKITDIR ?= /etc/polkit-1/actions
endif
CARGO ?= cargo
CARGOFLAGS ?= --locked
# release, or debug for quick development builds
PROFILE ?= release

APP := snapper-gtk
ID := io.github.jsunyermias.Checkpoints
HELPER := checkpoints-admin
CARGO_PROFILE := $(if $(filter release,$(PROFILE)),--release,)

# Where cargo leaves the program: $CARGO_TARGET_DIR, or what its configuration says
TARGET = $(shell $(CARGO) metadata --no-deps --offline --format-version 1 2>/dev/null | \
	python3 -c 'import json, sys; print(json.load(sys.stdin)["target_directory"])' 2>/dev/null || echo target)

# What says for which paths it was built goes last: it has to be complete to be installed
all: program build/$(HELPER) build/$(ID).admin.policy translations
	cp "$(TARGET)/$(PROFILE)/$(APP)" build/$(APP).new
	mv build/$(APP).new build/$(APP)
	echo '$(PROFILE) $(LIBEXECDIR) $(LOCALEDIR)' > build/paths

program:
	rm -f build/paths
	LIBEXECDIR=$(LIBEXECDIR) LOCALEDIR=$(LOCALEDIR) $(CARGO) build $(CARGO_PROFILE) $(CARGOFLAGS)

build/$(HELPER): program
	mkdir -p build
	{ echo '#!/usr/bin/python3 -IS'; cat core/src/admin_helper.py; } > $@

build/$(ID).admin.policy: data/$(ID).admin.policy.in program
	mkdir -p build
	sed 's|@LIBEXECDIR@|$(LIBEXECDIR)|g' $< > $@

translations:
	rm -rf build/locale.new
	python3 tools/build-languages.py build/locale.new
	rm -rf build/locale # none of a language that is no longer there
	mv build/locale.new build/locale

check: translations
	$(CARGO) test --workspace $(CARGOFLAGS)
	python3 -B tests/admin_helper.py
	@if command -v gjs >/dev/null; then gjs -m tests/extension.js; else echo "gjs not found: extension tests skipped"; fi

verify-build:
	@test "$$(cat build/paths 2>/dev/null)" = '$(PROFILE) $(LIBEXECDIR) $(LOCALEDIR)' || \
		{ echo 'Built for other paths: run make with the same PREFIX (and PROFILE) first' >&2; exit 1; }

install-permissions: verify-build
	install -Dm755 build/$(HELPER) $(DESTDIR)$(LIBEXECDIR)/$(HELPER)
	install -Dm644 build/$(ID).admin.policy $(DESTDIR)$(POLKITDIR)/$(ID).admin.policy

# copy FOLDER,FILES,DESTINATION: `find -exec` would end well although some could not be copied
copy = to='$(3)'; case "$$to" in /*) ;; *) to="$$PWD/$$to";; esac; \
	cd $(1) && find $(2) -type f -print0 | xargs -0 -I '{}' install -Dm644 '{}' "$$to/{}"

install: install-permissions
	install -Dm755 build/$(APP) $(DESTDIR)$(BINDIR)/$(APP)
	install -Dm644 data/$(ID).desktop $(DESTDIR)$(DATADIR)/applications/$(ID).desktop
	install -Dm644 data/$(ID).metainfo.xml $(DESTDIR)$(DATADIR)/metainfo/$(ID).metainfo.xml
	$(call copy,data/icons,hicolor,$(DESTDIR)$(DATADIR)/icons)
	$(call copy,build/locale,. -name '$(APP).mo',$(DESTDIR)$(LOCALEDIR))

uninstall: verify-build
	rm -f $(DESTDIR)$(BINDIR)/$(APP) $(DESTDIR)$(LIBEXECDIR)/$(HELPER)
	rm -f $(DESTDIR)$(POLKITDIR)/$(ID).admin.policy
	rm -f $(DESTDIR)$(DATADIR)/applications/$(ID).desktop $(DESTDIR)$(DATADIR)/metainfo/$(ID).metainfo.xml
	(cd data/icons && find hicolor -type f -print0) | xargs -0 -I '{}' rm -f '$(DESTDIR)$(DATADIR)/icons/{}'
	rm -f $(DESTDIR)$(LOCALEDIR)/*/LC_MESSAGES/$(APP).mo

clean:
	rm -rf build
	$(CARGO) clean

.PHONY: all program translations check verify-build install-permissions install uninstall clean

# Run the development build without changing the installed app's preferences.
preview:
	$(MAKE) PROFILE=debug all
	mkdir -p .preview/$(APP)/locales
	cp -R build/locale/. .preview/$(APP)/locales/
	XDG_CONFIG_HOME="$(CURDIR)/.preview" CHECKPOINTS_PREVIEW=1 build/$(APP) $(ARGS)

.PHONY: preview

# Checkpoints Extension, for GNOME Shell. Nothing of the application depends on it, and it does
# not need the application to be built. As a package for `gnome-extensions install`
UUID := checkpoints@jsunyermias.github.io
EXTENSION := build/extension/$(UUID)

extension: translations
	rm -rf $(EXTENSION) $(EXTENSION).new build/$(UUID).shell-extension.zip
	mkdir -p $(EXTENSION).new
	cp -R extension/. $(EXTENSION).new/
	cp LICENSE $(EXTENSION).new/
	@# Those that the application installs (see src/companion.rs) and those that they import
	@grep -q '"\.\./extension/' src/companion.rs
	@{ grep -o '"\.\./extension/[^"]*"' src/companion.rs | cut -d/ -f3- | tr -d '"'; \
		grep -hoE "(from|import) *['\"]\./[^'\"]*" extension/*.js | cut -d/ -f2-; } | sort -u | while read -r file; do \
		test -f "$(EXTENSION).new/$$file" || { echo "The extension lacks $$file" >&2; exit 1; }; done
	cp -R build/locale $(EXTENSION).new/locale
	mv $(EXTENSION).new $(EXTENSION) # only what is complete can be installed
	cd $(EXTENSION) && python3 -m zipfile -c ../../$(UUID).shell-extension.zip *

# Tries it, with the development build, in a GNOME Shell inside a window (GNOME 48; from 49 on with mutter-devkit): neither the
# extension nor the application is installed, and the settings of the session are not touched.
SHARE = $(CURDIR)/.preview/share

preview-extension: extension
	$(MAKE) PROFILE=debug all
	rm -rf .preview/share
	mkdir -p .preview/share/gnome-shell/extensions .preview/share/applications .preview/glib-2.0/settings
	mkdir -p .preview/$(APP)/locales
	cp -R build/locale/. .preview/$(APP)/locales/
	cp -R $(EXTENSION) .preview/share/gnome-shell/extensions/
	cp -R data/icons .preview/share/icons
	sed '/^TryExec=/d; s|^Exec=$(APP)|Exec=env CHECKPOINTS_PREVIEW=1 "$(CURDIR)/build/$(APP)"|' data/$(ID).desktop \
		> .preview/share/applications/$(ID).desktop
	test -f .preview/glib-2.0/settings/keyfile || printf '%s\n' '[org/gnome/shell]' \
		"enabled-extensions=['$(UUID)']" "welcome-dialog-last-shown-version='99'" > .preview/glib-2.0/settings/keyfile
	XDG_CONFIG_HOME="$(CURDIR)/.preview" GSETTINGS_BACKEND=keyfile MUTTER_DEBUG_DUMMY_MODE_SPECS=1280x800 \
		XDG_DATA_DIRS="$(SHARE):$${XDG_DATA_DIRS:-/usr/local/share:/usr/share}" \
		dbus-run-session -- gnome-shell $$(gnome-shell --help | grep -q -e --devkit && echo --devkit || echo --nested) --wayland

# The panels of the system tray (tray/), which `snapper-gtk --tray` looks for in LIBEXECDIR
CMAKE ?= cmake
CC ?= cc
TRAY := checkpoints-tray
TRAY_GTK_LIBRARIES := gtk+-3.0 json-glib-1.0 gio-unix-2.0 gtk-layer-shell-0
TRAY_GTK_CFLAGS = -std=gnu11 -O2 -Wall -Wextra $$(pkg-config --cflags $(TRAY_GTK_LIBRARIES)) $(CPPFLAGS) $(CFLAGS)
TRAY_GTK_LDLIBS = $(LDFLAGS) $$(pkg-config --libs $(TRAY_GTK_LIBRARIES))

tray-qt:
	$(CMAKE) -S tray/qt -B build/tray-qt $(CMAKEFLAGS)
	$(CMAKE) --build build/tray-qt

tray-gtk:
	@pkg-config --exists --print-errors $(TRAY_GTK_LIBRARIES)
	mkdir -p build/tray-gtk
	$(CC) $(TRAY_GTK_CFLAGS) -o build/tray-gtk/$(TRAY)-gtk $(addprefix tray/gtk/,main.c icon.c menu.c place.c) $(TRAY_GTK_LDLIBS)
	$(CC) $(TRAY_GTK_CFLAGS) -o build/tray-gtk/$(TRAY)-gtk-test $(addprefix tray/gtk/,test.c place.c) $(TRAY_GTK_LDLIBS)

check-tray-qt check-tray-gtk: check-tray-%: tray-%
	build/tray-$*/$(TRAY)-$*-test

install-tray-qt install-tray-gtk: install-tray-%:
	@test -x build/tray-$*/$(TRAY)-$* || { echo 'Run make tray-$* first' >&2; exit 1; }
	install -Dm755 build/tray-$*/$(TRAY)-$* $(DESTDIR)$(LIBEXECDIR)/$(TRAY)-$*

uninstall-tray-qt uninstall-tray-gtk: uninstall-tray-%:
	rm -f $(DESTDIR)$(LIBEXECDIR)/$(TRAY)-$*

.PHONY: $(foreach target,tray check-tray install-tray uninstall-tray,$(target)-qt $(target)-gtk)

# Not for a user: `make extension` and `gnome-extensions install` do that
SYSTEM_EXTENSION = $(DESTDIR)$(DATADIR)/gnome-shell/extensions/$(UUID)

install-extension:
	@test -f $(EXTENSION)/metadata.json || { echo 'Run make extension first' >&2; exit 1; }
	$(call copy,$(EXTENSION),.,$(SYSTEM_EXTENSION))

uninstall-extension:
	rm -rf $(SYSTEM_EXTENSION)

.PHONY: extension install-extension uninstall-extension preview-extension

# Optional, once and as root after `make preview`: with these two files Polkit asks for the password
# with the message of the application in the preview too. Again if the helper changes. They do not
# touch the installed application. Nothing is built here.
DEVEL_HELPER = $(DESTDIR)$(LIBEXECDIR)/$(HELPER)-devel
DEVEL_POLICY = $(DESTDIR)$(POLKITDIR)/$(ID).Devel.admin.policy

preview-permissions:
	@test -f build/$(HELPER) && test -f build/$(ID).admin.policy || { echo 'Run make preview first' >&2; exit 1; }
	install -Dm755 build/$(HELPER) $(DEVEL_HELPER)
	install -dm755 $(DESTDIR)$(POLKITDIR)
	sed 's|"$(ID)\.admin"|"$(ID).Devel.admin"|; s|/$(HELPER)<|/$(HELPER)-devel<|' build/$(ID).admin.policy > $(DEVEL_POLICY)
	chmod 644 $(DEVEL_POLICY)

remove-preview-permissions:
	rm -f $(DEVEL_HELPER) $(DEVEL_POLICY)

.PHONY: preview-permissions remove-preview-permissions
