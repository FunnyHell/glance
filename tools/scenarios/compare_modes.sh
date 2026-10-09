rm -rf $APP/GlanceData /tmp/photos
mkdir -p /tmp/photos/cmp
cp /data/photo_12mp.jpg /tmp/photos/cmp/a.jpg
convert /data/photo_12mp.jpg -fill white -draw "circle 2000,1500 2150,1500" -quality 92 /tmp/photos/cmp/b.jpg
cp /data/small.bmp /tmp/photos/cmp/c.bmp
cp /data/alpha.png /tmp/photos/cmp/d.png
settings <<'T'
[general]
first_run_done = true
[[library.folders]]
path = "/tmp/photos"
T
click() { xdotool mousemove $1 $2; sleep 0.3; xdotool click 1; sleep 0.3; }
start
sleep 3
# Row 1: a, b, c, d in columns 1..4.
click 336 170
xdotool keydown ctrl; click 502 170; xdotool keyup ctrl
key c
sleep 2
click 290 17
shot cmp_wipe 1
xdotool mousemove 700 450; sleep 0.2; xdotool mousedown 1; sleep 0.2; xdotool mousemove 450 450; sleep 0.2; xdotool mouseup 1
shot cmp_wipe_moved 1
click 372 17
shot cmp_overlay 1
click 455 17
shot cmp_diff 4
key Escape
sleep 1
# Four images: select all in the folder and compare.
click 336 170
key ctrl+a
key c
shot cmp_grid 3
stop
