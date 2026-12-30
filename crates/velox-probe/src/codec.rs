//! Codec name mapping and tiny audio header analyzers.

use crate::bitstream::BitReader;

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct AudioInfo {
    pub channels: Option<u32>,
    pub profile: Option<String>,
    pub atmos: bool,
}

pub(crate) fn analyze_audio(
    codec: &str,
    data: &[u8],
    container_channels: Option<u32>,
) -> AudioInfo {
    let mut info = AudioInfo {
        channels: container_channels,
        ..Default::default()
    };
    match codec {
        "truehd" => {
            if let Some(t) = parse_truehd(data) {
                info.atmos = t.atmos;
                if t.atmos {
                    info.profile = Some("Atmos".into());
                }
            }
        }
        "eac3" => {
            if let Some(e) = parse_eac3(data) {
                if info.channels.is_none() {
                    info.channels = e.channels;
                }
                if e.atmos {
                    info.atmos = true;
                    info.profile = Some("Atmos".into());
                }
            }
        }
        "ac3" => {
            if let Some(ch) = parse_ac3_channels(data) {
                if info.channels.is_none() {
                    info.channels = Some(ch);
                }
            }
        }
        "dts" => {
            let d = parse_dts(data);
            if info.channels.is_none() {
                info.channels = d.channels;
            }
            if let Some(p) = d.profile {
                info.profile = Some(p);
            }
        }
        "aac" if info.channels.is_none() => {
            info.channels = parse_adts_channels(data);
        }
        _ => {}
    }
    info
}

fn parse_truehd(data: &[u8]) -> Option<TrueHdInfo> {
    let limit = data.len().min(64 * 1024);
    let slice = &data[..limit];
    let mut start = 0usize;
    while start + 18 <= slice.len() {
        let Some(rel) = slice[start..]
            .windows(4)
            .position(|w| w == [0xF8, 0x72, 0x6F, 0xBA])
        else {
            break;
        };
        let pos = start + rel;
        if pos + 18 > slice.len() {
            break;
        }
        // Major sync signature 0xB752 follows format_info at bytes 8..10.
        if slice[pos + 8] == 0xB7 && slice[pos + 9] == 0x52 {
            // FBA major sync layout (Dolby TrueHD / MLP major sync): byte 16 is
            // substreams (4) + extended_substream_info (4), byte 17 is
            // substream_info. Bit 7 of substream_info selects the object
            // presentation (Atmos) per the TrueHD major-sync syntax.
            let substream_info = slice[pos + 17];
            return Some(TrueHdInfo {
                atmos: substream_info & 0x80 != 0,
            });
        }
        start = pos + 1;
    }
    None
}

struct TrueHdInfo {
    atmos: bool,
}

fn acmod_channels(acmod: u32, lfeon: bool) -> u32 {
    let base = match acmod {
        0 => 2,
        1 => 1,
        2 => 2,
        3 => 3,
        4 => 3,
        5 => 4,
        6 => 4,
        7 => 5,
        _ => 2,
    };
    base + if lfeon { 1 } else { 0 }
}

struct Eac3Info {
    channels: Option<u32>,
    atmos: bool,
}

fn parse_eac3(data: &[u8]) -> Option<Eac3Info> {
    let limit = data.len().min(64 * 1024);
    let slice = &data[..limit];
    let mut start = 0usize;
    while start + 6 <= slice.len() {
        let Some(rel) = slice[start..].windows(2).position(|w| w == [0x0B, 0x77]) else {
            break;
        };
        let pos = start + rel;
        if let Some(info) = parse_eac3_at(&slice[pos..]) {
            return Some(info);
        }
        start = pos + 1;
    }
    None
}

