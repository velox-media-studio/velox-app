#!/usr/bin/env bash
# Regenerate the tiny media fixtures used by velox-probe tests.
#
# Requires ffmpeg/ffprobe with libx264, libx265, mpeg4, aac, ac3, mjpeg, vp8
# and opus available. CI does not run this script; the generated files are
# committed. All outputs together are kept well below 400 KiB.
set -euo pipefail

if ! command -v ffmpeg >/dev/null 2>&1; then
    echo "ffmpeg is required to regenerate fixtures" >&2
    exit 1
fi

DIR="$(cd "$(dirname "$0")" && pwd)"
TMP="$(mktemp -d)"
trap 'rm -rf "$TMP"' EXIT

cat >"$TMP/subs_zh.srt" <<'SUBS'
1
00:00:00,000 --> 00:00:00,800
你好
SUBS

cat >"$TMP/subs_en.srt" <<'SUBS'
1
00:00:00,000 --> 00:00:00,800
Hello
SUBS

cat >"$TMP/subs.ass" <<'SUBS'
[Script Info]
ScriptType: v4.00+
[V4+ Styles]
Format: Name, Fontname, Fontsize, PrimaryColour, SecondaryColour, OutlineColour, BackColour, Bold, Italic, Underline, StrikeOut, ScaleX, ScaleY, Spacing, Angle, BorderStyle, Outline, Shadow, Alignment, MarginL, MarginR, MarginV, Encoding
Style: Default,Arial,16,&H00FFFFFF,&H000000FF,&H00000000,&H00000000,0,0,0,0,100,100,0,0,1,1,0,2,10,10,10,1
[Events]
Format: Layer, Start, End, Style, Name, MarginL, MarginR, MarginV, Effect, Text
Dialogue: 0,0:00:00.00,0:00:00.80,Default,,0,0,0,,Bonjour
SUBS

cat >"$TMP/chapters.txt" <<'META'
;FFMETADATA1
[CHAPTER]
TIMEBASE=1/1000
START=0
END=500
title=第一章

[CHAPTER]
TIMEBASE=1/1000
START=500
END=1000
title=Chapter Two
META

# A tiny, deterministic cover image.
ffmpeg -hide_banner -loglevel error -y -f lavfi -i color=c=red:s=16x16:d=0.04 \
    -frames:v 1 "$TMP/cover.jpg"

FF=(ffmpeg -hide_banner -loglevel error -y)
V=(-f lavfi -i color=c=black:s=64x48:r=5:d=1)
A1=(-f lavfi -i sine=f=440:r=8000:d=1)
A2=(-f lavfi -i sine=f=880:r=8000:d=1)

# Matroska with two audio tracks, two subtitle codecs, languages/titles,
# forced subtitle, chapters, and a cover attachment.
"${FF[@]}" "${V[@]}" "${A1[@]}" "${A2[@]}" \
    -i "$TMP/subs_zh.srt" -i "$TMP/subs.ass" -i "$TMP/chapters.txt" \
    -map 0:v -map 1:a -map 2:a -map 3:s -map 4:s -map_metadata 5 \
    -c:v libx264 -preset ultrafast -crf 40 -pix_fmt yuv420p \
    -c:a aac -b:a 12k -ac 2 \
    -c:s:0 srt -c:s:1 ass \
    -metadata:s:a:0 language=chi -metadata:s:a:0 title="国语" \
    -metadata:s:a:1 language=eng -metadata:s:a:1 title="English" \
    -metadata:s:s:0 language=chi -metadata:s:s:0 title="中文" \
    -disposition:s:0 default+forced \
    -metadata:s:s:1 language=eng -metadata:s:s:1 title="English ASS" \
    -attach "$TMP/cover.jpg" -metadata:s:t:0 mimetype=image/jpeg \
    -metadata:s:t:0 filename=cover.jpg \
    "$DIR/multi.mkv"

# MP4 with two audio tracks, two mov_text subtitles, chapters, cover.
"${FF[@]}" "${V[@]}" "${A1[@]}" "${A2[@]}" \
    -i "$TMP/subs_zh.srt" -i "$TMP/subs_en.srt" -i "$TMP/chapters.txt" \
    -map 0:v -map 1:a -map 2:a -map 3:s -map 4:s -map_metadata 5 \
    -c:v libx264 -preset ultrafast -crf 40 -pix_fmt yuv420p \
    -c:a aac -b:a 12k -ac 2 -c:s mov_text \
    -metadata:s:a:0 language=chi -metadata:s:a:0 title="国语" \
    -metadata:s:a:1 language=eng -metadata:s:a:1 title="English" \
    -metadata:s:s:0 language=chi -metadata:s:s:0 title="中文" \
    -disposition:s:0 default+forced \
    -metadata:s:s:1 language=eng -metadata:s:s:1 title="English" \
    -movflags +faststart+use_metadata_tags \
    "$DIR/multi.mp4"

# Plain moov-front and moov-back fragments.
"${FF[@]}" "${V[@]}" "${A1[@]}" \
    -map 0:v -map 1:a -c:v libx264 -preset ultrafast -crf 40 -pix_fmt yuv420p \
    -c:a aac -b:a 12k -ac 2 -movflags +faststart "$DIR/moov_front.mp4"
"${FF[@]}" "${V[@]}" "${A1[@]}" \
    -map 0:v -map 1:a -c:v libx264 -preset ultrafast -crf 40 -pix_fmt yuv420p \
    -c:a aac -b:a 12k -ac 2 "$DIR/moov_back.mp4"

