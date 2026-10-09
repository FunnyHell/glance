#!/bin/bash
# Builds the Arch package with makepkg from a copy of the tree.
set -e
pacman -Syu --noconfirm --needed base-devel rust libxkbcommon wayland libx11 libxcursor libxrandr libxi mesa dbus pkgconf >/dev/null 2>&1
useradd -m builder
mkdir -p /home/builder/src && cd /src && tar --exclude=./target --exclude=./dist -cf - . | (cd /home/builder/src && tar xf -)
chown -R builder /home/builder/src
cd /home/builder/src/packaging/arch
su builder -c "makepkg --nocheck -f 2>&1 | tail -5"
ls -la *.pkg.tar.zst
pacman -U --noconfirm ./*.pkg.tar.zst >/dev/null && pacman -Ql glance