fn parse_eac3_at(data: &[u8]) -> Option<Eac3Info> {
    let mut br = BitReader::new(data);
    if br.read_bits(16)? != 0x0B77 {
        return None;
    }
    let strmtyp = br.read_bits(2)?;
    let _substreamid = br.read_bits(3)?;
    let frmsiz = br.read_bits(11)?;
    if frmsiz == 0 {
        return None;
    }
    let fscod = br.read_bits(2)?;
    let numblks = if fscod == 3 {
        let _ = br.read_bits(2)?;
        3u32
    } else {
        match br.read_bits(2)? {
            0 => 1,
            1 => 2,
            2 => 3,
            _ => 6,
        }
    };
    let acmod = br.read_bits(3)?;
    let lfeon = br.read_bit()? != 0;
    let bsid = br.read_bits(5)?;
    if bsid <= 10 {
        return None;
    }
    let _dialnorm = br.read_bits(5)?;
    if br.read_bit()? != 0 {
        let _ = br.read_bits(8)?;
    }
    if acmod == 0 {
        let _ = br.read_bits(5)?;
        if br.read_bit()? != 0 {
            let _ = br.read_bits(8)?;
        }
    }
    if strmtyp == 1 && br.read_bit()? != 0 {
        let _ = br.read_bits(16)?;
    }
    let mixmdate = br.read_bit()? != 0;
    if mixmdate {
        // Mixing metadata is rarely present in transport streams and its
        // variable-length tail would require parsing unrelated mixing tables.
        // Do not guess; leave profile unknown for this frame.
        return Some(Eac3Info {
            channels: Some(acmod_channels(acmod, lfeon)),
            atmos: false,
        });
    }
    let infomdate = br.read_bit()? != 0;
    if infomdate {
        let _bsmod = br.read_bits(3)?;
        let _copyrightb = br.read_bit()?;
        let _origbs = br.read_bit()?;
        if acmod == 2 {
            let _dsurmod = br.read_bits(2)?;
            let _dheadphonmod = br.read_bits(2)?;
        }
        if acmod >= 6 {
            let _dsurexmod = br.read_bits(2)?;
        }
        if br.read_bit()? != 0 {
            let _mixlevel = br.read_bits(5)?;
            let _roomtyp = br.read_bits(2)?;
            let _adconvtyp = br.read_bits(1)?;
        }
        if acmod == 0 && br.read_bit()? != 0 {
            let _mixlevel2 = br.read_bits(5)?;
            let _roomtyp2 = br.read_bits(2)?;
            let _adconvtyp2 = br.read_bits(1)?;
        }
        if fscod < 3 {
            let _sourcefscod = br.read_bit()?;
        }
    }
    if strmtyp == 0 && numblks != 6 {
        let _convsync = br.read_bit()?;
    }
    if strmtyp == 2 {
        let blkid = if numblks == 6 {
            true
        } else {
            br.read_bit()? != 0
        };
        if blkid {
            let _frmsizecod = br.read_bits(6)?;
        }
    }
    let mut atmos = false;
    if br.read_bit()? != 0 {
        let addbsil = br.read_bits(6)?;
        let len = addbsil as usize + 1;
        let mut bytes = Vec::with_capacity(len.min(64));
        for _ in 0..len {
            bytes.push(br.read_bits(8)? as u8);
        }
        if let Some(&first) = bytes.first() {
            // ETSI TS 102 366 Annex E: addbsi carries the E-AC-3 extension
            // flags; bit 0 of the first byte is flag_ec3_extension_type_a
            // (JOC / Dolby Atmos). Its complexity_index_type_a byte follows.
            let flag_a = first & 1 != 0;
            atmos = flag_a && (bytes.len() >= 2 || addbsil == 0);
        }
    }
    Some(Eac3Info {
        channels: Some(acmod_channels(acmod, lfeon)),
        atmos,
    })
}

fn parse_ac3_channels(data: &[u8]) -> Option<u32> {
    let limit = data.len().min(32 * 1024);
    let slice = &data[..limit];
    let mut start = 0usize;
    while start + 7 <= slice.len() {
        let Some(rel) = slice[start..].windows(2).position(|w| w == [0x0B, 0x77]) else {
            break;
        };
        let pos = start + rel;
        let mut br = BitReader::new(&slice[pos..]);
        if let Some(ch) = (|| {
            if br.read_bits(16)? != 0x0B77 {
                return None;
            }
            // AC-3 BSI: syncword, crc1 (16), fscod (2), frmsizecod (6), bsid.
            let _crc1 = br.read_bits(16)?;
            let _fscod = br.read_bits(2)?;
            let _frmsizecod = br.read_bits(6)?;
            let bsid = br.read_bits(5)?;
            if bsid > 10 {
                return None;
            }
            let _bsmod = br.read_bits(3)?;
            let acmod = br.read_bits(3)?;
            if acmod & 1 != 0 && acmod != 1 {
                let _ = br.read_bits(2)?;
            }
            if acmod & 4 != 0 {
                let _ = br.read_bits(2)?;
            }
            if acmod == 2 {
                let _ = br.read_bits(2)?;
            }
            let lfeon = br.read_bit()? != 0;
            Some(acmod_channels(acmod, lfeon))
        })() {
            return Some(ch);
        }
        start = pos + 1;
    }
    None
}

