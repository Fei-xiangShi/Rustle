Name: rustle
Version: @VERSION@
Release: 1
Summary: Native music player for local libraries and NetEase Cloud Music
License: AGPL-3.0-or-later
URL: @HOME@
Source0: rustle_%{version}_amd64.deb
ExclusiveArch: x86_64
BuildRequires: binutils
BuildRequires: hicolor-icon-theme
BuildRequires: xz
Requires: hicolor-icon-theme
Requires: libxkbcommon-x11.so.0()(64bit)
Requires: libwayland-client.so.0()(64bit)
Requires: libX11.so.6()(64bit)
Requires: libXcursor.so.1()(64bit)
Requires: libXi.so.6()(64bit)
Requires: libXrandr.so.2()(64bit)
Requires: libEGL.so.1()(64bit)

%description
Rustle plays local music and NetEase Cloud Music with synchronized lyrics.
This package redistributes the upstream Linux binary.

%prep
echo '@DEB@  %{SOURCE0}' | sha256sum -c -

%install
mkdir -p %{buildroot}
ar p %{SOURCE0} data.tar.xz | tar -xJ -C %{buildroot}
install -Dm644 %{buildroot}/usr/share/doc/rustle/copyright %{buildroot}%{_licensedir}/rustle/LICENSE
rm -r %{buildroot}/usr/share/doc/rustle

%files
%license %{_licensedir}/rustle
%{_bindir}/rustle
%{_datadir}/applications/life.fxs.rustle.desktop
%{_datadir}/metainfo/life.fxs.rustle.metainfo.xml
%{_datadir}/icons/hicolor/256x256/apps/life.fxs.rustle.png
