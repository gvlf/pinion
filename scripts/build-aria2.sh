#!/usr/bin/env bash
set -euo pipefail

platform=${1:?Specify linux or windows}
destination=${2:?Specify an output directory}
version=1.37.0
origin="https://github.com/aria2/aria2/releases/download/release-$version"
source_archive="aria2-$version.tar.xz"
source_sha=60a420ad7085eb616cb6e2bdf0a7206d68ff3d37fb5a956dc44242eb2f79b66b
windows_archive="aria2-$version-win-64bit-build1.zip"
windows_sha=67d015301eef0b612191212d564c5bb0a14b5b9c4796b76454276a4d28d9b288
openssl_version=3.5.10
openssl_archive="openssl-$openssl_version.tar.gz"
openssl_sha=809c73022dfbda5dc7c6c6908cb838d59cbbace61c02f4e6b5cbf0b3c456ca03

mkdir -p "$destination"
destination=$(cd "$destination" && pwd)
scratch=$(mktemp -d)
trap 'rm -rf -- "$scratch"' EXIT
cd "$scratch"

download() {
    local name=$1 sha=$2 base=${3:-$origin}
    curl --fail --silent --show-error --location --retry 3 --proto '=https' --proto-redir '=https' "$base/$name" --output "$name"
    printf '%s  %s\n' "$sha" "$name" | sha256sum -c
}

case "$platform" in
    linux)
        download "$source_archive" "$source_sha"
        download "$openssl_archive" "$openssl_sha" "https://github.com/openssl/openssl/releases/download/openssl-$openssl_version"
        tar -xf "$openssl_archive"
        tls="$scratch/tls"
        # aria2 uses the legacy provider for BitTorrent's peer handshake. Build the
        # provider into libcrypto so the executable can run without OpenSSL modules.
        (
            cd "openssl-$openssl_version"
            CFLAGS='-O2 -g0' ./Configure linux-x86_64 no-shared no-module no-tests no-docs \
                --prefix="$tls" --openssldir=/etc/ssl --libdir=lib
            make -j "${PINION_ARIA_BUILD_JOBS:-4}"
            make install_sw
        )
        tar -xf "$source_archive"
        cp "$source_archive" "$openssl_archive" "$destination/"
        cd "aria2-$version"
        PKG_CONFIG_PATH="$tls/lib/pkgconfig" CPPFLAGS="-I$tls/include" \
            LDFLAGS="-static -L$tls/lib" CXXFLAGS='-O2 -g0' ./configure \
            --disable-nls --disable-metalink --with-openssl --without-gnutls \
            --without-libnettle --without-libgmp --without-libgcrypt \
            --without-libxml2 --without-libexpat --without-libcares --without-libssh2
        make -j "${PINION_ARIA_BUILD_JOBS:-4}" LDFLAGS="-all-static -L$tls/lib"
        strip -o "$destination/aria2-$version-linux-x86_64" src/aria2c
        chmod +x "$destination/aria2-$version-linux-x86_64"
        "$destination/aria2-$version-linux-x86_64" --version
        cp COPYING "$destination/ARIA2-COPYING.txt"
        ;;
    windows)
        download "$windows_archive" "$windows_sha"
        unzip -p "$windows_archive" "aria2-$version-win-64bit-build1/aria2c.exe" \
            > "$destination/aria2-$version-windows-x86_64.exe"
        ;;
    *)
        printf 'Unsupported aria2 release platform: %s\n' "$platform" >&2
        exit 1
        ;;
esac