pub(crate) fn parse_adts_channels(data: &[u8]) -> Option<u32> {
    let limit = data.len().min(4096);
    for i in 0..limit.saturating_sub(7) {
        let b = &data[i..];
        if b[0] == 0xFF && (b[1] & 0xF0) == 0xF0 {
            let chconf = (((b[2] & 0x01) as u32) << 2) | ((b[3] >> 6) as u32 & 0x03);
            return mapped_aac_channels(chconf);
        }
    }
    None
}

fn mapped_aac_channels(config: u32) -> Option<u32> {
    match config {
        1 => Some(1),
        2 => Some(2),
        3 => Some(3),
        4 => Some(4),
        5 => Some(5),
        6 => Some(6),
        7 => Some(8),
        11 => Some(7),
        12 => Some(8),
        14 => Some(8),
        _ => None,
    }
}

pub(crate) fn parse_audio_specific_config(data: &[u8]) -> Option<u32> {
    let mut br = BitReader::new(data);
    let mut object_type = br.read_bits(5)?;
    if object_type == 31 {
        object_type = 32 + br.read_bits(6)?;
    }
    let freq_idx = br.read_bits(4)?;
    if freq_idx == 15 {
        let _ = br.read_bits(24)?;
    }
    let channel_config = br.read_bits(4)?;
    if channel_config == 0 {
        // Program config element; uncommon in MP4 and too complex to infer.
        return None;
    }
    // Skip the rest; the channel configuration above is sufficient for common
    // AAC-LC/HE-AAC sample entries.
    let _ = object_type;
    mapped_aac_channels(channel_config)
}

pub(crate) fn parse_opus_head_channels(data: &[u8]) -> Option<u32> {
    if data.len() >= 10 && &data[..8] == b"OpusHead" {
        return Some(data[9] as u32);
    }
    if data.len() >= 2 {
        return Some(data[1] as u32);
    }
    None
}

pub(crate) fn parse_flac_streaminfo_channels(data: &[u8]) -> Option<u32> {
    if data.len() < 18 {
        return None;
    }
    let mut br = BitReader::new(data);
    br.skip_bits(16 + 16 + 24 + 24 + 20)?;
    let ch = br.read_bits(3)? + 1;
    Some(ch)
}

struct DtsCoreInfo {
    channels: Option<u32>,
}

fn parse_dts_core_at(data: &[u8]) -> Option<DtsCoreInfo> {
    let mut br = BitReader::new(data);
    let sync = br.read_bits(32)?;
    if sync != 0x7FFE8001 {
        return None;
    }
    let _ftype = br.read_bit()?;
    let _short = br.read_bits(5)?;
    let _cpf = br.read_bit()?;
    let nblks = br.read_bits(7)?;
    if nblks < 5 {
        return None;
    }
    let fsize = br.read_bits(14)?;
    if !(95..=16383).contains(&fsize) {
        return None;
    }
    let amode = br.read_bits(6)?;
    let _sfreq = br.read_bits(4)?;
    let _rate = br.read_bits(5)?;
    let _fixed = br.read_bit()?;
    let _dynf = br.read_bit()?;
    let _timef = br.read_bit()?;
    let _auxf = br.read_bit()?;
    let _hdcd = br.read_bit()?;
    let _ext_audio_id = br.read_bits(3)?;
    let _ext_audio = br.read_bit()?;
    let _aspf = br.read_bit()?;
    let lff = br.read_bits(2)?;
    let channels = match amode {
        0 => Some(1),
        1..=4 => Some(2),
        5..=6 => Some(3),
        7..=8 => Some(4),
        9 => Some(5),
        10..=12 => Some(6),
        13 => Some(7),
        14..=15 => Some(8),
        _ => None,
    }
    .map(|c| c + if lff != 0 { 1 } else { 0 });
    Some(DtsCoreInfo { channels })
}

struct DtsAssetInfo {
    coding_mode: u32,
    mask: u32,
    channels: Option<u32>,
}

