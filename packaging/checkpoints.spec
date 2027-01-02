# RPM package of Checkpoints. Builds from the release archive of the tag;
# the release workflow (.github/workflows/packages.yml) puts it in SOURCES.
Name:           checkpoints
Version:        0.3.1
Release:        1%{?dist}
Summary:        Browse, compare and restore Snapper snapshots
License:        GPL-3.0-or-later
URL:            https://github.com/jsunyermias/Checkpoints
Source0:        https://github.com/jsunyermias/Checkpoints/archive/v%{version}/Checkpoints-%{version}.tar.gz

BuildRequires:  cargo >= 1.92
BuildRequires:  rust >= 1.92
BuildRequires:  gcc
BuildRequires:  make
BuildRequires:  gettext
BuildRequires:  python3
BuildRequires:  pkgconfig(gtk4) >= 4.14
BuildRequires:  pkgconfig(libadwaita-1) >= 1.5
BuildRequires:  gcc-c++
BuildRequires:  cmake
BuildRequires:  cmake(Qt6Widgets) >= 6.8
BuildRequires:  cmake(KF6StatusNotifierItem)
BuildRequires:  cmake(KF6WindowSystem)
BuildRequires:  cmake(LayerShellQt)
BuildRequires:  pkgconfig(wayland-client)
BuildRequires:  pkgconfig(gtk+-3.0)
BuildRequires:  pkgconfig(json-glib-1.0)
BuildRequires:  pkgconfig(gtk-layer-shell-0)
Requires:       gtk4 >= 4.14
Requires:       libadwaita >= 1.5
Requires:       snapper
Requires:       python3
Requires:       polkit
Recommends:     btrfs-progs
Suggests:       lvm2

%description
Browse, compare and restore Snapper snapshots. A GNOME application; administrative operations go through
a Polkit helper.

%package tray-qt
Summary:        Snapper snapshots in the system tray of KDE Plasma
Requires:       %{name}%{?_isa} = %{version}-%{release}
Requires:       plasma-breeze-qt6
Requires:       breeze-icon-theme
Requires:       qt6-qtsvg
Recommends:     qt6-qtwayland

%description tray-qt
The panel of Checkpoints for KDE Plasma, with Qt: it lists, explores, deletes and cleans up the
snapshots of each subvolume, and opens them in Checkpoints.

%package tray-gtk
Summary:        Snapper snapshots in the system tray of XFCE and LXDE
Requires:       %{name}%{?_isa} = %{version}-%{release}
Recommends:     adwaita-icon-theme

%description tray-gtk
The panel of Checkpoints for XFCE and LXDE, with GTK 3: it lists, explores, deletes and cleans up the
snapshots of each subvolume, and opens them in Checkpoints.

# Cargo builds an already stripped binary
%global debug_package %{nil}

%prep
%autosetup -n Checkpoints-%{version}

%build
%make_build PREFIX=%{_prefix} LIBEXECDIR=%{_libexecdir} LOCALEDIR=%{_datadir}/locale
make check-tray-qt check-tray-gtk

%install
%make_install PREFIX=%{_prefix} LIBEXECDIR=%{_libexecdir} LOCALEDIR=%{_datadir}/locale
make install-tray-qt install-tray-gtk LIBEXECDIR=%{_libexecdir} DESTDIR=%{buildroot}
%find_lang snapper-gtk

%files -f snapper-gtk.lang
%license LICENSE
%doc README.md
%{_bindir}/snapper-gtk
%{_libexecdir}/checkpoints-admin
%{_datadir}/polkit-1/actions/io.github.jsunyermias.Checkpoints.admin.policy
%{_datadir}/applications/io.github.jsunyermias.Checkpoints.desktop
%{_datadir}/metainfo/io.github.jsunyermias.Checkpoints.metainfo.xml
%{_datadir}/icons/hicolor/*/*/*.*

%files tray-qt
%license LICENSE
%{_libexecdir}/checkpoints-tray-qt

%files tray-gtk
%license LICENSE
%{_libexecdir}/checkpoints-tray-gtk

%changelog
* Sat Jan 02 2027 jsunyermias - 0.3.1-1
- Version 0.3.1

* Sat Jan 02 2027 jsunyermias - 0.3.0-1
- Version 0.3.0

* Tue Dec 29 2026 jsunyermias - 0.2.18-1
- Version 0.2.18

* Tue Dec 29 2026 jsunyermias - 0.2.17-1
- Version 0.2.17

* Tue Dec 29 2026 jsunyermias - 0.2.16-1
- Version 0.2.16

* Tue Dec 29 2026 jsunyermias - 0.2.15-1
- Version 0.2.15

* Mon Dec 28 2026 jsunyermias - 0.2.14-1
- Version 0.2.14

* Mon Dec 28 2026 jsunyermias - 0.2.13-1
- Version 0.2.13

* Mon Dec 28 2026 jsunyermias - 0.2.12-1
- Version 0.2.12

* Sun Dec 27 2026 jsunyermias - 0.2.11-1
- Version 0.2.11

* Sun Dec 27 2026 jsunyermias - 0.2.10-1
- Version 0.2.10

* Sun Dec 27 2026 jsunyermias - 0.2.9-1
- Version 0.2.9

* Sun Dec 27 2026 jsunyermias - 0.2.8-1
- Version 0.2.8

* Sun Dec 27 2026 jsunyermias - 0.2.7-1
- Version 0.2.7

* Sun Dec 27 2026 jsunyermias - 0.2.6-1
- Version 0.2.6

* Sun Dec 27 2026 jsunyermias - 0.2.5-1
- Version 0.2.5

* Sat Dec 26 2026 jsunyermias - 0.2.4-1
- Version 0.2.4

* Sat Dec 26 2026 jsunyermias - 0.2.3-1
- Version 0.2.3

* Sat Dec 26 2026 jsunyermias - 0.2.2-1
- Version 0.2.2

* Sat Dec 26 2026 jsunyermias - 0.2.1-1
- Version 0.2.1

* Sat Dec 26 2026 jsunyermias - 0.2.0-1
- Version 0.2.0

* Mon Dec 21 2026 jsunyermias - 0.1.0-1
- First release
