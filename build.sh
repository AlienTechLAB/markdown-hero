#!/bin/bash
# Builds the release binary and packs it into a .deb next to this script.
set -euo pipefail
cd "$(dirname "${BASH_SOURCE[0]}")"

export CARGO_TARGET_DIR="$PWD/target"
cargo build --release --locked

package=markdown-hero
app_id=local.MarkdownHero
version=$(cargo pkgid | sed 's/.*[#@]//')
arch=$(dpkg --print-architecture)
maintainer="$(git config user.name || echo unknown) <$(git config user.email || echo unknown@localhost)>"

out=target/deb
root=$out/root
deb=${package}_${version}_${arch}.deb
rm -rf "$out"
mkdir -p "$out/debian"

install -Dm755 -s "target/release/$package" "$root/usr/bin/$package"
install -Dm644 "$app_id.desktop" "$root/usr/share/applications/$app_id.desktop"
install -Dm644 "$app_id.svg" "$root/usr/share/icons/hicolor/scalable/apps/$app_id.svg"
# The license of the draw.io viewer asks for a copy.
for file in LICENSE README.md; do
    install -Dm644 "vendor/drawio/$file" "$root/usr/share/doc/$package/drawio/$file"
done

# dpkg-shlibdeps finds the packages that own the libraries the binary links to.
# It insists on a debian/control file in the current directory.
printf 'Source: %s\n\nPackage: %s\nArchitecture: any\n' "$package" "$package" \
    > "$out/debian/control"
shlibs=$(cd "$out" && dpkg-shlibdeps -O "root/usr/bin/$package")
depends=$(sed -n 's/^shlibs:Depends=//p' <<< "$shlibs")
[[ -n $depends ]] || { echo "Could not determine dependencies" >&2; exit 1; }

# The package was called markdown-viewer up to version 1.10.0.
install -d -m755 "$root/DEBIAN"
cat > "$root/DEBIAN/control" <<CONTROL
Package: $package
Version: $version
Architecture: $arch
Maintainer: $maintainer
Installed-Size: $(du -sk "$root/usr" | cut -f1)
Depends: $depends, librsvg2-common
Conflicts: markdown-viewer
Replaces: markdown-viewer
Provides: markdown-viewer
Section: text
Priority: optional
Description: View, edit and print Markdown and text files
 A small GTK application for reading, editing and printing Markdown files.
CONTROL

# Normalise directory modes in case of a restrictive umask.
find "$root" -type d -exec chmod 755 {} +
chmod 644 "$root/DEBIAN/control"
dpkg-deb --root-owner-group --build "$root" "$deb"

cat <<DONE

Install:    sudo apt install --reinstall ./$deb
Uninstall:  sudo apt remove $package
DONE
