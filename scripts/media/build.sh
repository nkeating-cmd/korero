#!/usr/bin/env bash
# Rebuilds the README screenshots, demo GIF, promo video and social preview
# from the real frontend running against invented demo data (fixtures.ts).
# Needs bun, ffmpeg and a Playwright Chromium. Run from the repo root:
#   bash scripts/media/build.sh
set -euo pipefail
OUT="${MEDIA_OUT:-.media}"; export MEDIA_OUT="$OUT" TZ=Pacific/Auckland
mkdir -p "$OUT/out" docs/media
bunx vite dev --port 1420 > "$OUT/vite.log" 2>&1 & VITE=$!; trap 'kill $VITE' EXIT; sleep 6
bun scripts/media/shoot.ts today transcript notes live search history cleanup
for n in today transcript notes live search history cleanup; do
  ffmpeg -loglevel error -y -i "$OUT/shots/$n.png" -vf scale=1600:-1:flags=lanczos "$OUT/out/$n.png"
done
bun scripts/media/social.ts
rm -rf "$OUT/video"; bun scripts/media/video.ts | tee "$OUT/video.log"
LIVE=$(grep LIVESTART "$OUT/video.log" | awk '{print $2}')
I=$(ls "$OUT"/video/intro/*.webm); A=$(ls "$OUT"/video/a/*.webm); B=$(ls "$OUT"/video/b/*.webm)
LEN_A=$(ffprobe -v error -show_entries format=duration -of csv=p=0 "$A")
SKIP_A=$(echo "$LIVE - 0.2" | bc); OFF_B=$(echo "2.6 + $LEN_A - $SKIP_A - 0.3" | bc)
ffmpeg -loglevel error -y -ss 0.5 -i "$I" -ss "$SKIP_A" -i "$A" -ss 0.5 -i "$B" -filter_complex \
 "[0:v]fps=30,setpts=PTS-STARTPTS,trim=duration=3.0,setpts=PTS-STARTPTS[i];[1:v]fps=30,setpts=PTS-STARTPTS[a];[2:v]fps=30,setpts=PTS-STARTPTS[b];[i][a]xfade=transition=fade:duration=0.4:offset=2.6[ia];[ia][b]xfade=transition=fade:duration=0.3:offset=$OFF_B[v]" \
 -map "[v]" -c:v libx264 -pix_fmt yuv420p -crf 20 -preset slow -movflags +faststart "$OUT/out/korero-tour.mp4"
ffmpeg -loglevel error -y -ss 3.0 -t 16 -i "$OUT/out/korero-tour.mp4" -vf "fps=8,scale=880:-1:flags=lanczos,split[s0][s1];[s0]palettegen=max_colors=64:stats_mode=diff[p];[s1][p]paletteuse=dither=none:diff_mode=rectangle" "$OUT/out/demo.gif"
cp "$OUT"/out/*.png "$OUT/out/demo.gif" docs/media/
echo "Done. docs/media updated; the promo video is $OUT/out/korero-tour.mp4 (not committed)."
