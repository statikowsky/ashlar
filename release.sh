#!/bin/sh
# Makes the two files of a release, in target/release-files. It publishes nothing.
#   ./release.sh <file with the news, in Markdown>
# Ashlar.zip is the download. appcast.xml is the list that each Ashlar reads one
# time in a day. The key for both signatures is in the Keychain of the owner.
set -eu
cd "$(dirname "$0")"
news=$(cat "$1")
target=${CARGO_TARGET_DIR:-target}
files=$target/release-files
sign=.tools/Sparkle-2.11.2/bin/sign_update
version=$(cargo pkgid -p ashlar-app | sed 's/.*[#@]//')
if [ -n "$(git status --porcelain)" ]; then
    echo "Commit all changes first: the number of the build is the number of commits." >&2
    exit 1
fi
if git rev-parse -q --verify "refs/tags/v$version" >/dev/null; then
    echo "v$version is there already: set a new version in Cargo.toml." >&2
    exit 1
fi
case $news in
*']]>'*) echo "The news must not have the characters ]]>." >&2 && exit 1 ;;
esac

./bundle.sh zip
rm -rf "$files"
mkdir -p "$files"
cp "$target/Ashlar.zip" "$files/"
plist=$target/download/Ashlar.app/Contents/Info.plist
number=$(plutil -extract CFBundleVersion raw "$plist")
oldest=$(plutil -extract LSMinimumSystemVersion raw "$plist")
key=$(plutil -extract SUPublicEDKey raw "$plist")
if [ "$(.tools/Sparkle-2.11.2/bin/generate_keys --account ashlar -p)" != "$key" ]; then
    echo "The key in the Keychain is not the one in the app: no Ashlar takes this version." >&2
    exit 1
fi
signature=$("$sign" --account ashlar "$files/Ashlar.zip")
releases=https://github.com/statikowsky/ashlar/releases
cat >"$files/appcast.xml" <<XML
<?xml version="1.0" encoding="utf-8"?>
<rss version="2.0" xmlns:sparkle="http://www.andymatuschak.org/xml-namespaces/sparkle">
    <channel>
        <title>Ashlar for Are.na</title>
        <item>
            <title>$version</title>
            <link>https://statikowsky.github.io/ashlar/</link>
            <pubDate>$(LC_ALL=C date '+%a, %d %b %Y %H:%M:%S %z')</pubDate>
            <sparkle:version>$number</sparkle:version>
            <sparkle:shortVersionString>$version</sparkle:shortVersionString>
            <sparkle:minimumSystemVersion>$oldest</sparkle:minimumSystemVersion>
            <sparkle:hardwareRequirements>arm64</sparkle:hardwareRequirements>
            <description sparkle:format="markdown"><![CDATA[$news]]></description>
            <enclosure url="$releases/download/v$version/Ashlar.zip" type="application/octet-stream" $signature />
        </item>
    </channel>
</rss>
XML
"$sign" --account ashlar "$files/appcast.xml"
"$sign" --account ashlar --verify "$files/appcast.xml"
xmllint --noout "$files/appcast.xml"
shasum -a 256 "$files/Ashlar.zip"
echo "Publish both files in one release: without appcast.xml, no Ashlar finds a new version."
echo "gh release create v$version $files/Ashlar.zip $files/appcast.xml --target $(git rev-parse HEAD) --title \"Ashlar for Are.na $version\" --notes-file \"$1\""
