#!/bin/bash
# Builds the .deb and the AppImage inside the dev container; results go to /out.
set -e
rm -rf /work && mkdir /work && cd /src && tar --exclude=./target --exclude=./dist -cf - . | (cd /work && tar xf -)
cd /work
command -v cargo-deb >/dev/null || cargo install cargo-deb --locked -q
cargo deb -p glance-app 2>&1 | tail -2
cp /target/debian/*.deb /out/ 2>/dev/null || cp target/debian/*.deb /out/
bash tools/build-appimage.sh 2>&1 | tail -3
cp dist/*.AppImage /out/
# Install check of the .deb.
apt-get install -y -qq /out/glance_*.deb >/dev/null 2>&1 && dpkg -L glance | head -20 && ls -la /usr/bin/glance
