rm -rf $APP/GlanceData /tmp/photos
mkdir -p /tmp/photos/ed && cp /data/photo_12mp.jpg /tmp/photos/ed/a.jpg
settings <<'T'
[general]
first_run_done = true
[[library.folders]]
path = "/tmp/photos"
T
click() { xdotool mousemove $1 $2; sleep 0.3; xdotool click 1; sleep 0.3; }
start
sleep 3
xdotool mousemove 336 170; sleep 0.3; xdotool click --repeat 2 --delay 80 1
sleep 1
key e
sleep 3
click 1162 295
click 1306 17
shot editor_overwrite_dialog 1
click 478 471
sleep 6
identify /tmp/photos/ed/a.jpg | head -1
find $APP/GlanceData/data/backup -type f -exec identify {} \;
stop
