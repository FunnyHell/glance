rm -rf $APP/GlanceData /tmp/photos
mkdir -p /tmp/photos/s && cp /data/small.bmp /tmp/photos/s/1.bmp && cp /data/alpha.png /tmp/photos/s/2.png && cp /data/photo_12mp.jpg /tmp/photos/s/3.jpg
settings <<'T'
[general]
first_run_done = true
[viewer]
slideshow_interval_secs = 1.0
slideshow_transition = "fade"
T
start /tmp/photos/s/1.bmp
sleep 2
key space
sleep 1.05
import -window root /shots/slide_mid.png
shot slide_after 1
stop
