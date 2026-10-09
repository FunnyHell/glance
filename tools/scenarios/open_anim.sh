rm -rf $APP/GlanceData /tmp/photos
mkdir -p /tmp/photos/misc && cp /data/*.* /tmp/photos/misc/ 2>/dev/null
settings <<'T'
[general]
first_run_done = true
[[library.folders]]
path = "/tmp/photos"
T
start
sleep 3
xdotool mousemove 1166 170; sleep 0.3; xdotool click --repeat 2 --delay 60 1
import -window root /shots/anim_open_1.png
import -window root /shots/anim_open_2.png
shot anim_open_done 1
key Escape
import -window root /shots/anim_close_1.png
shot anim_close_done 1
stop
