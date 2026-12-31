//! Small bitstream readers for public video/audio signaling.
//!
//! Only header fields needed for probing are parsed. All reads are bounds
//! checked and all loops have fixed or input-bounded limits.

pub(crate) struct BitReader<'a> {
    data: &'a [u8],
    pos: usize,
}

impl<'a> BitReader<'a> {
    pub(crate) fn new(data: &'a [u8]) -> Self {
        Self { data, pos: 0 }
    }

    pub(crate) fn bits_left(&self) -> usize {
        self.data.len().saturating_mul(8).saturating_sub(self.pos)
    }

    pub(crate) fn read_bit(&mut self) -> Option<u32> {
        if self.pos >= self.data.len().saturating_mul(8) {
            return None;
        }
        let byte = self.data[self.pos >> 3];
        let bit = (byte >> (7 - (self.pos & 7))) & 1;
        self.pos += 1;
        Some(bit as u32)
    }

    pub(crate) fn read_bits(&mut self, n: u32) -> Option<u32> {
        if n > 32 {
            return None;
        }
        let mut v = 0u32;
        for _ in 0..n {
            v = (v << 1) | self.read_bit()?;
        }
        Some(v)
    }

    pub(crate) fn skip_bits(&mut self, n: u32) -> Option<()> {
        if self.bits_left() < n as usize {
            return None;
        }
        self.pos += n as usize;
        Some(())
    }

    fn read_ue(&mut self) -> Option<u32> {
        let mut zeros = 0u32;
        while self.read_bit()? == 0 {
            zeros += 1;
            if zeros > 31 {
                return None;
            }
        }
        if zeros == 0 {
            return Some(0);
        }
        let rest = self.read_bits(zeros)?;
        let v = (1u32 << zeros) - 1 + rest;
        Some(v)
    }

    fn read_se(&mut self) -> Option<i32> {
        let ue = self.read_ue()?;
        if ue & 1 == 1 {
            Some(((ue + 1) >> 1) as i32)
        } else {
            Some(-((ue >> 1) as i32))
        }
    }
}

pub(crate) fn remove_emulation_prevention(data: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(data.len());
    let mut zeros = 0usize;
    for &b in data {
        if zeros >= 2 && b == 0x03 {
            zeros = 0;
            continue;
        }
        out.push(b);
        if b == 0 {
            zeros += 1;
        } else {
            zeros = 0;
        }
    }
    out
}

#[derive(Debug, Clone, Default)]
pub(crate) struct VideoSps {
    pub width: Option<u32>,
    pub height: Option<u32>,
    pub profile: Option<String>,
    pub transfer: Option<u8>,
    pub frame_rate_milli: Option<u32>,
}

fn h264_profile_name(profile_idc: u8, constraints: u8) -> String {
    match profile_idc {
        66 => {
            if constraints & 0x40 != 0 {
                "Constrained Baseline".to_string()
            } else {
                "Baseline".to_string()
            }
        }
        77 => "Main".to_string(),
        88 => "Extended".to_string(),
        100 => "High".to_string(),
        110 => "High 10".to_string(),
        122 => "High 4:2:2".to_string(),
        244 => "High 4:4:4 Predictive".to_string(),
        44 => "CAVLC 4:4:4 Intra".to_string(),
        83 => "Scalable Baseline".to_string(),
        86 => "Scalable High".to_string(),
        118 => "Multiview High".to_string(),
        128 => "Stereo High".to_string(),
        other => format!("Profile {other}"),
    }
}

pub(crate) fn hevc_profile_name(profile_idc: u8, bit_depth: u8) -> String {
    match profile_idc {
        1 => {
            if bit_depth > 8 {
                "Main 10".to_string()
            } else {
                "Main".to_string()
            }
        }
        2 => "Main 10".to_string(),
        3 => "Main Still Picture".to_string(),
        4 => "Format Range".to_string(),
        5 => "High Throughput".to_string(),
        9 => "Screen Content Coding".to_string(),
        other => format!("Profile {other}"),
    }
}

fn skip_h264_scaling_list(br: &mut BitReader<'_>, size: usize) -> Option<()> {
    let mut last_scale = 8i32;
    let mut next_scale = 8i32;
    for _ in 0..size {
        if next_scale != 0 {
            let delta = br.read_se()?;
            next_scale = (last_scale + delta + 256) % 256;
        }
        last_scale = if next_scale == 0 {
            last_scale
        } else {
            next_scale
        };
    }
    Some(())
}

