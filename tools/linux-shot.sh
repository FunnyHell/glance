#!/bin/bash
# Visual checks under Xvfb: builds (fastrel), runs scenarios, saves screenshots to /shots.
# Usage: linux-shot.sh <scenario>...
export DEBIAN_FRONTEND=noninteractive
rm -rf /work && mkdir /work && cd /src && tar --exclude=./target -cf - . | (cd /work && tar xf -)
cd /work && cargo build --profile fastrel -p glance-app 2>&1 | grep -E "^(error|warning)" -A5
APP=/tmp/app; rm -rf $APP; mkdir -p $APP; cp /target/fastrel/glance $APP/; touch $APP/portable.txt
export XDG_RUNTIME_DIR=/tmp/rt; mkdir -p $XDG_RUNTIME_DIR; chmod 700 $XDG_RUNTIME_DIR
Xvfb :99 -screen 0 1400x900x24 >/dev/null 2>&1 & sleep 1
export LANG=C.UTF-8 LC_ALL=C.UTF-8 DISPLAY=:99 GLANCE_LOG=${GLANCE_LOG:-info}
shot() { sleep "${2:-1}"; import -window root /shots/$1.png; echo "shot $1"; }
settings() { mkdir -p $APP/GlanceData/config; cat > $APP/GlanceData/config/settings.toml; }
start() { $APP/glance "$@" >/tmp/out.log 2>&1 & PID=$!; sleep 1; WID=$(xdotool search --sync --name Glance | head -1); xdotool windowsize $WID 1400 900 windowmove $WID 0 0 windowfocus --sync $WID; }
key() { xdotool key --clearmodifiers "$@"; }
stop() { kill $PID 2>/dev/null; wait $PID 2>/dev/null; }
for s in "$@"; do
  echo "== $s"
  source /src/tools/scenarios/$s.sh
done
grep -E "WARN|ERROR|panic" $APP/GlanceData/data/glance.log | head -20
