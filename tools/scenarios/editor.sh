rm -rf $APP/GlanceData /tmp/photos
mkdir -p /tmp/photos/ed && cp /data/photo_12mp.jpg /tmp/photos/ed/a.jpg
settings <<'T'
[general]
first_run_done = true
[[library.folders]]
path = "/tmp/photos"
T
click() { xdotool mousemove $1 $2; sleep 0.3; xdotool click 1; sleep 0.3; }
drag() { xdotool mousemove $1 $2; sleep 0.2; xdotool mousedown 1; sleep 0.2; xdotool mousemove $3 $4; sleep 0.2; xdotool mousemove $5 $6; sleep 0.2; xdotool mouseup 1; sleep 0.3; }
start
sleep 3
xdotool mousemove 336 170; sleep 0.3; xdotool click --repeat 2 --delay 80 1
sleep 1
key e
shot editor_open 3
drag 100 500 300 650 500 500
click 1232 98
drag 600 300 750 350 900 400
click 1336 98
drag 200 300 300 380 400 450
click 1225 125
click 650 600
xdotool type --delay 40 "Привет, мир"
key ctrl+Return
sleep 0.5
click 1146 152
drag 30 90 150 150 240 195
xdotool mousemove 1162 517; sleep 0.2; xdotool mousedown 1; sleep 0.2; xdotool mousemove 1180 517; sleep 0.2; xdotool mousemove 1190 517; sleep 0.2; xdotool mouseup 1
shot editor_drawn 2
key ctrl+z
shot editor_undo 2
key ctrl+s
sleep 6
ls -la /tmp/photos/ed/
python3 -c "print('ok')" 2>/dev/null
identify /tmp/photos/ed/a_edited.jpg 2>&1 | head -1
click 1234 71
drag 100 100 400 300 800 600
key Return
shot editor_cropped 2
key Escape
shot editor_close_confirm 1
stop