/// The VUI from its chroma location flag on, up to the timing fields.
fn h264_vui_rate(br: &mut BitReader<'_>) -> Option<u32> {
    if br.read_bit()? != 0 {
        br.read_ue()?;
        br.read_ue()?;
    }
    if br.read_bit()? == 0 {
        return None;
    }
    let units = u64::from(br.read_bits(32)?) * 2;
    let scale = u64::from(br.read_bits(32)?);
    u32::try_from((scale * 1000).checked_div(units)?).ok()
}

fn hevc_vui_rate(br: &mut BitReader<'_>) -> Option<u32> {
    if br.read_bit()? != 0 {
        br.read_ue()?;
        br.read_ue()?;
    }
    // Neutral chroma, field sequence, frame field info.
    br.skip_bits(3)?;
    if br.read_bit()? != 0 {
        for _ in 0..4 {
            br.read_ue()?;
        }
    }
    if br.read_bit()? == 0 {
        return None;
    }
    let units = u64::from(br.read_bits(32)?);
    let scale = u64::from(br.read_bits(32)?);
    u32::try_from((scale * 1000).checked_div(units)?).ok()
}

pub(crate) fn parse_h264_sps(nal: &[u8]) -> Option<VideoSps> {
    if nal.len() < 4 {
        return None;
    }
    let rbsp = remove_emulation_prevention(&nal[1..]);
    let mut br = BitReader::new(&rbsp);
    let profile_idc = br.read_bits(8)? as u8;
    let constraints = br.read_bits(8)? as u8;
    let _level = br.read_bits(8)?;
    let _sps_id = br.read_ue()?;

    let mut chroma_format_idc = 1u32;
    if matches!(
        profile_idc,
        100 | 110 | 122 | 244 | 44 | 83 | 86 | 118 | 128 | 138 | 139 | 134 | 135
    ) {
        chroma_format_idc = br.read_ue()?;
        if chroma_format_idc > 3 {
            return None;
        }
        if chroma_format_idc == 3 {
            let _ = br.read_bit()?;
        }
        let _bit_depth_luma = br.read_ue()?;
        let _bit_depth_chroma = br.read_ue()?;
        let _qpprime = br.read_bit()?;
        let seq_scaling = br.read_bit()?;
        if seq_scaling != 0 {
            // H.264 7.3.2.1.1.1: six 4x4 lists followed by two 8x8 lists.
            for i in 0..8u32 {
                let size = if i < 6 { 16 } else { 64 };
                if br.read_bit()? != 0 {
                    skip_h264_scaling_list(&mut br, size)?;
                }
            }
        }
    }
    let _log2_max_frame_num = br.read_ue()?;
    let poc_type = br.read_ue()?;
    if poc_type == 0 {
        let _ = br.read_ue()?;
    } else if poc_type == 1 {
        let _ = br.read_bit()?;
        let _ = br.read_se()?;
        let _ = br.read_se()?;
        let n = br.read_ue()?;
        if n > 255 {
            return None;
        }
        for _ in 0..n {
            let _ = br.read_se()?;
        }
    } else if poc_type > 2 {
        return None;
    }
    let _max_ref = br.read_ue()?;
    let _gaps = br.read_bit()?;
    let width_mbs = br.read_ue()?.checked_add(1)?;
    let height_map_units = br.read_ue()?.checked_add(1)?;
    let frame_mbs_only = br.read_bit()?;
    if frame_mbs_only == 0 {
        let _ = br.read_bit()?;
    }
    let _direct8x8 = br.read_bit()?;
    let crop_flag = br.read_bit()?;
    let mut crop_left = 0u32;
    let mut crop_right = 0u32;
    let mut crop_top = 0u32;
    let mut crop_bottom = 0u32;
    if crop_flag != 0 {
        crop_left = br.read_ue()?;
        crop_right = br.read_ue()?;
        crop_top = br.read_ue()?;
        crop_bottom = br.read_ue()?;
    }
    let (sub_w, sub_h) = match chroma_format_idc {
        0 => (1u32, 1u32),
        1 => (2, 2),
        2 => (2, 1),
        3 => (1, 1),
        _ => (1, 1),
    };
    let width_px = width_mbs.checked_mul(16)?;
    let height_px = height_map_units
        .checked_mul(16)?
        .checked_mul(2u32.checked_sub(frame_mbs_only)?)?;
    let crop_unit_x = sub_w;
    let crop_unit_y = sub_h.checked_mul(2u32.checked_sub(frame_mbs_only)?)?;
    let width = width_px.checked_sub(
        crop_left
            .checked_add(crop_right)?
            .checked_mul(crop_unit_x)?,
    )?;
    let height = height_px.checked_sub(
        crop_top
            .checked_add(crop_bottom)?
            .checked_mul(crop_unit_y)?,
    )?;
    let mut transfer = None;
    let vui = br.read_bit()?;
    if vui != 0 {
        let aspect = br.read_bit()?;
        if aspect != 0 {
            let idc = br.read_bits(8)?;
            if idc == 255 {
                let _ = br.read_bits(16)?;
                let _ = br.read_bits(16)?;
            }
        }
        let overscan = br.read_bit()?;
        if overscan != 0 {
            let _ = br.read_bit()?;
        }
        let video_signal = br.read_bit()?;
        if video_signal != 0 {
            let _video_format = br.read_bits(3)?;
            let _full_range = br.read_bit()?;
            let colour_desc = br.read_bit()?;
            if colour_desc != 0 {
                let _primaries = br.read_bits(8)?;
                transfer = br.read_bits(8).map(|v| v as u8);
            }
        }
    }
    // Two ticks make one frame in H.264.
    let frame_rate_milli = (vui != 0).then(|| h264_vui_rate(&mut br)).flatten();
    Some(VideoSps {
        width: Some(width),
        height: Some(height),
        profile: Some(h264_profile_name(profile_idc, constraints)),
        transfer,
        frame_rate_milli,
    })
}

