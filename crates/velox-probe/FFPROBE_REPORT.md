# ffprobe comparison report

The committed fixtures in `tests/fixtures/` were generated with the synthetic
lavfi sources in `tests/fixtures/generate.sh` and checked with ffprobe 9.0.2.
No personal media files were used. The Rust test suite does not invoke ffmpeg
or ffprobe; it asserts the expected values listed below directly.

## Per-fixture comparison

| Fixture | Container / fields | Result vs ffprobe | Differences and reasons |
| --- | --- | --- | --- |
| `multi.mkv` | Matroska, 1.128 s, 64×48, H.264 Constrained Baseline, AAC 2ch ×2, `subrip` + `ass`, chapters | Duration, dimensions, codecs, channels, titles, default/forced flags, language normalization (`chi→zh`, `eng→en`), and chapter start/title match. | ffprobe also exposes the JPEG cover **attachment** as stream 5 (`video/mjpeg`, `attached_pic=1`). Matroska attachments are not tracks, so the probe omits it and never uses it as the main video. ffprobe reports AAC profile `LC`; the probe only fills profiles for the requested video/audio families, so AAC profile is `None`. |
| `multi.mp4` | MP4, 1.000 s, 64×48, H.264 Constrained Baseline, AAC 2ch ×2, `mov_text` ×2, chapters | Duration, dimensions, codecs, channels, titles, forced/default flags, languages, and chapters match. | ffprobe exposes the chapter track as stream 5 (`data/bin_data`). The probe treats the chapter track as chapter data, not a media track, and excludes it from `tracks`. AAC profile `LC` is `None` for the same reason as above. |
| `moov_front.mp4`, `moov_back.mp4` | MP4, 1.000 s, 64×48, H.264 + AAC 2ch | Duration, dimensions, codecs, channels, default flags match. | AAC profile `LC` is not emitted. |
| `fragmented.mp4` | fragmented MP4, 64×48, H.264 + AAC 2ch | ffprobe duration `1.128027` s; probe reports `1128` ms (rounded from the `sidx` timescale). Codecs/dimensions/channels match. | Only the expected millisecond rounding; frame tables are skipped as required. |
| `hdr10.mp4` | HEVC Main 10, 64×48, HDR10 | ffprobe `color_transfer=smpte2084`, `color_primaries=bt2020`, Main 10; probe reports `HdrFormat::Hdr10`, profile `Main 10`. | No difference. Color comes from the SPS VUI in `hvcC` because the file has no `colr` box. |
| `hlg.mp4` | HEVC Main 10, 64×48, HLG | ffprobe `color_transfer=arib-std-b67`, Main 10; probe reports `HdrFormat::Hlg`, profile `Main 10`. | No difference. |
| `rotated.mp4` | MP4, H.264 + AAC, display matrix rotation 90° | ffprobe reports stored 64×48 plus rotation side data 90. The probe reports 48×64 (width/height swapped). | Intentional per the field rules: 90°/270° rotation swaps dimensions. |
| `sample.mov` | QuickTime, 1.000 s, 64×48, H.264 + AAC 2ch | Container `QuickTime`, duration, dimensions, codecs, channels match. | ffprobe reports language `und`; the probe maps `und` to `None` per the language rules. |
| `sample.ts` | MPEG-TS (188-byte packets), 64×48, H.264 Constrained Baseline, AAC 2ch ×2, languages `chi`/`eng` | Video/audio codecs, dimensions, channels, track order, and languages (`zh`/`en`) match. | ffprobe format duration is `1.128` s, which includes final-frame duration/stream alignment; the probe reports `0.800` s from the first-to-last PTS span of the longest stream (video PTS span 800 ms; audio PTS span 768 ms), per the timestamp-subtraction rule. A backward jump is accepted as a 33-bit wrap only when the wrapped span is ≤12 hours; the resulting duration must also imply 20 kbps ≤ bitrate ≤ 400 Mbps, otherwise duration is `None`. TS detection scans the first 4 KiB for four sync bytes spaced 188 or 192 apart, so unaligned recordings are supported while plain text beginning with `G` is rejected. |
| `sample.m2ts` | M2TS (192-byte packets), 64×48, H.264 + AAC 2ch | Codecs, dimensions, channels, and packet-size detection match. | Same duration difference as `sample.ts` (`800` ms vs ffprobe `1.128` s); AAC is carried as a private stream with PES `stream_id=0xC0` and ADTS sync, which the probe resolves from the first frame. |
| `sample.avi` | AVI, 1.008 s, 64×48, MPEG-4 Part 2 + AC-3 2ch | Container, duration, dimensions, codecs, channels, default flags match. | ffprobe reports MPEG-4 profile `Simple Profile`; the probe's MPEG-4 profile is `None` (only H.264/HEVC and Dolby Vision profile strings are implemented). |
| `sample.webm` | WebM, 1.008 s, 64×48, VP8 + Opus 2ch | Container `WebM`, duration, dimensions, codecs, channels match. | ffprobe reports VP8 profile `0`; the probe leaves VP8 profile `None`. |

