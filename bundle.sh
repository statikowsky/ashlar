#!/bin/sh
# Makes target/Ashlar.app, the app for macOS with its icon.
#   ./bundle.sh            the build to ship
#   ./bundle.sh release    compiles faster
#   ./bundle.sh install    the build to ship, in the Applications folder
#   ./bundle.sh zip        the build to ship, and target/Ashlar.zip, the download
# The app has no Developer ID signature: another Mac shows a warning.
set -eu
cd "$(dirname "$0")"
profile=${1:-dist}
target=${CARGO_TARGET_DIR:-target}
app=$target/Ashlar.app
installed=
download=
if [ "$profile" = zip ]; then
    profile=dist
    # Another folder: the owner can have the app in target/ open.
    app=$target/download/Ashlar.app
    download=$target/Ashlar.zip
fi
if [ "$profile" = install ]; then
    profile=dist
    # Another folder: the owner can have the app in target/ open.
    app=$target/install/Ashlar.app
    installed=/Applications/Ashlar.app
fi
# A plus says that the build has changes without a commit.
number=$(git rev-list --count HEAD)
changed=$(git status --porcelain -- crates Cargo.lock | grep -q . && echo + || true)
export ASHLAR_BUILD="$number ($(git rev-parse --short HEAD)$changed)"
ASHLAR_DAY=$(LC_ALL=C date '+%-d %b %Y')
export ASHLAR_DAY
if [ "$profile" = dist ]; then
    # The compiler writes the places of the code into the program. Without this,
    # each download has the name of the home folder of the person who made it.
    cargo_home=${CARGO_HOME:-$HOME/.cargo}
    CARGO_ENCODED_RUSTFLAGS=$(printf '%s\037%s' \
        "--remap-path-prefix=$cargo_home=cargo" "--remap-path-prefix=$PWD=ashlar")
    export CARGO_ENCODED_RUSTFLAGS
fi
# Sparkle gets the new versions. Another version needs its own SHA-256.
sparkle=.tools/Sparkle-2.11.2
if [ ! -d "$sparkle" ]; then
    mkdir -p .tools "$target"
    curl -fsSL -o "$target/sparkle.tar.xz" \
        "https://github.com/sparkle-project/Sparkle/releases/download/${sparkle##*-}/${sparkle##*/}.tar.xz"
    echo "5bf1bedbee125ed4de7fa2499969976ba5bd8e2a5bd0c2e3a6ad8757178ac528  $target/sparkle.tar.xz" |
        shasum -a 256 -c -
    # A stop in the middle must not leave a part of it at its real place.
    rm -rf "$sparkle.new"
    mkdir "$sparkle.new"
    tar -xJf "$target/sparkle.tar.xz" -C "$sparkle.new"
    mv "$sparkle.new" "$sparkle"
fi
cargo build --profile "$profile" -p ashlar-app
program=$target/$profile/ashlar
version=$(cargo pkgid -p ashlar-app | sed 's/.*[#@]//')
# The program can start on macOS 11, but Sparkle needs this one.
oldest=12.0

contents=$app/Contents
rm -rf "$app"
mkdir -p "$contents/MacOS" "$contents/Resources" "$contents/Frameworks"
cp "$program" "$contents/MacOS/ashlar"
cp assets/icon/Ashlar.icns "$contents/Resources/"
python3 -I licenses.py "$sparkle" >"$contents/Resources/Licenses.txt"

# Only what Ashlar needs of Sparkle: one type of processor, the English texts,
# and not the parts for apps in the sandbox.
framework=$contents/Frameworks/Sparkle.framework
cp -R "$sparkle/Sparkle.framework" "$framework"
rm -rf "$framework/XPCServices" "$framework/Headers" "$framework/PrivateHeaders" \
    "$framework/Modules" "$framework/Versions/B/XPCServices" "$framework/Versions/B/Headers" \
    "$framework/Versions/B/PrivateHeaders" "$framework/Versions/B/Modules"
find "$framework/Versions/B" -name '*.lproj' ! -name en.lproj ! -name Base.lproj -prune \
    -exec rm -rf {} +
processor=$(lipo -archs "$program")
for part in Sparkle Autoupdate Updater.app/Contents/MacOS/Updater; do
    lipo "$framework/Versions/B/$part" -thin "$processor" -output "$framework/part"
    cat "$framework/part" >"$framework/Versions/B/$part"
    rm "$framework/part"
done
for part in Autoupdate Updater.app; do
    codesign --force --sign - "$framework/Versions/B/$part"
done
codesign --force --sign - "$framework"

# The icon with layers. Only Xcode 26 or later can compile it. Apple's tool also
# puts normal pictures of it in Assets.car, and older systems show these: macOS
# uses Ashlar.icns only when there is no Assets.car.
export DEVELOPER_DIR="${DEVELOPER_DIR:-/Applications/Xcode.app/Contents/Developer}"
layers=$target/icon
rm -rf "$layers"
mkdir -p "$layers"
if xcrun actool assets/icon/Ashlar.icon --compile "$layers" --app-icon Ashlar \
    --platform macosx --minimum-deployment-target "$oldest" \
    --output-partial-info-plist "$layers/partial.plist" >"$layers/log" 2>&1 &&
    [ -f "$layers/Assets.car" ]; then
    cp "$layers/Assets.car" "$contents/Resources/"
else
    cat "$layers/log" >&2
    echo "No Xcode 26: the app has only Ashlar.icns, without layers." >&2
fi

cat >"$contents/Info.plist" <<PLIST
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
    <key>CFBundleIdentifier</key><string>io.github.statikowsky.ashlar</string>
    <key>CFBundleName</key><string>Ashlar</string>
    <key>CFBundleExecutable</key><string>ashlar</string>
    <key>CFBundlePackageType</key><string>APPL</string>
    <key>CFBundleShortVersionString</key><string>$version</string>
    <key>CFBundleVersion</key><string>$number</string>
    <key>CFBundleIconFile</key><string>Ashlar</string>
    <key>CFBundleIconName</key><string>Ashlar</string>
    <key>LSMinimumSystemVersion</key><string>$oldest</string>
    <key>NSHighResolutionCapable</key><true/>
    <!-- The secret key is in the Keychain of the owner. Each new version, and
         the list of the versions, must have its signature. -->
    <key>SUFeedURL</key><string>https://github.com/statikowsky/ashlar/releases/latest/download/appcast.xml</string>
    <key>SUPublicEDKey</key><string>hJguWrWO8IXah056EcUyOSTrMoVwsmqtzSSVmXWwB3I=</string>
    <key>SURequireSignedFeed</key><true/>
    <key>SUVerifyUpdateBeforeExtraction</key><true/>
</dict>
</plist>
PLIST
plutil -lint -s "$contents/Info.plist"
codesign --force --sign - "$app"

if [ -n "$download" ]; then
    if grep -rqF "$HOME" "$app"; then
        echo "The app has the path of your home folder in it: do not share it." >&2
        exit 1
    fi
    rm -f "$download"
    ditto -c -k --norsrc --keepParent "$app" "$download"
    shasum -a 256 "$download"
    app=$download
fi

if [ -n "$installed" ]; then
    # An open app keeps its old files until it quits, so nothing overwrites them.
    old=$target/install/old
    rm -rf "$old"
    mkdir -p "$old"
    if [ -e "$installed" ]; then
        mv "$installed" "$old/"
    fi
    mv "$app" "$installed"
    app=$installed
fi
echo "$app"
