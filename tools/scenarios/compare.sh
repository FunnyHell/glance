rm -rf $APP/GlanceData /tmp/photos
mkdir -p /tmp/photos/misc && cp /data/*.* /tmp/photos/misc/ 2>/dev/null
settings <<'T'
[general]
first_run_done = true
[[library.folders]]
path = "/tmp/photos"
T
click() { xdotool mousemove $1 $2; sleep 0.3; xdotool click 1; sleep 0.3; }
start
sleep 3
# photo_12mp (row 1, col 6) and Фото кириллица (row 2, col 6): same picture, different files.
click 1166 170
xdotool keydown ctrl; click 1166 360; xdotool keyup ctrl
key c
shot cmp_side 2
# Zoom in on the left pane: the right one follows.
xdotool mousemove 400 400; sleep 0.3; xdotool click 4 click 4 click 4 click 4
shot cmp_zoom 2
xdotool mousedown 1; sleep 0.2; xdotool mousemove 300 300; sleep 0.2; xdotool mouseup 1
shot cmp_pan 1
stop
