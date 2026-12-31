# The homepage

`public` is the homepage of Ashlar for Are.na: plain files, without a build step and without a library.

```sh
node site/serve.mjs     # look at it
node site/check.mjs     # the checks, in a Chrome without a window
node site/film/draw.mjs # draw the films again
```

- `index.html` has all texts, and `style.css` the design.
- `download.html` starts the download after a click on the homepage (`download.js`), and shows the five steps for the first start, because Ashlar has no certificate from Apple. The drawings are our own. They follow pictures of macOS 26 (steps 2 and 3) and macOS 15 (steps 4 and 5). The steps are the same on macOS 15, 26 and 27 (Apple's guide has the same text for them). On macOS 13 and 14 the first dialog has other words, but `Open Anyway` is at the same place. Look at this again when a new macOS comes.
- `window.js` is the small app that works, with the made-up blocks of `blocks.js`. It needs space: a phone shows only a picture.
- `films.js` plays the three films.
- `film` draws the films from pictures of the app. The app showed made-up channels, at three times the normal size.

The page is at <https://statikowsky.github.io/ashlar/>. A push does not change it there: `gh workflow run pages.yml` puts the newest `public` online.

`images/share.jpg` is the picture that other sites show for a link to the page.

The page loads only its own files: a rule in the head of `index.html` tells this to the browser.

## The pictures

All old works are in the public domain, or their owner gave them free with CC0. The chair, the poster, the file manager, the stair, the pool and the record cover are our own drawings.

| Name on the page | Work | Source |
| --- | --- | --- |
| The Great Wave | Katsushika Hokusai, *The Great Wave off Kanagawa* | [Wikimedia Commons](https://commons.wikimedia.org/wiki/File:Tsunami_by_hokusai_19th_century.jpg) |
| Blackthorn, 1892 | Morris & Co., *Blackthorn* | [rawpixel](https://www.rawpixel.com/image/9957577/blackthorn-wallpaper-1892-morris-and-co-sanderson-and-john-dearle) |
| Discomedusae, Trochilidae, Prosobranchia | Ernst Haeckel, *Kunstformen der Natur* | Wikimedia Commons: [1](https://commons.wikimedia.org/wiki/File:Haeckel_Discomedusae_8.jpg), [2](https://commons.wikimedia.org/wiki/File:Haeckel_Trochilidae.jpg), [3](https://commons.wikimedia.org/wiki/File:Haeckel_Prosobranchia.jpg) |
| Ferns, cyanotype | Anna Atkins, *Ferns. Specimen of Cyanotype* | [Wikimedia Commons](https://commons.wikimedia.org/wiki/File:Anna_Atkins,_Ferns._Specimen_of_Cyanotype,_1840s,_NGA_136477.jpg) |
| Pteris aquilina, and the wall behind the window | Anna Atkins, *Pteris aquilina* | [Wikimedia Commons](https://commons.wikimedia.org/wiki/File:Anna_Atkins_-_Pteris_aquilina_-_Google_Art_Project.jpg) |
| Rome, 1748 | Giovanni Battista Nolli, map of Rome | [Wikimedia Commons](https://commons.wikimedia.org/wiki/File:Nolli_Map_Rome,_(1748)_Cutout_with_Palazzo_Zuccari.jpg) |
| Linen samples | *Handwoven Linen Samples* | [rawpixel](https://www.rawpixel.com/image/9041711/handwoven-linen-samples-5) |
| Wall, no mortar | Jennifer Bourn, *Stone Masonry Wall* | [WordPress Photo Directory](https://wordpress.org/photos/photo/20861f06dc/) |
| Rose Mousse | André Mare, *Rose Mousse* | [Wikimedia Commons](https://commons.wikimedia.org/w/index.php?curid=60910695) |
| Two panels of tiles | *Two panels of earthenware tiles* | [Wikimedia Commons](https://commons.wikimedia.org/w/index.php?curid=24259710) |
| Tulip, 1875 | William Morris, *Tulip* | [rawpixel](https://www.rawpixel.com/image/27456232/furnishing-fabric-tulip-1875-william-morris) |

Only in the films:

| Name | Work | Source |
| --- | --- | --- |
| Full moon | Utagawa Hiroshige, *Evening View of the Eight Famous Places near Kanazawa Under Full Moon* | [Cleveland Museum of Art](https://clevelandart.org/art/1921.410.b) |
| Eight views at night | Utagawa Hiroshige, *Eight Views of Kanazawa at Night* | [Cleveland Museum of Art](https://clevelandart.org/art/1924.967) |
| Seki, winter | Utagawa Hiroshige, *Seki* | [Cleveland Museum of Art](https://clevelandart.org/art/1930.186) |
| New Zealand, Asplenium, Cystoseira and the other blue prints | Anna Atkins | [Wikimedia Commons](https://commons.wikimedia.org/wiki/Category:Anna_Atkins) |

The font is [Host Grotesk](https://github.com/Element-Type/HostGrotesk), with its license next to it.
