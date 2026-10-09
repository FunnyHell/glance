#!/bin/bash
# Runtime smoke test of the Linux build under Xvfb (software rendering via Mesa).
export DEBIAN_FRONTEND=noninteractive
apt-get update -qq && apt-get install -y -qq xvfb xauth libx11-6 libxcursor1 libxrandr2 libxi6 libgl1-mesa-dri libegl1 libgles2 libxkbcommon-x11-0 libx11-xcb1 mesa-vulkan-drivers dbus-x11 >/dev/null 2>&1
BIN=/target/release/glance
export XDG_RUNTIME_DIR=/tmp/rt; mkdir -p $XDG_RUNTIME_DIR; chmod 700 $XDG_RUNTIME_DIR
export GLANCE_LOG=info
mkdir -p /tmp/imgs
cp /data/photo_12mp.jpg /tmp/imgs/
cp /data/anim.gif /tmp/imgs/
cp /data/photo_12mp.jpg "$(printf '/tmp/imgs/\xff\xfe-non-utf8.jpg')"
Xvfb :99 -screen 0 1280x1024x24 >/dev/null 2>&1 &
export DISPLAY=:99
sleep 1
for backend in "" vulkan gl; do
  echo "== backend '${backend:-auto}'"
  WGPU_BACKEND=$backend timeout 60 $BIN --bench-open /tmp/imgs/photo_12mp.jpg 2>&1 | grep -E "ms=|error|panic" | tr '\n' ' '; echo
done
echo "== glow"
timeout 60 $BIN --renderer=glow --bench-open /tmp/imgs/photo_12mp.jpg 2>&1 | grep -E "ms=|error|panic" | tr '\n' ' '; echo
echo "== non-utf8 file"
timeout 60 $BIN --bench-open "$(printf '/tmp/imgs/\xff\xfe-non-utf8.jpg')" 2>&1 | grep -E "ms=|error|panic" | tr '\n' ' '; echo
echo "== single instance"
$BIN /tmp/imgs/photo_12mp.jpg >/dev/null 2>&1 &
FIRST=$!
sleep 4
start=$(date +%s%N)
timeout 20 $BIN /tmp/imgs/anim.gif; code=$?
end=$(date +%s%N)
echo "second launch exit=$code in $(( (end-start)/1000000 )) ms; first still running: $(kill -0 $FIRST 2>/dev/null && echo yes || echo no)"
sleep 1
grep -E "instance message|first image" ~/.local/share/glance/glance.log | tail -3
ls -la $XDG_RUNTIME_DIR
kill $FIRST 2>/dev/null
