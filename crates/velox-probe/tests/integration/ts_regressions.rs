use crate::common;

use common::*;
use velox_probe::{Container, ProbeError};

fn simple_ts(first_pts: u64, last_pts: u64, pad_packets: usize) -> Vec<u8> {
    let pmt = ts_pmt(0x101, &[], &[(0x1B, 0x101, Vec::new())]);
    let mut file = Vec::new();
    file.extend(ts_packet(0, true, &ts_pat(1, 0x100), 0));
    file.extend(ts_packet(0x100, true, &pmt, 0));
    let frame = [0u8, 0, 0, 1, 0x09, 0xF0, 0x00, 0x00, 0x01, 0x00];
    for pkt in ts_pes_packets(0x101, 0xE0, Some(first_pts), &frame) {
        file.extend(pkt);
    }
    let mut cc = 0u8;
    for _ in 0..pad_packets {
        file.extend(ts_packet(0x1FFF, false, &[], cc));
        cc = cc.wrapping_add(1);
    }
    for pkt in ts_pes_packets(0x101, 0xE0, Some(last_pts), &frame) {
        file.extend(pkt);
    }
    file
}

#[tokio::test]
async fn ts_true_wrap_duration() {
    // Wrap across 2^33 with a 1 second span; enough bytes for >= 20 kbps.
    let first = (1u64 << 33) - 45_000;
    let last = 45_000;
    let file = simple_ts(first, last, 30);
    let p = probe_mem(file).await.expect("wrapped ts");
    assert_eq!(p.container, Container::MpegTs);
    assert_eq!(p.file.duration_ms, Some(1000));
    assert!(p.file.bit_rate_bps.is_some());
}

#[tokio::test]
async fn ts_splice_reset_duration_unknown() {
    // Timestamp jumps backwards by 9 s from 10 s to 1 s: naive wrap would be
    // ~26.5 hours, so the duration must stay unknown.
    let first = 90_000 * 10;
    let last = 90_000;
    let file = simple_ts(first, last, 30);
    let p = probe_mem(file).await.expect("reset ts");
    assert_eq!(p.container, Container::MpegTs);
    assert_eq!(p.file.duration_ms, None);
    assert_eq!(p.file.bit_rate_bps, None);
}

#[tokio::test]
async fn ts_bitrate_sanity_rejects_unreasonable() {
    // 1 ms span with ~100 KiB file => > 400 Mbps.
    let high = simple_ts(0, 90, 560);
    assert!(high.len() > 100_000);
    let p = probe_mem(high).await.expect("high bitrate ts");
    assert_eq!(p.file.duration_ms, None);
    assert_eq!(p.file.bit_rate_bps, None);

    // 10 s span with a tiny file => < 20 kbps.
    let low = simple_ts(0, 900_000, 0);
    assert!(low.len() < 4_000);
    let p = probe_mem(low).await.expect("low bitrate ts");
    assert_eq!(p.file.duration_ms, None);
    assert_eq!(p.file.bit_rate_bps, None);
}

#[tokio::test]
async fn ts_unaligned_start_detected_and_probed() {
    // Fixture preceded by garbage so the first sync is not on a 188-byte file
    // boundary and the first byte is not 0x47.
    let fixture = fixture("sample.ts");
    let mut shifted = vec![0xAAu8; 17];
    shifted.extend_from_slice(&fixture);
    let p = probe_mem(shifted).await.expect("shifted ts");
    assert_eq!(p.container, Container::MpegTs);
    assert_eq!(p.file.tracks.len(), 3);
    assert_eq!(p.file.duration_ms, Some(800));

    // > 1 MiB file with a 13-byte prefix: head scan reaches its 1 MiB cap and
    // the tail scan must find the last PTS using the same unaligned sync base.
    let mut big = vec![0x55u8; 13];
    let first = 0u64;
    let last = 90_000u64;
    big.extend(simple_ts(first, last, 6_600));
    assert!(big.len() > 1024 * 1024);
    let p = probe_mem(big).await.expect("big shifted ts");
    assert_eq!(p.container, Container::MpegTs);
    assert_eq!(p.file.duration_ms, Some(1000));
    assert!(p.bytes_read <= 4 * 1024 * 1024);
}

#[tokio::test]
async fn ts_non_packet_text_starting_with_g_is_rejected() {
    // Text starting with ASCII 'G' (0x47) must not be mistaken for TS.
    let text = b"Good morning, this is a plain text file\n".repeat(200);
    let err = probe_mem(text).await.unwrap_err();
    assert!(matches!(err, ProbeError::Unsupported));

    // Three sync bytes with 188 spacing are not enough (need four).
    let mut almost = vec![0u8; 188 * 3 + 1];
    almost[0] = 0x47;
    almost[188] = 0x47;
    almost[376] = 0x47;
    let err = probe_mem(almost).await.unwrap_err();
    assert!(matches!(err, ProbeError::Unsupported));
}
#[tokio::test]
async fn ts_short_pes_payload_with_pts_flag_does_not_panic() {
    let pmt = ts_pmt(0x101, &[], &[(0x1B, 0x101, Vec::new())]);
    let mut file = Vec::new();
    file.extend(ts_packet(0, true, &ts_pat(1, 0x100), 0));
    file.extend(ts_packet(0x100, true, &pmt, 0));

    // Adaptation-field stuffing leaves only 10 payload bytes: enough for the
    // 9-byte PES prefix and PTS flag, but not the 14 bytes a PTS needs.
    let mut pkt = vec![0xFFu8; 188];
    pkt[0] = 0x47;
    pkt[1] = 0x40 | ((0x101 >> 8) as u8 & 0x1f);
    pkt[2] = 0x01;
    pkt[3] = 0x30;
    pkt[4] = 173;
    pkt[5] = 0;
    let payload_start = 4 + 1 + 173;
    pkt[payload_start..payload_start + 10]
        .copy_from_slice(&[0, 0, 1, 0xE0, 0, 0, 0x80, 0x80, 0x00, 0x21]);
    file.extend(pkt);
    file.extend(ts_packet(0x1FFF, false, &[], 0));

    let p = probe_mem(file).await.expect("short pes ts");
    assert_eq!(p.container, Container::MpegTs);
}