fn skip_hevc_profile_tier_level(br: &mut BitReader<'_>, max_sub_layers_minus1: u8) -> Option<u8> {
    let _profile_space = br.read_bits(2)?;
    let _tier = br.read_bit()?;
    let profile_idc = br.read_bits(5)? as u8;
    let _compat = br.read_bits(32)?;
    let _ = br.read_bits(32)?;
    let _ = br.read_bits(16)?;
    let _level = br.read_bits(8)?;
    if max_sub_layers_minus1 > 0 {
        let mut profile_present = [false; 7];
        let mut level_present = [false; 7];
        for i in 0..max_sub_layers_minus1 as usize {
            profile_present[i] = br.read_bit()? != 0;
            level_present[i] = br.read_bit()? != 0;
        }
        if max_sub_layers_minus1 < 8 {
            for _ in max_sub_layers_minus1..8 {
                let _ = br.read_bits(2)?;
            }
        }
        for i in 0..max_sub_layers_minus1 as usize {
            if profile_present[i] {
                let _ = br.read_bits(2)?;
                let _ = br.read_bit()?;
                let _ = br.read_bits(5)?;
                let _ = br.read_bits(32)?;
                let _ = br.read_bits(32)?;
                let _ = br.read_bits(16)?;
            }
            if level_present[i] {
                let _ = br.read_bits(8)?;
            }
        }
    }
    Some(profile_idc)
}

fn skip_hevc_scaling_list_data(br: &mut BitReader<'_>) -> Option<()> {
    for size_id in 0..4u32 {
        let matrix_count = if size_id == 3 { 2 } else { 6 };
        for _ in 0..matrix_count {
            let pred_mode = br.read_bit()?;
            if pred_mode == 0 {
                let _ = br.read_ue()?;
            } else {
                let coef_num = 64u32.min(1u32 << (4 + (size_id << 1)));
                if size_id > 1 {
                    let _ = br.read_se()?;
                }
                for _ in 0..coef_num {
                    let _ = br.read_se()?;
                }
            }
        }
    }
    Some(())
}

