# Icons

The sources for every copy of the app icon, so it looks the same everywhere.

| File | What it is | Used by |
|---|---|---|
| `app.svg` | The app icon | Linux: app launcher, window, About, notifications (installed as `io.github.mlkrueger.HeyListen.svg`); the web dashboard's favicon; macOS: `macos/Resources/AppIcon.icns` |
| `glyph.svg` | The mark alone, one color | Linux: the tray icon (installed as the `-symbolic` icon, which GNOME recolors to match the top bar); macOS: the menu bar template images `macos/Resources/ListenTemplate*.png` |

The Linux and web copies are embedded in the binary from these files. The macOS
files are rendered from them; after changing a source, render them again:

```sh
# AppIcon.icns (on a Mac)
mkdir AppIcon.iconset
for s in 16 32 128 256 512; do
  rsvg-convert -w $s -h $s app.svg > AppIcon.iconset/icon_${s}x${s}.png
  rsvg-convert -w $((s*2)) -h $((s*2)) app.svg > AppIcon.iconset/icon_${s}x${s}@2x.png
done
iconutil -c icns AppIcon.iconset -o ../../macos/Resources/AppIcon.icns

# Menu bar template (black on transparent; macOS recolors it)
rsvg-convert -w 18 -h 18 glyph.svg > ../../macos/Resources/ListenTemplate.png
rsvg-convert -w 36 -h 36 glyph.svg > ../../macos/Resources/ListenTemplate@2x.png
```