## Read-budget measurements (debug test run)

All numbers below are from the counting `MemSource` in `tests/limits.rs`.

| Scenario | File size | Requests | Bytes read | Limit |
| --- | ---: | ---: | ---: | --- |
| Matroska, 20 tracks, chapters at end via `SeekHead` | 200,912 B | 2 | 69,840 B | ≤ 6 req / ≤ 1 MiB |
| Same plus first audio frame (1.5 MiB skipped video block before it) | 1,500,947 B | 2 | 124,691 B | audio frame allowance ≤ +2 MiB |
| MP4, `moov` in front + 2 MiB trailing data | 2,101,012 B | 1 | 65,536 B | ≤ 6 req / ≤ 512 KiB |
| MP4, `moov` at end with a 10 MiB `stsz` table | 10,489,634 B | 2 | 69,410 B | ≤ 20 req / ≤ 1 MiB |
| MPEG-TS with 6.3 MiB span (head + tail scan) | 6,299,692 B | 17 | 1,056,812 B | ≤ 4 MiB total head+tail |

The small committed fixtures are all below 16 KiB and therefore complete in one
request equal to their file size (for example `multi.mkv`: 1 request / 6,620 B;
`multi.mp4`: 1 request / 8,302 B; `sample.ts`: 1 request / 8,272 B).


## Legacy container comparison

| Fixture | Container / fields | Result vs ffprobe | Differences and reasons |
| --- | --- | --- | --- |
| `sample.asf` | ASF, 64×48, WMV2 + WMAv2 2ch | Width/height, codecs, channels, stream order (video, audio), default/forced flags match. Duration `1064` ms comes from File Properties `play_duration/10000 - preroll`; bitrate is computed from file size / that duration. | ffprobe reports format duration `1.128` s (adding a packet duration; its per-stream duration is `1.064` s) and format bitrate `51765`; the probe reports `1064` ms and `54879` bps from the authoritative header fields. |
| `sample.flv` | FLV, 0.623 s, 64×48, AAC 2ch + FLV1 | Duration (`623` ms from `onMetaData`), dimensions, codecs, channels, stream order (audio before video, matching first media tag), and bitrate match. | No difference. |
| `sample.rm` | RealMedia, 1.008 s, 64×48, RV20 + AC-3 2ch | Duration, dimensions, codecs, channels, stream order, and bitrate match. | No difference. |
| `sample.mpg` | MPEG-PS, 64×48, MPEG-2 video + AC-3 2ch | Dimensions, codecs, channels, stream order match. | ffprobe format duration `0.576` s includes final frame duration; the probe reports the PTS span `0.528` s (and bitrate from that span, `93090` vs ffprobe `85333`), per the first/last timestamp rule. |
| `sample.vob` | VOB / MPEG-PS, 64×48, MPEG-2 video + AC-3 2ch | Dimensions (including `.vob` private_stream_1 AC-3), codecs, channels, stream order match. | Same PTS-span difference (`528` ms vs ffprobe `576` ms; `124121` vs `113777` bps). |

Handcrafted test-only headers cover `RV40`/`cook` RealMedia, RealAudio version
3/4/5 headers (including version 5 `cook`, `sipr`, and `raac`), FLV with missing
or zero `onMetaData.duration` (falls back to the last media tag timestamp),
WMV3/`WMVA`/VC1 ASF codec names, and MPEG-PS private_stream_1 DTS (`dts`), DVD
LPCM (`pcm_dvd`), and DVD subtitle (`dvd_subtitle`) streams.

## Legacy read budgets

| Scenario | File size | Requests | Bytes read | Limit |
| --- | ---: | ---: | ---: | --- |
| ASF header + 2 MiB trailing data | 2,104,451 B | 1 | 65,536 B | ≤ 6 req / ≤ 1 MiB |
| RealMedia header + 2 MiB trailing data | 2,101,977 B | 1 | 65,536 B | ≤ 6 req / ≤ 1 MiB |
| FLV with metadata, small fixture | 2,931 B | 1 | 2,931 B | ≤ 6 req / ≤ 1 MiB |
| FLV without metadata, 1.5 MiB body, last tag at 5000 ms | > 1.5 MB | 4 | 255,058 B | ≤ 6 req / ≤ 1 MiB |
| MPEG-PS/VOB tests | small fixtures | 1 | file size | head+tail ≤ 4 MiB |

## Bad-file checks

`tests/bad_files.rs` runs each of the 18 committed fixtures through a
truncation at every byte position within the first 64 KiB (or the whole file
when shorter, including empty and full prefixes) and 20,000 fixed-seed byte
mutations (466,982 probes total: 106,982 truncations and 360,000 mutations). No
probe panicked, crashed, or exceeded the 100 ms per-probe assertion after the
bounds fixes. The full debug test suite runs in about 35 seconds; the worst
single probe observed in local debug runs on the shared machine was 27.6 ms
(host scheduling noise; the per-probe assertion is 100 ms and a single retry
is allowed only to filter a scheduling hiccup).