fn parse_dts_substream_asset(data: &[u8]) -> Option<DtsAssetInfo> {
    let mut br = BitReader::new(data);
    let sync = br.read_bits(32)?;
    if sync != 0x6458_2025 {
        return None;
    }
    let _user = br.read_bits(8)?;
    let ext_ss_index = br.read_bits(2)?;
    let header_size_type = br.read_bit()?;
    let header_bits = if header_size_type == 0 { 8 } else { 12 };
    let exss_bits = if header_size_type == 0 { 16 } else { 20 };
    let _header_size = br.read_bits(header_bits)? + 1;
    let _exss_size = br.read_bits(exss_bits)? + 1;
    let static_fields = br.read_bit()? != 0;
    let mut num_assets = 1u32;
    let mut mix_out_chs: Vec<usize> = Vec::new();
    let mut mix_enbl = false;
    if static_fields {
        let _ref_clock = br.read_bits(2)?;
        let _frame_duration = br.read_bits(3)?;
        if br.read_bit()? != 0 {
            let _time_stamp = br.read_bits(36)?;
        }
        let num_present = br.read_bits(3)? + 1;
        num_assets = br.read_bits(3)? + 1;
        if num_present > 8 || num_assets > 8 {
            return None;
        }
        let mut active_masks = Vec::new();
        for _ in 0..num_present {
            active_masks.push(br.read_bits(ext_ss_index + 1)?);
        }
        for active in &active_masks {
            for ss in 0..=ext_ss_index {
                if (active >> ss) & 1 != 0 {
                    let _ = br.read_bits(8)?;
                }
            }
        }
        mix_enbl = br.read_bit()? != 0;
        if mix_enbl {
            let _adj = br.read_bits(2)?;
            let mask_bits = (br.read_bits(2)? + 1) << 2;
            let num_cfg = br.read_bits(2)? + 1;
            if num_cfg > 4 {
                return None;
            }
            for _ in 0..num_cfg {
                let mask = br.read_bits(mask_bits)?;
                mix_out_chs.push(mask.count_ones() as usize);
            }
        }
    }
    let mut asset_sizes = Vec::new();
    for _ in 0..num_assets {
        asset_sizes.push(br.read_bits(exss_bits)? + 1);
    }
    let _ = asset_sizes;
    // First audio asset descriptor.
    let _asset_size = br.read_bits(9)? + 1;
    let _asset_index = br.read_bits(3)?;
    let mut total_chs = None;
    let mut embedded_stereo = false;
    let mut embedded_six = false;
    let mut layout_masks: Vec<u32> = Vec::new();
    if static_fields {
        if br.read_bit()? != 0 {
            let _asset_type = br.read_bits(4)?;
        }
        if br.read_bit()? != 0 {
            let _language = br.read_bits(24)?;
        }
        if br.read_bit()? != 0 {
            let n = br.read_bits(10)? + 1;
            br.skip_bits(n.checked_mul(8)?)?;
        }
        let _bit_res = br.read_bits(5)?;
        let _max_sr = br.read_bits(4)?;
        let chs = br.read_bits(8)? + 1;
        total_chs = Some(chs);
        let one_to_one = br.read_bit()? != 0;
        if one_to_one {
            if chs > 2 {
                embedded_stereo = br.read_bit()? != 0;
            }
            if chs > 6 {
                embedded_six = br.read_bit()? != 0;
            }
            let spkr_mask_enabled = br.read_bit()? != 0;
            let mut spkr_mask_bits = 0u32;
            if spkr_mask_enabled {
                spkr_mask_bits = (br.read_bits(2)? + 1) << 2;
                let _activity = br.read_bits(spkr_mask_bits)?;
            }
            let num_remap = br.read_bits(3)?;
            for _ in 0..num_remap {
                layout_masks.push(br.read_bits(if spkr_mask_enabled {
                    spkr_mask_bits
                } else {
                    0
                })?);
            }
            for &mask in &layout_masks {
                let num_spkrs = mask.count_ones();
                let num_dec_ch = br.read_bits(5)? + 1;
                for _ in 0..num_spkrs {
                    let remap_mask = br.read_bits(num_dec_ch)?;
                    let n_coef = remap_mask.count_ones();
                    br.skip_bits(n_coef.checked_mul(5)?)?;
                }
            }
        } else {
            let _repr = br.read_bits(3)?;
        }
    }
    let drc_present = br.read_bit()? != 0;
    if drc_present {
        let _ = br.read_bits(8)?;
    }
    let dial_present = br.read_bit()? != 0;
    if dial_present {
        let _ = br.read_bits(5)?;
    }
    if drc_present && embedded_stereo {
        let _ = br.read_bits(8)?;
    }
    let mix_meta_present = if mix_enbl { br.read_bit()? != 0 } else { false };
    if mix_meta_present {
        let _external_mix = br.read_bit()?;
        let _post_gain = br.read_bits(6)?;
        let control_drc = br.read_bits(2)?;
        if control_drc < 3 {
            let _ = br.read_bits(3)?;
        } else {
            let _ = br.read_bits(8)?;
        }
        let per_ch_scale = br.read_bit()? != 0;
        for &n_out in &mix_out_chs {
            if per_ch_scale {
                let _ = br.read_bits((n_out * 6) as u32)?;
            } else {
                let _ = br.read_bits(6)?;
            }
        }
        let mut n_dec_ch = vec![total_chs.unwrap_or(2) as usize];
        if embedded_six {
            n_dec_ch.push(6);
        }
        if embedded_stereo {
            n_dec_ch.push(2);
        }
        for &n_out in &mix_out_chs {
            for &dec_ch in &n_dec_ch {
                for _ in 0..dec_ch {
                    let mask = br.read_bits(n_out as u32)?;
                    br.skip_bits(mask.count_ones() * 6)?;
                }
            }
        }
    }
    let coding_mode = br.read_bits(2)?;
    let mask = if coding_mode == 0 {
        br.read_bits(12)?
    } else if coding_mode == 1 {
        0x200
    } else {
        0
    };
    Some(DtsAssetInfo {
        coding_mode,
        mask,
        channels: total_chs,
    })
}