# Fragmented MP4 with global sidx duration.
"${FF[@]}" "${V[@]}" "${A1[@]}" \
    -map 0:v -map 1:a -c:v libx264 -preset ultrafast -crf 40 -pix_fmt yuv420p \
    -c:a aac -b:a 12k -ac 2 \
    -movflags +frag_keyframe+empty_moov+default_base_moof+global_sidx \
    "$DIR/fragmented.mp4"

# QuickTime MOV.
"${FF[@]}" "${V[@]}" "${A1[@]}" \
    -map 0:v -map 1:a -c:v libx264 -preset ultrafast -crf 40 -pix_fmt yuv420p \
    -c:a aac -b:a 12k -ac 2 -f mov "$DIR/sample.mov"

# Rotated phone-style recording (90 degrees).
"${FF[@]}" -display_rotation 90 -i "$DIR/moov_front.mp4" -c copy \
    "$DIR/rotated.mp4"

# HEVC 10-bit HDR10 and HLG.
"${FF[@]}" -f lavfi -i color=c=blue:s=64x48:r=5:d=1 \
    -c:v libx265 -preset ultrafast -pix_fmt yuv420p10le \
    -x265-params log-level=error:keyint=5:crf=45:colorprim=bt2020:transfer=smpte2084:colormatrix=bt2020nc:repeat-headers=1 \
    -color_primaries bt2020 -color_trc smpte2084 -colorspace bt2020nc \
    "$DIR/hdr10.mp4"
"${FF[@]}" -f lavfi -i color=c=blue:s=64x48:r=5:d=1 \
    -c:v libx265 -preset ultrafast -pix_fmt yuv420p10le \
    -x265-params log-level=error:keyint=5:crf=45:colorprim=bt2020:transfer=arib-std-b67:colormatrix=bt2020nc:repeat-headers=1 \
    -color_primaries bt2020 -color_trc arib-std-b67 -colorspace bt2020nc \
    "$DIR/hlg.mp4"

# MPEG-TS (188-byte packets), M2TS (192-byte packets), AVI, WebM.
"${FF[@]}" "${V[@]}" "${A1[@]}" "${A2[@]}" \
    -map 0:v -map 1:a -map 2:a \
    -c:v libx264 -preset ultrafast -crf 40 -pix_fmt yuv420p \
    -c:a aac -b:a 12k -ac 2 \
    -metadata:s:a:0 language=chi -metadata:s:a:1 language=eng \
    -f mpegts "$DIR/sample.ts"
"${FF[@]}" "${V[@]}" "${A1[@]}" \
    -map 0:v -map 1:a -c:v libx264 -preset ultrafast -crf 40 -pix_fmt yuv420p \
    -c:a aac -b:a 12k -ac 2 -f mpegts -mpegts_m2ts_mode 1 "$DIR/sample.m2ts"
"${FF[@]}" "${V[@]}" "${A1[@]}" \
    -map 0:v -map 1:a -c:v mpeg4 -q:v 15 -c:a ac3 -b:a 32k -ac 2 \
    -f avi "$DIR/sample.avi"
"${FF[@]}" "${V[@]}" "${A1[@]}" \
    -map 0:v -map 1:a -c:v libvpx -b:v 20k -c:a libopus -b:a 8k -ac 2 \
    -f webm "$DIR/sample.webm"


# Legacy containers: ASF/WMV, FLV, RealMedia, MPEG-PS/VOB.
"${FF[@]}" "${V[@]}" "${A1[@]}" \
    -map 0:v -map 1:a -c:v wmv2 -b:v 60k -c:a wmav2 -b:a 24k -ac 2 \
    -f asf "$DIR/sample.asf"
"${FF[@]}" -f lavfi -i color=c=blue:s=64x48:r=5:d=0.6 \
    -f lavfi -i sine=f=440:r=44100:d=0.6 \
    -map 0:v -map 1:a -c:v flv -b:v 50k -c:a aac -b:a 24k -ac 2 \
    -f flv "$DIR/sample.flv"
"${FF[@]}" "${V[@]}" "${A1[@]}" \
    -map 0:v -map 1:a -c:v rv20 -b:v 60k -c:a ac3 -b:a 24k -ac 2 \
    -f rm "$DIR/sample.rm"
"${FF[@]}" "${V[@]}" "${A1[@]}" \
    -map 0:v -map 1:a -c:v mpeg2video -b:v 120k -maxrate 120k -bufsize 64k \
    -c:a ac3 -b:a 32k -ac 2 -f mpeg "$DIR/sample.mpg"
"${FF[@]}" "${V[@]}" "${A1[@]}" \
    -map 0:v -map 1:a -c:v mpeg2video -b:v 120k -maxrate 120k -bufsize 64k \
    -c:a ac3 -b:a 32k -ac 2 -f vob "$DIR/sample.vob"

chmod 644 "$DIR"/*.mkv "$DIR"/*.mp4 "$DIR"/*.mov "$DIR"/*.m2ts \
    "$DIR"/*.ts "$DIR"/*.avi "$DIR"/*.webm "$DIR"/*.asf "$DIR"/*.flv \
    "$DIR"/*.rm "$DIR"/*.mpg "$DIR"/*.vob
echo "Generated fixtures in $DIR"
du -ch "$DIR"/*.mkv "$DIR"/*.mp4 "$DIR"/*.mov "$DIR"/*.m2ts \
    "$DIR"/*.ts "$DIR"/*.avi "$DIR"/*.webm "$DIR"/*.asf "$DIR"/*.flv \
    "$DIR"/*.rm "$DIR"/*.mpg "$DIR"/*.vob | tail -1
