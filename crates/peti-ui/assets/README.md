# Icon assets

Both files come from `AppIcon.svg` (1024 px, the source of truth), designed as a
direct sibling of Larik SQL Studio's and KangPos's icons.

| File | Frames | Consumer |
| --- | --- | --- |
| `app_icon.png` | 88×88 | `studio.rs` `APP_ICON_PNG` — title-bar & settings mark (`include_bytes!`) |
| `AppIcon.ico` | 16, 24, 32, 48, 256 | `build.rs` resource ID 1 for `peti.exe`; `installer/peti.iss` `SetupIconFile` |

## Regenerate

Render each frame at its own size so the 16 px frame stays sharp:

```powershell
$svg = 'crates/peti-ui/assets/AppIcon.svg'
$dir = 'crates/peti-ui/assets'

magick -background none $svg -depth 8 -resize 88x88 `
       -define png:exclude-chunks=date,time PNG32:"$dir/app_icon.png"

foreach ($s in 16,24,32,48,256) {
  magick -background none $svg -depth 8 -resize "${s}x${s}" `
         -define png:exclude-chunks=date,time PNG32:"$dir/_frame-$s.png"
}
python "$dir/pack_ico.py"
Remove-Item "$dir/_frame-*.png"
```

Two flags matter:

- `-depth 8` — ImageMagick defaults to 16-bit PNGs, which some shell surfaces
  render with a colour shift.
- `-define png:exclude-chunks=date,time` — without it every run rewrites the
  `tIME`/`date:*` chunks, so identical art produces a dirty working tree and
  an unreviewable binary diff.

## Palette

Cobalt / sapphire blue ramp, matched in perceptual lightness to Larik's emerald
and KangPos's coral-orange tiles so the `#F7F7FB` glyph holds identical contrast:

| Stop | Cobalt / Sapphire |
| --- | --- |
| 0 % | `#3B82F6` |
| 55 % | `#2563EB` |
| 100 % | `#1844B8` |
| glyph / pills | `#F7F7FB` (100% chest; 92 / 62 / 36% object pills) |