struct DtsInfo {
    channels: Option<u32>,
    profile: Option<String>,
}

fn parse_dts(data: &[u8]) -> DtsInfo {
    let limit = data.len().min(64 * 1024);
    let slice = &data[..limit];
    let core_pos = find_be_u32(slice, 0x7FFE8001);
    let ext_pos = find_be_u32(slice, 0x6458_2025);
    let core = core_pos.and_then(|p| parse_dts_core_at(&slice[p..]));
    let asset = ext_pos.and_then(|p| parse_dts_substream_asset(&slice[p..]));
    let mut channels = None;
    let mut profile = None;

    let xll_sync_pos = find_be_u32(slice, 0x41A29547);
    let has_xll_asset = asset
        .as_ref()
        .map(|a| a.coding_mode == 1 || a.mask & 0x200 != 0)
        .unwrap_or(false);
    let has_xll = has_xll_asset || (ext_pos.is_some() && xll_sync_pos.is_some());
    let has_ext = ext_pos.is_some();
    if has_xll {
        let x = find_be_u32(slice, 0x0200_0850);
        let imax =
            find_be_u32(slice, 0xF14000D0).or_else(|| find_be_u32_shifted(slice, 0xF14000D0));
        if x.is_some() || imax.is_some() {
            profile = Some("DTS:X".into());
        } else {
            profile = Some("DTS-HD MA".into());
        }
    } else if asset.is_some() || has_ext {
        profile = Some("DTS-HD HRA".into());
    } else if core.is_some() {
        profile = Some("DTS".into());
    }
    if let Some(ch) = asset.as_ref().and_then(|a| a.channels) {
        channels = Some(ch);
    }
    if channels.is_none() {
        if let Some(c) = core.as_ref().and_then(|c| c.channels) {
            channels = Some(c);
        }
    }
    if channels.is_none() {
        channels = parse_dts_core_channels(slice);
    }
    DtsInfo { channels, profile }
}

fn find_be_u32(data: &[u8], needle: u32) -> Option<usize> {
    let bytes = needle.to_be_bytes();
    data.windows(4).position(|w| w == bytes)
}

fn find_be_u32_shifted(data: &[u8], needle: u32) -> Option<usize> {
    data.windows(4).position(|w| {
        let v = u32::from_be_bytes([w[0], w[1], w[2], w[3]]);
        (v >> 1) == (needle >> 1)
    })
}

fn parse_dts_core_channels(data: &[u8]) -> Option<u32> {
    let pos = find_be_u32(data, 0x7FFE8001)?;
    parse_dts_core_at(&data[pos..]).and_then(|c| c.channels)
}

