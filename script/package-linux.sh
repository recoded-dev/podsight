#!/bin/sh
# Makes a package for Debian and Ubuntu, and an archive for everything else,
# from a built program: script/package-linux.sh target/release/podsight
#
# Run it on the oldest system that it should work on. The package asks for the
# versions of the libraries that are here.
set -eu

[ $# -eq 1 ] || { echo "usage: $0 <program>" >&2; exit 2; }

root=$(cd "$(dirname "$0")/.." && pwd)
program=$(realpath "$1")
version=$(sed -n 's/^version = "\(.*\)"$/\1/p' "$root/Cargo.toml" | head -1)
# The window has the same name. That is how the desktop finds its icon.
id=app.podsight.desktop
out="$root/target/package"
folder="$out/podsight"
name="$out/podsight-linux-$(uname -m)"

rm -rf "$folder" "$out/deb"
install -D -m 755 "$program" "$folder/bin/podsight"
install -D -m 644 "$root/assets/icon.svg" "$folder/share/icons/hicolor/scalable/apps/$id.svg"
install -D -m 644 "$root/LICENSE" "$folder/share/doc/podsight/copyright"
mkdir -p "$folder/share/applications"
cat > "$folder/share/applications/$id.desktop" <<DESKTOP
[Desktop Entry]
Type=Application
Name=PodSight
GenericName=Kubernetes Client
Comment=See what is going on in a Kubernetes cluster
Exec=podsight
Icon=$id
Terminal=false
Categories=Development;
Keywords=kubernetes;k8s;kubectl;cluster;pods;containers;
StartupWMClass=$id
DESKTOP
tar -czf "$name.tar.gz" --owner=0 --group=0 -C "$out" podsight

mkdir -p "$out/deb/debian" "$out/deb/root/DEBIAN"
cp -r "$folder" "$out/deb/root/usr"
# Looks up which packages have the libraries that the program was linked with.
cd "$out/deb"
printf 'Source: podsight\n\nPackage: podsight\nArchitecture: any\n' > debian/control
libraries=$(dpkg-shlibdeps -O root/usr/bin/podsight | sed -n 's/^shlibs:Depends=//p')
[ -n "$libraries" ] || { echo "no libraries found" >&2; exit 1; }
cat > root/DEBIAN/control <<CONTROL
Package: podsight
Version: $version
Architecture: $(dpkg --print-architecture)
Maintainer: PodSight <https://github.com/recoded-dev/podsight/issues>
Installed-Size: $(du -sk root/usr | cut -f1)
Depends: $libraries, libvulkan1
Recommends: mesa-vulkan-drivers, fonts-dejavu-core
Section: devel
Priority: optional
Homepage: https://github.com/recoded-dev/podsight
Description: Kubernetes client that explains what is going on
 Shows what is in a Kubernetes cluster, with logs, YAML and what is wrong, and
 asks before it changes anything. It talks only to the clusters you pick.
CONTROL
dpkg-deb --root-owner-group --build root "$name.deb"
