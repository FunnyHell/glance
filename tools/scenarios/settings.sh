rm -rf $APP/GlanceData /tmp/photos
mkdir -p /tmp/photos/misc && cp /data/alpha.png /tmp/photos/misc/
settings <<'T'
[general]
first_run_done = true
[[library.folders]]
path = "/tmp/photos"
T
click() { xdotool mousemove $1 $2; sleep 0.3; xdotool click 1; sleep 0.3; }
start
sleep 2
key ctrl+comma
shot settings_general 1
click 51 224
shot settings_controls 1
click 485 537
sleep 0.3
key k
shot settings_captured 1
click 758 33
sleep 1
grep -A3 "^info" $APP/GlanceData/config/settings.toml
stop