// Matroska codec IDs.
pub(crate) fn map_matroska_video_codec(id: &str, codec_private: Option<&[u8]>) -> String {
    match id {
        "V_MPEGH/ISO/HEVC" => "hevc".into(),
        "V_MPEG4/ISO/AVC" => "h264".into(),
        "V_AV1" => "av1".into(),
        "V_VP9" => "vp9".into(),
        "V_VP8" => "vp8".into(),
        "V_MPEG2" => "mpeg2video".into(),
        "V_MPEG4/ISO/ASP" | "V_MPEG4/ISO/SP" | "V_MPEG4/ISO/AP" | "V_MPEG4/ISO/AVC1" => {
            "mpeg4".into()
        }
        "V_MS/VFW/FOURCC" => {
            if let Some(p) = codec_private {
                if p.len() >= 20 {
                    let fcc = [p[16], p[17], p[18], p[19]];
                    return map_avi_video_codec(&fcc);
                }
            }
            id.to_string()
        }
        "V_MJPEG" => "mjpeg".into(),
        _ => id.to_string(),
    }
}

pub(crate) fn map_matroska_audio_codec(id: &str, bit_depth: Option<u32>) -> String {
    match id {
        "A_TRUEHD" => "truehd".into(),
        "A_EAC3" => "eac3".into(),
        "A_AC3" => "ac3".into(),
        "A_DTS" => "dts".into(),
        "A_FLAC" => "flac".into(),
        "A_AAC" => "aac".into(),
        "A_AAC/MPEG2/LC" | "A_AAC/MPEG2/LC/SBR" | "A_AAC/MPEG4/LC" | "A_AAC/MPEG4/LC/SBR"
        | "A_AAC/MPEG4/MAIN" | "A_AAC/MPEG4/SSR" | "A_AAC/MPEG4/LTP" => "aac".into(),
        "A_OPUS" => "opus".into(),
        "A_VORBIS" => "vorbis".into(),
        "A_MPEG/L3" => "mp3".into(),
        "A_MPEG/L2" => "mp2".into(),
        "A_ALAC" => "alac".into(),
        "A_PCM/INT/LIT" => match bit_depth.unwrap_or(16) {
            8 => "pcm_u8".into(),
            16 => "pcm_s16le".into(),
            24 => "pcm_s24le".into(),
            32 => "pcm_s32le".into(),
            _ => "pcm_s16le".into(),
        },
        "A_PCM/INT/BIG" => match bit_depth.unwrap_or(16) {
            16 => "pcm_s16be".into(),
            24 => "pcm_s24be".into(),
            32 => "pcm_s32be".into(),
            _ => "pcm_s16be".into(),
        },
        "A_PCM/FLOAT/IEEE" => match bit_depth.unwrap_or(32) {
            64 => "pcm_f64le".into(),
            _ => "pcm_f32le".into(),
        },
        _ => id.to_string(),
    }
}

pub(crate) fn map_matroska_subtitle_codec(id: &str) -> String {
    match id {
        "S_TEXT/UTF8" | "S_TEXT/ASCII" => "subrip".into(),
        "S_TEXT/ASS" | "S_TEXT/SSA" => "ass".into(),
        "S_TEXT/WEBVTT" => "webvtt".into(),
        "S_HDMV/PGS" => "hdmv_pgs_subtitle".into(),
        "S_VOBSUB" => "dvd_subtitle".into(),
        _ => id.to_string(),
    }
}

pub(crate) fn map_mp4_video_codec(fourcc: &[u8; 4]) -> (String, bool) {
    match fourcc {
        b"avc1" | b"avc3" => ("h264".into(), false),
        b"hvc1" | b"hev1" => ("hevc".into(), false),
        b"dvhe" | b"dvh1" => ("hevc".into(), true),
        b"av01" => ("av1".into(), false),
        b"vp09" => ("vp9".into(), false),
        b"vp08" => ("vp8".into(), false),
        b"mp4v" => ("mpeg4".into(), false),
        b"mp2v" | b"m2v1" => ("mpeg2video".into(), false),
        b"vc-1" | b"wvc1" => ("vc1".into(), false),
        b"jpeg" | b"mjpa" | b"mjpb" => ("mjpeg".into(), false),
        _ => {
            let s = String::from_utf8_lossy(fourcc).trim().to_string();
            (if s.is_empty() { "unknown".into() } else { s }, false)
        }
    }
}