fn skip_short_term_ref_pic_sets(br: &mut BitReader<'_>) -> Option<()> {
    let num_sets = br.read_ue()?;
    if num_sets > 64 {
        return None;
    }
    let mut num_delta_pocs: Vec<usize> = Vec::with_capacity(num_sets as usize);
    for i in 0..num_sets as usize {
        let inter = if i == 0 { false } else { br.read_bit()? != 0 };
        if inter {
            let prev = num_delta_pocs.get(i.wrapping_sub(1)).copied().unwrap_or(0);
            if prev > 64 {
                return None;
            }
            let _delta_rps_sign = br.read_bit()?;
            let abs_delta = br.read_ue()?;
            if abs_delta > 32767 {
                return None;
            }
            let mut count = 0usize;
            for _ in 0..=prev {
                let used = br.read_bit()? != 0;
                let use_delta = if !used { br.read_bit()? != 0 } else { true };
                if use_delta {
                    count = count.saturating_add(1);
                }
            }
            num_delta_pocs.push(count.min(64));
        } else {
            let neg = br.read_ue()?;
            let pos = br.read_ue()?;
            if neg > 64 || pos > 64 {
                return None;
            }
            for _ in 0..neg {
                let _ = br.read_ue()?;
                let _ = br.read_bit()?;
            }
            for _ in 0..pos {
                let _ = br.read_ue()?;
                let _ = br.read_bit()?;
            }
            num_delta_pocs.push((neg + pos) as usize);
        }
    }
    Some(())
}

pub(crate) fn parse_hevc_sps(nal: &[u8]) -> Option<VideoSps> {
    if nal.len() < 4 {
        return None;
    }
    let rbsp = remove_emulation_prevention(&nal[2..]);
    let mut br = BitReader::new(&rbsp);
    let _vps_id = br.read_bits(4)?;
    let max_sub_layers_minus1 = br.read_bits(3)? as u8;
    if max_sub_layers_minus1 > 6 {
        return None;
    }
    let _temporal_nesting = br.read_bit()?;
    let general_profile_idc = skip_hevc_profile_tier_level(&mut br, max_sub_layers_minus1)?;
    let _sps_id = br.read_ue()?;
    let chroma_format_idc = br.read_ue()?;
    if chroma_format_idc > 3 {
        return None;
    }
    if chroma_format_idc == 3 {
        let _separate = br.read_bit()?;
    }
    let pic_width = br.read_ue()?;
    let pic_height = br.read_ue()?;
    let conf_win = br.read_bit()?;
    let mut crop_l = 0u32;
    let mut crop_r = 0u32;
    let mut crop_t = 0u32;
    let mut crop_b = 0u32;
    if conf_win != 0 {
        crop_l = br.read_ue()?;
        crop_r = br.read_ue()?;
        crop_t = br.read_ue()?;
        crop_b = br.read_ue()?;
    }
    let bit_depth_luma_minus8 = br.read_ue()?;
    let _bit_depth_chroma_minus8 = br.read_ue()?;
    let _log2_max_poc = br.read_ue()?;
    let ordering_info = br.read_bit()?;
    let start = if ordering_info != 0 {
        0usize
    } else {
        max_sub_layers_minus1 as usize
    };
    for _ in start..=max_sub_layers_minus1 as usize {
        let _ = br.read_ue()?;
        let _ = br.read_ue()?;
        let _ = br.read_ue()?;
    }
    let _ = br.read_ue()?;
    let _ = br.read_ue()?;
    let _ = br.read_ue()?;
    let _ = br.read_ue()?;
    let _ = br.read_ue()?;
    let _ = br.read_ue()?;
    let scaling_list_enabled = br.read_bit()?;
    if scaling_list_enabled != 0 {
        let present = br.read_bit()?;
        if present != 0 {
            skip_hevc_scaling_list_data(&mut br)?;
        }
    }
    let _amp = br.read_bit()?;
    let _sao = br.read_bit()?;
    let pcm_enabled = br.read_bit()?;
    if pcm_enabled != 0 {
        let _ = br.read_bits(4)?;
        let _ = br.read_bits(4)?;
        let _ = br.read_ue()?;
        let _ = br.read_ue()?;
        let _ = br.read_bit()?;
    }
    skip_short_term_ref_pic_sets(&mut br)?;
    let long_term = br.read_bit()?;
    if long_term != 0 {
        let n = br.read_ue()?;
        if n > 32 {
            return None;
        }
        let poc_bits = br.read_ue()? + 4;
        if poc_bits > 16 {
            return None;
        }
        for _ in 0..n {
            let _ = br.read_bits(poc_bits)?;
            let _ = br.read_bit()?;
        }
    }
    let _temporal_mvp = br.read_bit()?;
    let _strong_smoothing = br.read_bit()?;
    let vui_present = br.read_bit()?;
    let mut transfer = None;
    if vui_present != 0 {
        let aspect = br.read_bit()?;
        if aspect != 0 {
            let idc = br.read_bits(8)?;
            if idc == 255 {
                let _ = br.read_bits(16)?;
                let _ = br.read_bits(16)?;
            }
        }
        let overscan = br.read_bit()?;
        if overscan != 0 {
            let _ = br.read_bit()?;
        }
        let video_signal = br.read_bit()?;
        if video_signal != 0 {
            let _video_format = br.read_bits(3)?;
            let _full_range = br.read_bit()?;
            let colour_desc = br.read_bit()?;
            if colour_desc != 0 {
                let _primaries = br.read_bits(8)?;
                transfer = br.read_bits(8).map(|v| v as u8);
            }
        }
    }
    let sub_w = match chroma_format_idc {
        1 | 2 => 2u32,
        _ => 1u32,
    };
    let sub_h = match chroma_format_idc {
        1 => 2u32,
        _ => 1u32,
    };
    let width = pic_width.checked_sub(crop_l.checked_add(crop_r)?.checked_mul(sub_w)?)?;
    let height = pic_height.checked_sub(crop_t.checked_add(crop_b)?.checked_mul(sub_h)?)?;
    let bit_depth = bit_depth_luma_minus8.saturating_add(8) as u8;
    Some(VideoSps {
        width: Some(width),
        height: Some(height),
        profile: Some(hevc_profile_name(general_profile_idc, bit_depth)),
        transfer,
        frame_rate_milli: (vui_present != 0).then(|| hevc_vui_rate(&mut br)).flatten(),
    })
}

