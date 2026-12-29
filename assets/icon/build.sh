#!/bin/sh
# Makes the app icon again: Ashlar.icon (macOS), Ashlar.icns (macOS, for a build
# without Xcode 26) and Ashlar.ico (Windows). It needs macOS, Blender 5 and ImageMagick.
# At 32 points and less, .icns and .ico use the flat `small.svg`: the light and
# the texture of the 3D image are only blur there.
set -eu
cd "$(dirname "$0")"
blender=${BLENDER:-/Applications/Blender.app/Contents/MacOS/Blender}
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT

render() {
    "$blender" -b --factory-startup --python-exit-code 1 -P pinwheel.py -- 1024 192 "$tmp/$1" "$1" >"$tmp/$1.log" 2>&1 ||
        { cat "$tmp/$1.log" >&2; return 1; }
}
render cut & cut=$!
render square & square=$!
wait $cut
wait $square

assets=Ashlar.icon/Assets
for layer in joints stones center; do cp "$tmp/square-$layer.png" "$assets/$layer.png"; done
# The tinted and clear versions have no color, so their center must be brighter.
magick "$tmp/square-center.png" -channel RGB -colorspace Gray -level 0%,72% -colorspace sRGB +channel "PNG32:$assets/center-mono.png"

sips -s format png small.svg --out "$tmp/small.png" >/dev/null
set="$tmp/Ashlar.iconset"
mkdir "$set"
for size in 16 32 128 256 512; do
    from=cut
    if [ $size -le 32 ]; then from=small; fi
    magick "$tmp/$from.png" -resize ${size}x${size} "PNG32:$set/icon_${size}x${size}.png"
    magick "$tmp/$from.png" -resize $((size * 2))x$((size * 2)) "PNG32:$set/icon_${size}x${size}@2x.png"
done
iconutil -c icns "$set" -o Ashlar.icns

# Windows icons have almost no margin.
for size in 16 20 24 32 40 48 64 128 256; do
    from=cut
    if [ $size -le 32 ]; then from=small; fi
    magick "$tmp/$from.png" -crop 856x856+84+84 +repage -resize ${size}x${size} "PNG32:$tmp/$(printf %03d $size).png"
done
magick "$tmp"/[0-9][0-9][0-9].png Ashlar.ico
