#!/bin/bash
# Runtime smoke tests: AppImage under X11 (Xvfb) and the binary under headless Wayland (Weston).
export XDG_RUNTIME_DIR=/tmp/rt; mkdir -p $XDG_RUNTIME_DIR; chmod 700 $XDG_RUNTIME_DIR
mkdir -p /tmp/imgs && cp /data/photo_12mp.jpg /tmp/imgs/
BIN=/target/release/glance
echo "== AppImage under X11"
Xvfb :99 -screen 0 1280x1024x24 >/dev/null 2>&1 & sleep 1
DISPLAY=:99 APPIMAGE_EXTRACT_AND_RUN=1 timeout 60 /dist/Glance-*-x86_64.AppImage --bench-open /tmp/imgs/photo_12mp.jpg 2>&1 | grep -E "ms=|rror" | tr '\n' ' '; echo
echo "== Wayland (Weston headless)"
weston --backend=headless --socket=wayland-1 --width=1280 --height=1024 >/tmp/weston.log 2>&1 &
sleep 2
export WAYLAND_DISPLAY=wayland-1
for r in "" "--renderer=vulkan" "--renderer=glow"; do
  echo "-- ${r:-auto}"
  env -u DISPLAY timeout 60 $BIN $r --bench-open /tmp/imgs/photo_12mp.jpg 2>&1 | grep -E "ms=|rror|panic" | tr '\n' ' '; echo
done
echo "-- nav"
env -u DISPLAY timeout 120 $BIN --bench-nav=10 /tmp/imgs/photo_12mp.jpg 2>&1 | grep -E "ms|rror" | tr '\n' ' '; echo
tail -2 /tmp/weston.log