pub(crate) fn map_mp4_audio_codec(fourcc: &[u8; 4]) -> String {
    match fourcc {
        b"mp4a" => "aac".into(),
        b"ac-3" => "ac3".into(),
        b"ec-3" => "eac3".into(),
        b"dtsc" | b"dtse" | b"dtsh" | b"dtsl" | b"dtsx" => "dts".into(),
        b"Opus" | b"opus" => "opus".into(),
        b"fLaC" => "flac".into(),
        b"alac" => "alac".into(),
        b"lpcm" | b"ipcm" | b"sowt" | b"twos" | b"raw " => "pcm_s16le".into(),
        _ => {
            let s = String::from_utf8_lossy(fourcc).trim().to_string();
            if s.is_empty() {
                "unknown".into()
            } else {
                s
            }
        }
    }
}

pub(crate) fn map_mp4_subtitle_codec(fourcc: &[u8; 4]) -> String {
    match fourcc {
        b"tx3g" => "mov_text".into(),
        b"wvtt" => "webvtt".into(),
        b"text" => "mov_text".into(),
        _ => {
            let s = String::from_utf8_lossy(fourcc).trim().to_string();
            if s.is_empty() {
                "unknown".into()
            } else {
                s
            }
        }
    }
}

pub(crate) fn map_avi_video_codec(fourcc: &[u8; 4]) -> String {
    let lower: String = fourcc
        .iter()
        .map(|&b| (b as char).to_ascii_lowercase())
        .collect();
    match lower.as_str() {
        "h264" | "x264" | "avc1" | "davc" | "vssh" => "h264".into(),
        "hevc" | "h265" | "hvc1" | "hev1" | "x265" => "hevc".into(),
        "av01" => "av1".into(),
        "vp90" => "vp9".into(),
        "vp80" => "vp8".into(),
        "mpg2" | "mpeg" | "em2v" | "m2v1" => "mpeg2video".into(),
        "xvid" | "divx" | "dx50" | "fmp4" | "mp4v" | "m4s2" => "mpeg4".into(),
        "wvc1" | "vc1 " => "vc1".into(),
        "mjpg" => "mjpeg".into(),
        _ => {
            let s = String::from_utf8_lossy(fourcc).trim().to_string();
            if s.is_empty() {
                "unknown".into()
            } else {
                s
            }
        }
    }
}

pub(crate) fn map_avi_audio_codec(tag: u16, bits: u16) -> String {
    match tag {
        0x0001 => match bits {
            8 => "pcm_u8".into(),
            24 => "pcm_s24le".into(),
            32 => "pcm_s32le".into(),
            _ => "pcm_s16le".into(),
        },
        0x0003 => match bits {
            64 => "pcm_f64le".into(),
            _ => "pcm_f32le".into(),
        },
        0x0055 => "mp3".into(),
        0x0050 => "mp2".into(),
        0x2000 => "ac3".into(),
        0x2001 => "dts".into(),
        0x0160 => "wmav1".into(),
        0x0161 => "wmav2".into(),
        0x0162 => "wmapro".into(),
        0x0163 => "wmalossless".into(),
        0x000a => "wmavoice".into(),
        0x00ff | 0x1600 | 0x1601 | 0x1602 => "aac".into(),
        0xf1ac => "flac".into(),
        0x6d61 => "alac".into(),
        other => format!("0x{other:04x}"),
    }
}

pub(crate) fn map_mp4_dv_config(data: &[u8]) -> Option<(u8, u8)> {
    for offset in [0usize, 4usize] {
        if data.len() < offset + 4 {
            continue;
        }
        let mut br = BitReader::new(&data[offset..]);
        let Some(major) = br.read_bits(4) else {
            continue;
        };
        let _minor = br.read_bits(4);
        let Some(profile) = br.read_bits(7) else {
            continue;
        };
        let _level = br.read_bits(6);
        let _rpu = br.read_bit();
        let _el = br.read_bit();
        let _bl = br.read_bit();
        let Some(compat) = br.read_bits(4) else {
            continue;
        };
        if major != 0 && profile <= 10 {
            return Some((profile as u8, compat as u8));
        }
    }
    None
}

pub(crate) fn dv_profile_string(profile: u8, compat: u8) -> String {
    if compat != 0 {
        format!("Dolby Vision {profile}.{compat}")
    } else {
        format!("Dolby Vision {profile}")
    }
}
