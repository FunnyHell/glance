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
# Select the first three pictures and tag them.
click 336 170
xdotool keydown shift; click 668 170; xdotool keyup shift
key t
sleep 0.5
xdotool type --delay 50 "Море"
key Return
sleep 0.5
xdotool type --delay 50 "Отпуск"
key Return
shot tags_editor 1
key Escape
# Rating 4 for the selection, favourite on one.
key ctrl+4
click 1166 170
key h
key ctrl+2
shot tags_rated 1
stop
start
sleep 2
click 75 167
shot tags_filter_include 1
click 75 167
shot tags_filter_exclude 1
stop