pub(crate) fn parse_avcc(data: &[u8]) -> Option<VideoSps> {
    if data.len() < 7 {
        return None;
    }
    let profile_idc = data[1];
    let constraints = data[2];
    let mut profile = Some(h264_profile_name(profile_idc, constraints));
    let count = (data[5] & 0x1f) as usize;
    let mut pos = 6usize;
    for _ in 0..count.min(8) {
        if pos + 2 > data.len() {
            break;
        }
        let len = u16::from_be_bytes([data[pos], data[pos + 1]]) as usize;
        pos += 2;
        if len == 0 || pos.checked_add(len)? > data.len() {
            break;
        }
        if let Some(sps) = parse_h264_sps(&data[pos..pos + len]) {
            if let Some(p) = sps.profile {
                profile = Some(p);
            }
            return Some(VideoSps { profile, ..sps });
        }
        pos += len;
    }
    Some(VideoSps {
        profile,
        ..Default::default()
    })
}

pub(crate) fn parse_hvcc(data: &[u8]) -> Option<VideoSps> {
    if data.len() < 23 {
        return None;
    }
    let profile_idc = data[1] & 0x1f;
    let bit_depth = (data[17] & 0x07) + 8;
    let mut profile = Some(hevc_profile_name(profile_idc, bit_depth));
    let num_arrays = data[22] as usize;
    let mut pos = 23usize;
    for _ in 0..num_arrays.min(64) {
        if pos + 3 > data.len() {
            break;
        }
        let nal_type = data[pos] & 0x3f;
        let num_nalus = u16::from_be_bytes([data[pos + 1], data[pos + 2]]) as usize;
        pos += 3;
        for _ in 0..num_nalus.min(64) {
            if pos + 2 > data.len() {
                break;
            }
            let len = u16::from_be_bytes([data[pos], data[pos + 1]]) as usize;
            pos += 2;
            if len == 0 || pos.checked_add(len)? > data.len() {
                break;
            }
            if nal_type == 33 {
                if let Some(sps) = parse_hevc_sps(&data[pos..pos + len]) {
                    if let Some(p) = sps.profile {
                        profile = Some(p);
                    }
                    return Some(VideoSps { profile, ..sps });
                }
            }
            pos += len;
        }
    }
    Some(VideoSps {
        profile,
        ..Default::default()
    })
}

/// Find NAL units in an Annex B byte stream.
pub(crate) fn annexb_nals(data: &[u8]) -> Vec<&[u8]> {
    let mut out = Vec::new();
    let mut starts: Vec<(usize, usize)> = Vec::new();
    let mut i = 0usize;
    while i + 3 <= data.len() {
        if data[i] == 0 && data[i + 1] == 0 {
            if data[i + 2] == 1 {
                starts.push((i, i + 3));
                i += 3;
                continue;
            }
            if i + 4 <= data.len() && data[i + 2] == 0 && data[i + 3] == 1 {
                starts.push((i, i + 4));
                i += 4;
                continue;
            }
        }
        i += 1;
    }
    for idx in 0..starts.len() {
        let start = starts[idx].1;
        let end = if idx + 1 < starts.len() {
            starts[idx + 1].0
        } else {
            data.len()
        };
        if start < end {
            out.push(&data[start..end]);
        }
    }
    out
}

