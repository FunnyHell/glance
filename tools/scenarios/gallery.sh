rm -rf $APP/GlanceData /tmp/photos
mkdir -p /tmp/photos/misc && cp -r /data/many2000 /tmp/photos/ && cp /data/*.* /tmp/photos/misc/ 2>/dev/null
settings <<'T'
[general]
first_run_done = true
[[library.folders]]
path = "/tmp/photos"
T
start
shot gallery_indexed 4
xdotool mousemove 900 400 click 1
key ctrl+a
shot gallery_select 1
xdotool mousemove 700 400; key ctrl+minus ctrl+minus ctrl+minus
shot gallery_small 2
# Folder "misc" in the tree, then open the first picture.
xdotool mousemove 70 136 click 1
shot gallery_misc 1
xdotool mousemove 330 160 click --repeat 2 --delay 80 1
shot viewer_from_gallery 2
key Right
shot viewer_next 1
key Escape
shot gallery_back 1
# A new file appears without a restart.
cp /data/photo_12mp.jpg /tmp/photos/misc/aaa_new.jpg
shot gallery_new_file 3
stop
start
shot gallery_restart 1
stop
grep -E "scan:" $APP/GlanceData/data/glance.log