pub(crate) fn length_prefixed_nals(data: &[u8], length_size: usize) -> Vec<&[u8]> {
    let mut out = Vec::new();
    if !(1..=4).contains(&length_size) {
        return annexb_nals(data);
    }
    let mut pos = 0usize;
    let mut guard = 0usize;
    while pos + length_size <= data.len() && guard < 4096 {
        guard += 1;
        let mut len = 0usize;
        for b in &data[pos..pos + length_size] {
            len = (len << 8) | *b as usize;
        }
        pos += length_size;
        if len == 0 {
            break;
        }
        let Some(end) = pos.checked_add(len) else {
            break;
        };
        if end > data.len() {
            break;
        }
        out.push(&data[pos..end]);
        pos = end;
    }
    out
}

pub(crate) fn spi_h264_sps_from_nals(nals: &[&[u8]]) -> Option<VideoSps> {
    for nal in nals {
        if nal.is_empty() {
            continue;
        }
        if nal[0] & 0x1f == 7 {
            if let Some(sps) = parse_h264_sps(nal) {
                return Some(sps);
            }
        }
    }
    None
}

#[derive(Debug, Default)]
pub(crate) struct HevcFrameInfo {
    pub sps: Option<VideoSps>,
    pub dv_nal62: bool,
    pub hdr10plus: bool,
}

fn t35_is_hdr10plus(payload: &[u8]) -> bool {
    // HDR10+ user data registered ITU-T T.35: country 0xB5, provider 0x003C,
    // provider oriented code 0x0001 (SMPTE ST 2094-40 signalling).
    payload.len() >= 5
        && payload[0] == 0xB5
        && payload[1] == 0x00
        && payload[2] == 0x3C
        && payload[3] == 0x00
        && payload[4] == 0x01
}

fn sei_has_hdr10plus(nal: &[u8]) -> bool {
    if nal.len() < 4 {
        return false;
    }
    let rbsp = remove_emulation_prevention(&nal[2..]);
    let mut pos = 0usize;
    let mut guard = 0usize;
    while pos < rbsp.len() && guard < 1024 {
        guard += 1;
        let mut payload_type = 0usize;
        while pos < rbsp.len() && rbsp[pos] == 0xFF {
            payload_type += 255;
            pos += 1;
        }
        if pos >= rbsp.len() {
            break;
        }
        payload_type += rbsp[pos] as usize;
        pos += 1;
        let mut payload_size = 0usize;
        while pos < rbsp.len() && rbsp[pos] == 0xFF {
            payload_size += 255;
            pos += 1;
        }
        if pos >= rbsp.len() {
            break;
        }
        payload_size += rbsp[pos] as usize;
        pos += 1;
        if payload_size > rbsp.len().saturating_sub(pos) {
            break;
        }
        if payload_type == 4 && t35_is_hdr10plus(&rbsp[pos..pos + payload_size]) {
            return true;
        }
        if payload_type == 0 && payload_size == 0 {
            // More data in the RBSP; trailing zero bytes end the SEI.
            let rest = &rbsp[pos..];
            if rest.iter().all(|&b| b == 0x80 || b == 0) {
                break;
            }
        }
        pos += payload_size;
    }
    false
}

pub(crate) fn inspect_hevc_nals(nals: &[&[u8]]) -> HevcFrameInfo {
    let mut info = HevcFrameInfo::default();
    for nal in nals {
        if nal.len() < 2 {
            continue;
        }
        let nal_type = (nal[0] >> 1) & 0x3f;
        match nal_type {
            33 => {
                if info.sps.is_none() {
                    info.sps = parse_hevc_sps(nal);
                }
            }
            62 => info.dv_nal62 = true,
            39 | 40 => {
                info.hdr10plus |= sei_has_hdr10plus(nal);
            }
            _ => {}
        }
    }
    info
}

pub(crate) fn inspect_h264_nals(nals: &[&[u8]]) -> Option<VideoSps> {
    spi_h264_sps_from_nals(nals)
}
