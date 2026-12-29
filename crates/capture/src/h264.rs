/// Integer BT.601 BGRA -> NV12 conversion (even dimensions required).
pub fn bgra_to_nv12(bgra: &[u8], w: u32, h: u32, out: &mut Vec<u8>) {
    let w = (w & !1) as usize;
    let h = (h & !1) as usize;
    if w == 0 || h == 0 || bgra.len() < w * h * 4 {
        out.clear();
        return;
    }
    let y_len = w * h;
    let uv_len = y_len / 2;
    out.resize(y_len + uv_len, 0);
    let (y_plane, uv_plane) = out.split_at_mut(y_len);

    for row in 0..h {
        let src_row = &bgra[row * w * 4..(row + 1) * w * 4];
        let y_row = &mut y_plane[row * w..(row + 1) * w];
        for col in 0..w {
            let p = col * 4;
            let b = src_row[p] as i32;
            let g = src_row[p + 1] as i32;
            let r = src_row[p + 2] as i32;
            let y = ((66 * r + 129 * g + 25 * b + 128) >> 8) + 16;
            y_row[col] = y.clamp(16, 235) as u8;
        }
    }

    for row2 in 0..(h / 2) {
        let r0 = &bgra[(row2 * 2) * w * 4..(row2 * 2 + 1) * w * 4];
        let r1 = &bgra[(row2 * 2 + 1) * w * 4..(row2 * 2 + 2) * w * 4];
        let uv_row = &mut uv_plane[row2 * w..(row2 + 1) * w];
        for col2 in 0..(w / 2) {
            let p0 = col2 * 8;
            let b = (r0[p0] as i32 + r0[p0 + 4] as i32 + r1[p0] as i32 + r1[p0 + 4] as i32 + 2) >> 2;
            let g = (r0[p0 + 1] as i32
                + r0[p0 + 5] as i32
                + r1[p0 + 1] as i32
                + r1[p0 + 5] as i32
                + 2)
                >> 2;
            let r = (r0[p0 + 2] as i32
                + r0[p0 + 6] as i32
                + r1[p0 + 2] as i32
                + r1[p0 + 6] as i32
                + 2)
                >> 2;
            let u = ((-38 * r - 74 * g + 112 * b + 128) >> 8) + 128;
            let v = ((112 * r - 94 * g - 18 * b + 128) >> 8) + 128;
            uv_row[col2 * 2] = u.clamp(16, 240) as u8;
            uv_row[col2 * 2 + 1] = v.clamp(16, 240) as u8;
        }
    }
}

/// Integer BT.601 NV12 -> BGRA conversion (chroma plane right after `h` luma rows).
pub fn nv12_to_bgra(
    nv12: &[u8],
    w: u32,
    h: u32,
    stride_y: usize,
    stride_uv: usize,
    out: &mut Vec<u8>,
) {
    nv12_to_bgra_at(nv12, w, h, stride_y, stride_uv, stride_y * h as usize, out)
}

/// Where the chroma plane starts in a decoder's NV12 surface. Decoders pad the luma plane to
/// whole 16-row macroblocks (1080 -> 1088), so the chroma plane is *not* right after the
/// visible rows: reading it there shifts the colour 8 rows and smears it under every edge.
/// The surface height comes from the buffer size (`stride * rows * 3 / 2`).
pub fn nv12_uv_offset(len: usize, stride: usize, visible_h: u32) -> usize {
    let visible_h = visible_h as usize;
    if stride == 0 {
        return 0;
    }
    let rows = len * 2 / (3 * stride);
    let rows = if rows >= visible_h && rows <= visible_h + 64 { rows & !1 } else { visible_h };
    stride * rows
}

/// Integer BT.601 NV12 -> BGRA conversion with an explicit chroma plane offset.
pub fn nv12_to_bgra_at(
    nv12: &[u8],
    w: u32,
    h: u32,
    stride_y: usize,
    stride_uv: usize,
    uv_base: usize,
    out: &mut Vec<u8>,
) {
    let w = w as usize;
    let h = h as usize;
    if w == 0
        || h == 0
        || uv_base < stride_y * h
        || nv12.len() < uv_base + stride_uv * (h / 2).saturating_sub(1) + w
    {
        out.clear();
        return;
    }
    out.resize(w * h * 4, 255);
    for row in 0..h {
        let y_row = &nv12[row * stride_y..row * stride_y + w];
        let uv_row = &nv12[uv_base + (row / 2) * stride_uv..uv_base + (row / 2) * stride_uv + w];
        let dst = &mut out[row * w * 4..(row + 1) * w * 4];
        for col in 0..w {
            let y = (y_row[col] as i32 - 16).max(0);
            let uv_idx = col & !1;
            let d = uv_row[uv_idx] as i32 - 128;
            let e = uv_row[uv_idx + 1] as i32 - 128;
            let c298 = 298 * y;
            let r = (c298 + 409 * e + 128) >> 8;
            let g = (c298 - 100 * d - 208 * e + 128) >> 8;
            let b = (c298 + 516 * d + 128) >> 8;
            let p = col * 4;
            dst[p] = b.clamp(0, 255) as u8;
            dst[p + 1] = g.clamp(0, 255) as u8;
            dst[p + 2] = r.clamp(0, 255) as u8;
            dst[p + 3] = 255;
        }
    }
}

/// Integer BT.601 BGRA -> planar YUV420p conversion (even dimensions required).
pub fn bgra_to_yuv420p(
    bgra: &[u8],
    w: u32,
    h: u32,
    y_out: &mut Vec<u8>,
    u_out: &mut Vec<u8>,
    v_out: &mut Vec<u8>,
) {
    let w = (w & !1) as usize;
    let h = (h & !1) as usize;
    if w == 0 || h == 0 || bgra.len() < w * h * 4 {
        y_out.clear();
        u_out.clear();
        v_out.clear();
        return;
    }
    let y_len = w * h;
    let uv_len = y_len / 4;
    y_out.resize(y_len, 0);
    u_out.resize(uv_len, 0);
    v_out.resize(uv_len, 0);

    for row in 0..h {
        let src_row = &bgra[row * w * 4..(row + 1) * w * 4];
        let y_row = &mut y_out[row * w..(row + 1) * w];
        for col in 0..w {
            let p = col * 4;
            let b = src_row[p] as i32;
            let g = src_row[p + 1] as i32;
            let r = src_row[p + 2] as i32;
            let y = ((66 * r + 129 * g + 25 * b + 128) >> 8) + 16;
            y_row[col] = y.clamp(16, 235) as u8;
        }
    }

    let cw = w / 2;
    for row2 in 0..(h / 2) {
        let r0 = &bgra[(row2 * 2) * w * 4..(row2 * 2 + 1) * w * 4];
        let r1 = &bgra[(row2 * 2 + 1) * w * 4..(row2 * 2 + 2) * w * 4];
        let u_row = &mut u_out[row2 * cw..(row2 + 1) * cw];
        let v_row = &mut v_out[row2 * cw..(row2 + 1) * cw];
        for col2 in 0..cw {
            let p0 = col2 * 8;
            let b = (r0[p0] as i32 + r0[p0 + 4] as i32 + r1[p0] as i32 + r1[p0 + 4] as i32 + 2) >> 2;
            let g = (r0[p0 + 1] as i32 + r0[p0 + 5] as i32 + r1[p0 + 1] as i32 + r1[p0 + 5] as i32 + 2) >> 2;
            let r = (r0[p0 + 2] as i32 + r0[p0 + 6] as i32 + r1[p0 + 2] as i32 + r1[p0 + 6] as i32 + 2) >> 2;
            let u = ((-38 * r - 74 * g + 112 * b + 128) >> 8) + 128;
            let v = ((112 * r - 94 * g - 18 * b + 128) >> 8) + 128;
            u_row[col2] = u.clamp(16, 240) as u8;
            v_row[col2] = v.clamp(16, 240) as u8;
        }
    }
}

/// Integer BT.601 planar YUV420p -> BGRA conversion.
pub fn yuv420p_to_bgra(
    y_plane: &[u8],
    u_plane: &[u8],
    v_plane: &[u8],
    w: usize,
    h: usize,
    sy: usize,
    su: usize,
    sv: usize,
    out: &mut Vec<u8>,
) {
    if w == 0 || h == 0 {
        out.clear();
        return;
    }
    out.resize(w * h * 4, 255);
    for row in 0..h {
        let y_row = &y_plane[row * sy..row * sy + w];
        let u_row = &u_plane[(row / 2) * su..(row / 2) * su + (w / 2)];
        let v_row = &v_plane[(row / 2) * sv..(row / 2) * sv + (w / 2)];
        let dst = &mut out[row * w * 4..(row + 1) * w * 4];
        for col in 0..w {
            let y = (y_row[col] as i32 - 16).max(0);
            let d = u_row[col / 2] as i32 - 128;
            let e = v_row[col / 2] as i32 - 128;
            let c298 = 298 * y;
            let r = (c298 + 409 * e + 128) >> 8;
            let g = (c298 - 100 * d - 208 * e + 128) >> 8;
            let b = (c298 + 516 * d + 128) >> 8;
            let p = col * 4;
            dst[p] = b.clamp(0, 255) as u8;
            dst[p + 1] = g.clamp(0, 255) as u8;
            dst[p + 2] = r.clamp(0, 255) as u8;
            dst[p + 3] = 255;
        }
    }
}

#[cfg(windows)]
mod win_mf {
    use super::*;
    use std::sync::Once;
    use std::time::{Duration, Instant};
    use windows::core::{Interface, GUID, VARIANT};
    use windows::Win32::Media::MediaFoundation::{
        eAVEncH264VProfile_High, ICodecAPI, IMFActivate, IMFMediaEventGenerator, IMFSample,
        IMFTransform, MFCreateMediaType, MFCreateMemoryBuffer, MFCreateSample, MFMediaType_Video, MFStartup, MFTEnumEx, MFVideoFormat_H264, MFVideoFormat_NV12,
        MFVideoInterlace_Progressive, CODECAPI_AVEncCommonMeanBitRate,
        CODECAPI_AVEncCommonRateControlMode, CODECAPI_AVEncMPVDefaultBPictureCount,
        CODECAPI_AVEncCommonBufferSize, METransformHaveOutput, MF_EVENT_FLAG_NO_WAIT,
        MF_E_NO_EVENTS_AVAILABLE,
        CODECAPI_AVEncMPVGOPSize, CODECAPI_AVEncVideoForceKeyFrame, CODECAPI_AVLowLatencyMode,
        METransformNeedInput, MFT_CATEGORY_VIDEO_DECODER, MFT_CATEGORY_VIDEO_ENCODER,
        MFT_ENUM_FLAG_ASYNCMFT, MFT_ENUM_FLAG_HARDWARE, MFT_ENUM_FLAG_LOCALMFT,
        MFT_ENUM_FLAG_SORTANDFILTER, MFT_ENUM_FLAG_SYNCMFT, MFT_FRIENDLY_NAME_Attribute,
        MFT_MESSAGE_NOTIFY_BEGIN_STREAMING, MFT_MESSAGE_NOTIFY_START_OF_STREAM,
        MFT_OUTPUT_DATA_BUFFER, MFT_OUTPUT_STREAM_CAN_PROVIDE_SAMPLES,
        MFT_OUTPUT_STREAM_PROVIDES_SAMPLES, MFT_REGISTER_TYPE_INFO, MF_E_TRANSFORM_NEED_MORE_INPUT,
        MF_E_TRANSFORM_STREAM_CHANGE, MF_LOW_LATENCY, MF_MT_AVG_BITRATE, MF_MT_DEFAULT_STRIDE,
        MF_MT_FRAME_RATE, MF_MT_FRAME_SIZE, MF_MT_INTERLACE_MODE, MF_MT_MAJOR_TYPE,
        MF_MT_MPEG2_PROFILE, MF_MT_SUBTYPE, MF_TRANSFORM_ASYNC, MF_TRANSFORM_ASYNC_UNLOCK,
        MF_VERSION, MFSTARTUP_NOSOCKET,
    };
    use windows::Win32::System::Com::{CoInitializeEx, CoTaskMemFree, COINIT_MULTITHREADED};

    static MF_ONCE: Once = Once::new();

    fn ensure_mf() {
        MF_ONCE.call_once(|| unsafe {
            let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
            let _ = MFStartup(MF_VERSION, MFSTARTUP_NOSOCKET);
        });
    }

    #[inline]
    fn pack_u32_pair(hi: u32, lo: u32) -> u64 {
        ((hi as u64) << 32) | (lo as u64)
    }

    #[inline]
    fn unpack_u32_pair(v: u64) -> (u32, u32) {
        ((v >> 32) as u32, (v & 0xFFFF_FFFF) as u32)
    }

    unsafe fn friendly_name(act: &IMFActivate) -> String {
        let mut pw = windows::core::PWSTR::null();
        let mut cch = 0u32;
        if act
            .GetAllocatedString(&MFT_FRIENDLY_NAME_Attribute, &mut pw, &mut cch)
            .is_ok()
            && !pw.is_null()
        {
            let s = pw.to_string().unwrap_or_default();
            CoTaskMemFree(Some(pw.0 as *const _));
            if !s.is_empty() {
                return s;
            }
        }
        "H.264 MFT".into()
    }

    unsafe fn enum_mfts(
        category: GUID,
        flags: windows::Win32::Media::MediaFoundation::MFT_ENUM_FLAG,
        input: Option<MFT_REGISTER_TYPE_INFO>,
        output: Option<MFT_REGISTER_TYPE_INFO>,
    ) -> Vec<Option<IMFActivate>> {
        let mut ptr = std::ptr::null_mut();
        let mut count = 0u32;
        if MFTEnumEx(
            category,
            flags,
            input.as_ref().map(|x| x as *const _),
            output.as_ref().map(|x| x as *const _),
            &mut ptr,
            &mut count,
        )
        .is_err()
            || ptr.is_null()
        {
            return Vec::new();
        }
        let slice = std::slice::from_raw_parts_mut(ptr, count as usize);
        let mut out = Vec::with_capacity(count as usize);
        for slot in slice.iter_mut() {
            out.push(slot.take());
        }
        CoTaskMemFree(Some(ptr as *const _));
        out
    }

    unsafe fn try_unlock_async(mft: &IMFTransform) -> Option<IMFMediaEventGenerator> {
        let Ok(attrs) = mft.GetAttributes() else {
            return None;
        };
        let is_async = attrs.GetUINT32(&MF_TRANSFORM_ASYNC).unwrap_or(0) != 0;
        if is_async {
            let _ = attrs.SetUINT32(&MF_TRANSFORM_ASYNC_UNLOCK, 1);
            mft.cast::<IMFMediaEventGenerator>().ok()
        } else {
            None
        }
    }

    pub struct MfH264Encoder {
        mft: IMFTransform,
        ev_gen: Option<IMFMediaEventGenerator>,
        codec_api: Option<ICodecAPI>,
        width: u32,
        height: u32,
        fps: u32,
        frame_idx: u64,
        nv12_buf: Vec<u8>,
        out_provides_samples: bool,
        /// Tamaño de búfer que pide el codificador para un cuadro comprimido.
        out_size: u32,
        /// Async (hardware) MFTs only accept input after a METransformNeedInput event.
        pending_inputs: u32,
        bitrate: u32,
        started: Instant,
        last_ts: i64,
        pub codec_name: String,
        pub is_hardware: bool,
    }

    // COM is initialized with COINIT_MULTITHREADED; exclusive &mut self ownership is Send-safe.
    unsafe impl Send for MfH264Encoder {}

    /// VBV buffer of ~1.5 frames: keeps every frame close to the average size so a single frame
    /// never takes several RTTs to drain (the main source of "rubber band" latency).
    fn low_latency_vbv(bitrate_bps: u32, fps: u32) -> u32 {
        ((bitrate_bps as u64 * 3 / 2) / fps.max(1) as u64).clamp(64_000, 8_000_000) as u32
    }

    unsafe fn configure_low_latency(capi: &ICodecAPI, bitrate_bps: u32, fps: u32) {
        let v_true = VARIANT::from(true);
        let _ = capi.SetValue(&CODECAPI_AVLowLatencyMode, &v_true);
        // eAVEncCommonRateControlMode_CBR = 0. Hardware encoders honour CBR +
        // a small VBV best in low-latency mode (2 was UnconstrainedVBR).
        let v_rc = VARIANT::from(0u32);
        let _ = capi.SetValue(&CODECAPI_AVEncCommonRateControlMode, &v_rc);
        let v_br = VARIANT::from(bitrate_bps);
        let _ = capi.SetValue(&CODECAPI_AVEncCommonMeanBitRate, &v_br);
        let v_vbv = VARIANT::from(low_latency_vbv(bitrate_bps, fps));
        let _ = capi.SetValue(&CODECAPI_AVEncCommonBufferSize, &v_vbv);
        // Long GOP: IDR frames are big and slow; the viewer asks for one when it
        // detects a lost frame, so periodic keyframes are only a safety net.
        let v_gop = VARIANT::from(fps.max(1) * 10);
        let _ = capi.SetValue(&CODECAPI_AVEncMPVGOPSize, &v_gop);
        let v_b = VARIANT::from(0u32);
        let _ = capi.SetValue(&CODECAPI_AVEncMPVDefaultBPictureCount, &v_b);
    }

    impl MfH264Encoder {
        pub fn try_new(width: u32, height: u32, fps: u32, bitrate_bps: u32) -> Option<Self> {
            Self::try_new_with(width, height, fps, bitrate_bps, true, true)
        }

        /// `allow_hw` / `allow_sw` let the caller retry with the Microsoft software MFT when a
        /// hardware encoder was created but then failed at runtime.
        pub fn try_new_with(
            width: u32,
            height: u32,
            fps: u32,
            bitrate_bps: u32,
            allow_hw: bool,
            allow_sw: bool,
        ) -> Option<Self> {
            ensure_mf();
            // May run on a helper thread (async encoder creation): join the MTA there too.
            unsafe {
                let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
            }
            let w = width & !1;
            let h = height & !1;
            if w < 64 || h < 64 {
                return None;
            }
            let out_info = MFT_REGISTER_TYPE_INFO {
                guidMajorType: MFMediaType_Video,
                guidSubtype: MFVideoFormat_H264,
            };
            unsafe {
                let hw_acts = enum_mfts(
                    MFT_CATEGORY_VIDEO_ENCODER,
                    MFT_ENUM_FLAG_HARDWARE | MFT_ENUM_FLAG_SORTANDFILTER,
                    None,
                    Some(out_info),
                );
                let sw_acts = enum_mfts(
                    MFT_CATEGORY_VIDEO_ENCODER,
                    MFT_ENUM_FLAG_SYNCMFT
                        | MFT_ENUM_FLAG_ASYNCMFT
                        | MFT_ENUM_FLAG_LOCALMFT
                        | MFT_ENUM_FLAG_SORTANDFILTER,
                    None,
                    Some(out_info),
                );
                let hw_acts = if allow_hw { hw_acts } else { Vec::new() };
                let sw_acts = if allow_sw { sw_acts } else { Vec::new() };
                let mut candidates = Vec::new();
                for a in hw_acts {
                    if let Some(act) = a {
                        candidates.push((act, true));
                    }
                }
                for a in sw_acts {
                    if let Some(act) = a {
                        candidates.push((act, false));
                    }
                }

                for (act, is_hw) in candidates {
                    let name = friendly_name(&act);
                    let Ok(mft) = act.ActivateObject::<IMFTransform>() else {
                        continue;
                    };
                    let ev_gen = try_unlock_async(&mft);
                    let codec_api = mft.cast::<ICodecAPI>().ok();
                    // El codificador de Microsoft solo respeta la baja latencia si se le pide
                    // antes de fijar los formatos. Después contesta que sí, pero se guarda 17
                    // cuadros y los reordena.
                    if !is_hw {
                        if let Some(ref capi) = codec_api {
                            configure_low_latency(capi, bitrate_bps, fps);
                        }
                    }

                    let Ok(out_mt) = MFCreateMediaType() else {
                        continue;
                    };
                    let _ = out_mt.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video);
                    let _ = out_mt.SetGUID(&MF_MT_SUBTYPE, &MFVideoFormat_H264);
                    let _ = out_mt.SetUINT32(&MF_MT_AVG_BITRATE, bitrate_bps);
                    let _ = out_mt.SetUINT64(&MF_MT_FRAME_SIZE, pack_u32_pair(w, h));
                    let _ = out_mt.SetUINT64(&MF_MT_FRAME_RATE, pack_u32_pair(fps.max(1), 1));
                    let _ = out_mt.SetUINT32(
                        &MF_MT_INTERLACE_MODE,
                        MFVideoInterlace_Progressive.0 as u32,
                    );
                    let _ = out_mt.SetUINT32(&MF_MT_MPEG2_PROFILE, eAVEncH264VProfile_High.0 as u32);
                    if mft.SetOutputType(0, &out_mt, 0).is_err() {
                        continue;
                    }

                    let Ok(in_mt) = MFCreateMediaType() else {
                        continue;
                    };
                    let _ = in_mt.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video);
                    let _ = in_mt.SetGUID(&MF_MT_SUBTYPE, &MFVideoFormat_NV12);
                    let _ = in_mt.SetUINT64(&MF_MT_FRAME_SIZE, pack_u32_pair(w, h));
                    let _ = in_mt.SetUINT64(&MF_MT_FRAME_RATE, pack_u32_pair(fps.max(1), 1));
                    let _ = in_mt.SetUINT32(
                        &MF_MT_INTERLACE_MODE,
                        MFVideoInterlace_Progressive.0 as u32,
                    );
                    if mft.SetInputType(0, &in_mt, 0).is_err() {
                        continue;
                    }

                    if is_hw {
                        if let Some(ref capi) = codec_api {
                            configure_low_latency(capi, bitrate_bps, fps);
                        }
                    }

                    let stream_info = mft.GetOutputStreamInfo(0).unwrap_or_default();
                    let out_provides = (stream_info.dwFlags
                        & (MFT_OUTPUT_STREAM_PROVIDES_SAMPLES.0 as u32
                            | MFT_OUTPUT_STREAM_CAN_PROVIDE_SAMPLES.0 as u32))
                        != 0;

                    if mft
                        .ProcessMessage(MFT_MESSAGE_NOTIFY_BEGIN_STREAMING, 0)
                        .is_err()
                    {
                        continue;
                    }
                    let _ = mft.ProcessMessage(MFT_MESSAGE_NOTIFY_START_OF_STREAM, 0);

                    return Some(Self {
                        mft,
                        ev_gen,
                        codec_api,
                        width: w,
                        height: h,
                        fps: fps.max(1),
                        frame_idx: 0,
                        nv12_buf: Vec::new(),
                        out_provides_samples: out_provides,
                        out_size: stream_info.cbSize,
                        pending_inputs: 0,
                        bitrate: bitrate_bps,
                        started: Instant::now(),
                        last_ts: -1,
                        codec_name: if is_hw {
                            format!("HW · {name}")
                        } else {
                            name
                        },
                        is_hardware: is_hw,
                    });
                }
            }
            None
        }

        pub fn dimensions(&self) -> (u32, u32) {
            (self.width, self.height)
        }

        pub fn bitrate(&self) -> u32 {
            self.bitrate
        }

        /// Live bitrate change without recreating the encoder (no IDR, no resolution change).
        pub fn set_bitrate(&mut self, bitrate_bps: u32) {
            if bitrate_bps == self.bitrate {
                return;
            }
            self.bitrate = bitrate_bps;
            if let Some(ref capi) = self.codec_api {
                unsafe {
                    let _ = capi.SetValue(&CODECAPI_AVEncCommonMeanBitRate, &VARIANT::from(bitrate_bps));
                    let _ = capi.SetValue(
                        &CODECAPI_AVEncCommonBufferSize,
                        &VARIANT::from(low_latency_vbv(bitrate_bps, self.fps)),
                    );
                }
            }
        }

        pub fn encode_bgra(
            &mut self,
            bgra: &[u8],
            w: u32,
            h: u32,
            force_keyframe: bool,
        ) -> Result<Option<Vec<u8>>, String> {
            let ew = w & !1;
            let eh = h & !1;
            if ew != self.width || eh != self.height {
                return Err("dimension mismatch".into());
            }

            unsafe {
                let mut encoded = Vec::new();

                if self.ev_gen.is_some() {
                    // Async hardware MFT (NVENC / QuickSync / AMF): collect any finished output
                    // and wait (bounded) for the encoder to ask for input.
                    self.pump_async_events(&mut encoded, Duration::from_millis(12), true, false)?;
                    if self.pending_inputs == 0 {
                        // Encoder still busy: skip this capture rather than queueing latency.
                        return Ok(if encoded.is_empty() { None } else { Some(encoded) });
                    }
                }

                bgra_to_nv12(bgra, ew, eh, &mut self.nv12_buf);
                if self.nv12_buf.is_empty() {
                    return Ok(None);
                }

                if force_keyframe {
                    if let Some(ref capi) = self.codec_api {
                        let v = VARIANT::from(1u32);
                        let _ = capi.SetValue(&CODECAPI_AVEncVideoForceKeyFrame, &v);
                    }
                }

                let sample: IMFSample = MFCreateSample().map_err(|e| e.to_string())?;
                let buf = MFCreateMemoryBuffer(self.nv12_buf.len() as u32)
                    .map_err(|e| e.to_string())?;
                let mut ptr = std::ptr::null_mut();
                buf.Lock(&mut ptr, None, None).map_err(|e| e.to_string())?;
                std::ptr::copy_nonoverlapping(self.nv12_buf.as_ptr(), ptr, self.nv12_buf.len());
                buf.Unlock().map_err(|e| e.to_string())?;
                buf.SetCurrentLength(self.nv12_buf.len() as u32)
                    .map_err(|e| e.to_string())?;
                sample.AddBuffer(&buf).map_err(|e| e.to_string())?;

                // Wall-clock timestamps (100 ns units): frames only exist when the screen changes,
                // so a fixed 1/fps step would make CBR rate control under-spend the bitrate.
                let min_step = 10_000_000i64 / 120;
                let now_ts = self.started.elapsed().as_nanos() as i64 / 100;
                let ts = now_ts.max(self.last_ts + min_step);
                let dur = if self.last_ts < 0 {
                    10_000_000i64 / self.fps as i64
                } else {
                    (ts - self.last_ts).clamp(min_step, 10_000_000)
                };
                self.last_ts = ts;
                self.frame_idx += 1;
                let _ = sample.SetSampleTime(ts);
                let _ = sample.SetSampleDuration(dur);

                self.mft
                    .ProcessInput(0, &sample, 0)
                    .map_err(|e| e.to_string())?;

                if self.ev_gen.is_some() {
                    self.pending_inputs -= 1;
                    // Hardware encoders finish a frame in 2-8 ms; wait for it so the frame goes
                    // out now instead of one capture interval later.
                    self.pump_async_events(&mut encoded, Duration::from_millis(14), false, true)?;
                } else {
                    for _ in 0..8 {
                        match self.process_output_once()? {
                            Some(chunk) => encoded.extend_from_slice(&chunk),
                            None => break,
                        }
                    }
                }

                if encoded.is_empty() {
                    Ok(None)
                } else {
                    Ok(Some(encoded))
                }
            }
        }

        /// Collects output an async encoder finished after `encode_bgra` returned (hardware
        /// encoders often keep 1-2 frames in flight). No-op for synchronous MFTs.
        pub fn poll_output(&mut self, max_wait: Duration) -> Result<Option<Vec<u8>>, String> {
            if self.ev_gen.is_none() {
                return Ok(None);
            }
            let mut out = Vec::new();
            unsafe { self.pump_async_events(&mut out, max_wait, false, true)? };
            Ok(if out.is_empty() { None } else { Some(out) })
        }

        /// Drains the async MFT event queue. Every METransformHaveOutput yields exactly one
        /// ProcessOutput call; every METransformNeedInput grants one ProcessInput.
        /// Returns early when `stop_on_input` and input is allowed, or when `stop_on_output`
        /// and at least one new output was collected; otherwise polls until `max_wait`.
        unsafe fn pump_async_events(
            &mut self,
            out: &mut Vec<u8>,
            max_wait: Duration,
            stop_on_input: bool,
            stop_on_output: bool,
        ) -> Result<(), String> {
            let Some(eg) = self.ev_gen.clone() else {
                return Ok(());
            };
            let deadline = Instant::now() + max_wait;
            let mut got_output = false;
            loop {
                match eg.GetEvent(MF_EVENT_FLAG_NO_WAIT) {
                    Ok(ev) => {
                        let t = ev.GetType().unwrap_or(0);
                        if t == METransformNeedInput.0 as u32 {
                            self.pending_inputs = self.pending_inputs.saturating_add(1);
                        } else if t == METransformHaveOutput.0 as u32 {
                            if let Some(chunk) = self.process_output_once()? {
                                out.extend_from_slice(&chunk);
                                got_output = true;
                            }
                        }
                        continue;
                    }
                    Err(e) if e.code() == MF_E_NO_EVENTS_AVAILABLE => {}
                    Err(e) => return Err(e.to_string()),
                }
                if (stop_on_input && self.pending_inputs > 0)
                    || (stop_on_output && got_output)
                    || Instant::now() >= deadline
                {
                    return Ok(());
                }
                std::thread::sleep(Duration::from_micros(500));
            }
        }

        unsafe fn process_output_once(&mut self) -> Result<Option<Vec<u8>>, String> {
            for _ in 0..3 {
                let mut out_sample_holder: Option<IMFSample> = None;
                if !self.out_provides_samples {
                    let os = MFCreateSample().map_err(|e| e.to_string())?;
                    let ob = MFCreateMemoryBuffer((self.width * self.height).max(self.out_size).max(65536))
                        .map_err(|e| e.to_string())?;
                    let _ = os.AddBuffer(&ob);
                    out_sample_holder = Some(os);
                }
                let mut out_buf = [MFT_OUTPUT_DATA_BUFFER {
                    dwStreamID: 0,
                    pSample: std::mem::ManuallyDrop::new(out_sample_holder),
                    dwStatus: 0,
                    pEvents: std::mem::ManuallyDrop::new(None),
                }];
                let mut status = 0u32;
                let hr = self.mft.ProcessOutput(0, &mut out_buf, &mut status);
                let got_sample = std::mem::ManuallyDrop::into_inner(std::ptr::read(&out_buf[0].pSample));
                let _ = std::mem::ManuallyDrop::into_inner(std::ptr::read(&out_buf[0].pEvents));
                if let Err(err) = hr {
                    if err.code() == MF_E_TRANSFORM_NEED_MORE_INPUT {
                        return Ok(None);
                    }
                    if err.code() == MF_E_TRANSFORM_STREAM_CHANGE {
                        if let Ok(mt) = self.mft.GetOutputAvailableType(0, 0) {
                            let _ = self.mft.SetOutputType(0, &mt, 0);
                        }
                        let stream_info = self.mft.GetOutputStreamInfo(0).unwrap_or_default();
                        self.out_size = stream_info.cbSize;
                        self.out_provides_samples = (stream_info.dwFlags
                            & (MFT_OUTPUT_STREAM_PROVIDES_SAMPLES.0 as u32
                                | MFT_OUTPUT_STREAM_CAN_PROVIDE_SAMPLES.0 as u32))
                            != 0;
                        continue;
                    }
                    return Err(err.to_string());
                }
                let Some(s) = got_sample else {
                    return Ok(None);
                };
                let mut bytes = Vec::new();
                if let Ok(flat) = s.ConvertToContiguousBuffer() {
                    let mut p = std::ptr::null_mut();
                    let mut len = 0u32;
                    if flat.Lock(&mut p, None, Some(&mut len)).is_ok() {
                        if !p.is_null() && len > 0 {
                            bytes.extend_from_slice(std::slice::from_raw_parts(p, len as usize));
                        }
                        let _ = flat.Unlock();
                    }
                }
                return Ok(Some(bytes));
            }
            Ok(None)
        }
    }
    pub struct MfH264Decoder {
        mft: IMFTransform,
        width: u32,
        height: u32,
        stride: usize,
        out_provides_samples: bool,
        bgra_out: Vec<u8>,
        frame_idx: u64,
    }

    // COM is initialized with COINIT_MULTITHREADED; exclusive &mut self ownership is Send-safe.
    unsafe impl Send for MfH264Decoder {}

    impl MfH264Decoder {
        pub fn try_new() -> Option<Self> {
            ensure_mf();
            let in_info = MFT_REGISTER_TYPE_INFO {
                guidMajorType: MFMediaType_Video,
                guidSubtype: MFVideoFormat_H264,
            };
            unsafe {
                let acts = enum_mfts(
                    MFT_CATEGORY_VIDEO_DECODER,
                    MFT_ENUM_FLAG_SYNCMFT
                        | MFT_ENUM_FLAG_LOCALMFT
                        | MFT_ENUM_FLAG_SORTANDFILTER,
                    Some(in_info),
                    None,
                );
                for a in acts.into_iter().flatten() {
                    let Ok(mft) = a.ActivateObject::<IMFTransform>() else {
                        continue;
                    };
                    // Without this the Windows decoder keeps a full reorder buffer: measured
                    // ~36 frames of delay, i.e. seconds on a mostly static desktop. Both the
                    // attribute and the codec API flag are needed across decoder versions.
                    if let Ok(attrs) = mft.GetAttributes() {
                        let _ = attrs.SetUINT32(&MF_LOW_LATENCY, 1);
                    }
                    if let Ok(capi) = mft.cast::<ICodecAPI>() {
                        let _ = capi.SetValue(&CODECAPI_AVLowLatencyMode, &VARIANT::from(true));
                    }
                    let Ok(in_mt) = MFCreateMediaType() else {
                        continue;
                    };
                    let _ = in_mt.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video);
                    let _ = in_mt.SetGUID(&MF_MT_SUBTYPE, &MFVideoFormat_H264);
                    if mft.SetInputType(0, &in_mt, 0).is_err() {
                        continue;
                    }

                    let mut out_ok = false;
                    for i in 0..16u32 {
                        let Ok(cand) = mft.GetOutputAvailableType(0, i) else {
                            break;
                        };
                        if cand.GetGUID(&MF_MT_SUBTYPE).ok() == Some(MFVideoFormat_NV12) {
                            if mft.SetOutputType(0, &cand, 0).is_ok() {
                                out_ok = true;
                                break;
                            }
                        }
                    }
                    if !out_ok {
                        continue;
                    }

                    let stream_info = mft.GetOutputStreamInfo(0).unwrap_or_default();
                    let out_provides = (stream_info.dwFlags
                        & (MFT_OUTPUT_STREAM_PROVIDES_SAMPLES.0 as u32
                            | MFT_OUTPUT_STREAM_CAN_PROVIDE_SAMPLES.0 as u32))
                        != 0;
                    let _ = mft.ProcessMessage(MFT_MESSAGE_NOTIFY_BEGIN_STREAMING, 0);
                    let _ = mft.ProcessMessage(MFT_MESSAGE_NOTIFY_START_OF_STREAM, 0);

                    return Some(Self {
                        mft,
                        width: 0,
                        height: 0,
                        stride: 0,
                        out_provides_samples: out_provides,
                        bgra_out: Vec::new(),
                        frame_idx: 0,
                    });
                }
            }
            None
        }

        pub fn decode_to_bgra(
            &mut self,
            annex_b: &[u8],
            hint_w: u32,
            hint_h: u32,
        ) -> Result<Option<(u32, u32, Vec<u8>)>, String> {
            if annex_b.is_empty() {
                return Ok(None);
            }
            unsafe {
                let sample: IMFSample = MFCreateSample().map_err(|e| e.to_string())?;
                let buf = MFCreateMemoryBuffer(annex_b.len() as u32).map_err(|e| e.to_string())?;
                let mut ptr = std::ptr::null_mut();
                buf.Lock(&mut ptr, None, None).map_err(|e| e.to_string())?;
                std::ptr::copy_nonoverlapping(annex_b.as_ptr(), ptr, annex_b.len());
                buf.Unlock().map_err(|e| e.to_string())?;
                buf.SetCurrentLength(annex_b.len() as u32)
                    .map_err(|e| e.to_string())?;
                sample.AddBuffer(&buf).map_err(|e| e.to_string())?;

                let dur = 333_333i64;
                let _ = sample.SetSampleTime(self.frame_idx as i64 * dur);
                let _ = sample.SetSampleDuration(dur);
                self.frame_idx += 1;

                self.mft
                    .ProcessInput(0, &sample, 0)
                    .map_err(|e| e.to_string())?;

                let mut last_frame = None;
                for _ in 0..8 {
                    let alloc_w = self.width.max(hint_w).max(64);
                    let alloc_h = self.height.max(hint_h).max(64);
                    let mut out_sample_holder: Option<IMFSample> = None;
                    if !self.out_provides_samples {
                        let os = MFCreateSample().map_err(|e| e.to_string())?;
                        let ob = MFCreateMemoryBuffer(alloc_w * alloc_h * 2 + 4096)
                            .map_err(|e| e.to_string())?;
                        let _ = os.AddBuffer(&ob);
                        out_sample_holder = Some(os);
                    }
                    let mut out_buf = [MFT_OUTPUT_DATA_BUFFER {
                        dwStreamID: 0,
                        pSample: std::mem::ManuallyDrop::new(out_sample_holder),
                        dwStatus: 0,
                        pEvents: std::mem::ManuallyDrop::new(None),
                    }];
                    let mut status = 0u32;
                    let hr = self.mft.ProcessOutput(0, &mut out_buf, &mut status);
                    let got_sample = std::mem::ManuallyDrop::into_inner(std::ptr::read(&out_buf[0].pSample));
                    let _ = std::mem::ManuallyDrop::into_inner(std::ptr::read(&out_buf[0].pEvents));

                    if let Err(err) = hr {
                        if err.code() == MF_E_TRANSFORM_NEED_MORE_INPUT {
                            break;
                        }
                        if err.code() == MF_E_TRANSFORM_STREAM_CHANGE {
                            for i in 0..16u32 {
                                let Ok(cand) = self.mft.GetOutputAvailableType(0, i) else {
                                    break;
                                };
                                if cand.GetGUID(&MF_MT_SUBTYPE).ok() == Some(MFVideoFormat_NV12) {
                                    if self.mft.SetOutputType(0, &cand, 0).is_ok() {
                                        if let Ok(packed) = cand.GetUINT64(&MF_MT_FRAME_SIZE) {
                                            let (fw, fh) = unpack_u32_pair(packed);
                                            if fw > 0 && fh > 0 {
                                                self.width = fw;
                                                self.height = fh;
                                            }
                                        }
                                        if let Ok(st) = cand.GetUINT32(&MF_MT_DEFAULT_STRIDE) {
                                            self.stride = st as usize;
                                        }
                                        let stream_info =
                                            self.mft.GetOutputStreamInfo(0).unwrap_or_default();
                                        self.out_provides_samples = (stream_info.dwFlags
                                            & (MFT_OUTPUT_STREAM_PROVIDES_SAMPLES.0 as u32
                                                | MFT_OUTPUT_STREAM_CAN_PROVIDE_SAMPLES.0 as u32))
                                            != 0;
                                        break;
                                    }
                                }
                            }
                            continue;
                        }
                        return Err(err.to_string());
                    }

                    if let Some(s) = got_sample {
                        if self.width == 0 || self.height == 0 {
                            if let Ok(cur) = self.mft.GetOutputCurrentType(0) {
                                if let Ok(packed) = cur.GetUINT64(&MF_MT_FRAME_SIZE) {
                                    let (fw, fh) = unpack_u32_pair(packed);
                                    if fw > 0 && fh > 0 {
                                        self.width = fw;
                                        self.height = fh;
                                    }
                                }
                                if let Ok(st) = cur.GetUINT32(&MF_MT_DEFAULT_STRIDE) {
                                    self.stride = st as usize;
                                }
                            }
                        }
                        let w = self.width.max(hint_w);
                        let h = self.height.max(hint_h);
                        let stride = if self.stride >= w as usize {
                            self.stride
                        } else {
                            w as usize
                        };
                        if let Ok(flat) = s.ConvertToContiguousBuffer() {
                            let mut p = std::ptr::null_mut();
                            let mut len = 0u32;
                            if flat.Lock(&mut p, None, Some(&mut len)).is_ok() {
                                if !p.is_null() && len > 0 {
                                    let sl = std::slice::from_raw_parts(p, len as usize);
                                    let draw_w = hint_w.min(w).max(2);
                                    let draw_h = hint_h.min(h).max(2);
                                    let uv_base = nv12_uv_offset(sl.len(), stride, draw_h.max(h));
                                    nv12_to_bgra_at(sl, draw_w, draw_h, stride, stride, uv_base, &mut self.bgra_out);
                                    if !self.bgra_out.is_empty() {
                                        last_frame = Some((draw_w, draw_h, self.bgra_out.clone()));
                                    }
                                }
                                let _ = flat.Unlock();
                            }
                        }
                    } else {
                        break;
                    }
                }
                Ok(last_frame)
            }
        }
    }
}

#[cfg(target_os = "macos")]
mod win_mf {
    use std::ffi::c_void;
    use std::time::Duration;

    extern "C" {
        fn ad_mac_vt_free(p: *mut c_void);
        fn ad_mac_h264_enc_create(
            width: u32,
            height: u32,
            fps: u32,
            bitrate_bps: u32,
            allow_hw: bool,
            allow_sw: bool,
            out_is_hw: *mut bool,
        ) -> *mut c_void;
        fn ad_mac_h264_enc_set_bitrate(enc: *mut c_void, bitrate_bps: u32);
        fn ad_mac_h264_enc_encode_bgra(
            enc: *mut c_void,
            bgra: *const u8,
            w: u32,
            h: u32,
            force_keyframe: bool,
            out_data: *mut *mut u8,
            out_len: *mut usize,
        ) -> i32;
        fn ad_mac_h264_enc_destroy(enc: *mut c_void);

        fn ad_mac_h264_dec_create() -> *mut c_void;
        fn ad_mac_h264_dec_decode(
            dec: *mut c_void,
            annex_b: *const u8,
            len: usize,
            out_bgra: *mut *mut u8,
            out_w: *mut u32,
            out_h: *mut u32,
        ) -> i32;
        fn ad_mac_h264_dec_destroy(dec: *mut c_void);
    }

    pub struct MfH264Encoder {
        raw: *mut c_void,
        width: u32,
        height: u32,
        bitrate_bps: u32,
        pub codec_name: String,
        pub is_hardware: bool,
    }

    unsafe impl Send for MfH264Encoder {}

    impl MfH264Encoder {
        pub fn try_new(width: u32, height: u32, fps: u32, bitrate_bps: u32) -> Option<Self> {
            Self::try_new_with(width, height, fps, bitrate_bps, true, true)
        }

        pub fn try_new_with(
            width: u32,
            height: u32,
            fps: u32,
            bitrate_bps: u32,
            allow_hw: bool,
            allow_sw: bool,
        ) -> Option<Self> {
            let w = width & !1;
            let h = height & !1;
            if w < 2 || h < 2 {
                return None;
            }
            let mut is_hw = allow_hw;
            let raw = unsafe {
                ad_mac_h264_enc_create(w, h, fps.max(1), bitrate_bps, allow_hw, allow_sw, &mut is_hw)
            };
            if raw.is_null() {
                return None;
            }
            Some(Self {
                raw,
                width: w,
                height: h,
                bitrate_bps,
                codec_name: if is_hw {
                    "VideoToolbox H.264 (HW)".into()
                } else {
                    "VideoToolbox H.264 (SW)".into()
                },
                is_hardware: is_hw,
            })
        }

        pub fn dimensions(&self) -> (u32, u32) {
            (self.width, self.height)
        }

        pub fn bitrate(&self) -> u32 {
            self.bitrate_bps
        }

        pub fn poll_output(&mut self, _max_wait: Duration) -> Result<Option<Vec<u8>>, String> {
            Ok(None)
        }

        pub fn set_bitrate(&mut self, bitrate_bps: u32) {
            self.bitrate_bps = bitrate_bps;
            unsafe { ad_mac_h264_enc_set_bitrate(self.raw, bitrate_bps) };
        }

        pub fn encode_bgra(
            &mut self,
            bgra: &[u8],
            w: u32,
            h: u32,
            force_keyframe: bool,
        ) -> Result<Option<Vec<u8>>, String> {
            if bgra.len() < (w as usize) * (h as usize) * 4 {
                return Err("BGRA frame smaller than dimensions".into());
            }
            let mut out_ptr: *mut u8 = std::ptr::null_mut();
            let mut out_len: usize = 0;
            let rc = unsafe {
                ad_mac_h264_enc_encode_bgra(
                    self.raw,
                    bgra.as_ptr(),
                    w,
                    h,
                    force_keyframe,
                    &mut out_ptr,
                    &mut out_len,
                )
            };
            if rc < 0 {
                return Err("VideoToolbox encode failed".into());
            }
            if rc == 0 || out_ptr.is_null() || out_len == 0 {
                return Ok(None);
            }
            let vec = unsafe { std::slice::from_raw_parts(out_ptr, out_len) }.to_vec();
            unsafe { ad_mac_vt_free(out_ptr as *mut c_void) };
            Ok(Some(vec))
        }
    }

    impl Drop for MfH264Encoder {
        fn drop(&mut self) {
            if !self.raw.is_null() {
                unsafe { ad_mac_h264_enc_destroy(self.raw) };
                self.raw = std::ptr::null_mut();
            }
        }
    }

    pub struct MfH264Decoder {
        raw: *mut c_void,
    }

    unsafe impl Send for MfH264Decoder {}

    impl MfH264Decoder {
        pub fn try_new() -> Option<Self> {
            let raw = unsafe { ad_mac_h264_dec_create() };
            if raw.is_null() {
                None
            } else {
                Some(Self { raw })
            }
        }

        pub fn decode_to_bgra(
            &mut self,
            annex_b: &[u8],
            _hint_w: u32,
            _hint_h: u32,
        ) -> Result<Option<(u32, u32, Vec<u8>)>, String> {
            if annex_b.is_empty() {
                return Ok(None);
            }
            let mut out_ptr: *mut u8 = std::ptr::null_mut();
            let mut w = 0u32;
            let mut h = 0u32;
            let rc = unsafe {
                ad_mac_h264_dec_decode(
                    self.raw,
                    annex_b.as_ptr(),
                    annex_b.len(),
                    &mut out_ptr,
                    &mut w,
                    &mut h,
                )
            };
            if rc < 0 {
                return Err("VideoToolbox decode failed".into());
            }
            if rc == 0 || out_ptr.is_null() || w == 0 || h == 0 {
                return Ok(None);
            }
            let needed = (w as usize) * (h as usize) * 4;
            let vec = unsafe { std::slice::from_raw_parts(out_ptr, needed) }.to_vec();
            unsafe { ad_mac_vt_free(out_ptr as *mut c_void) };
            Ok(Some((w, h, vec)))
        }
    }

    impl Drop for MfH264Decoder {
        fn drop(&mut self) {
            if !self.raw.is_null() {
                unsafe { ad_mac_h264_dec_destroy(self.raw) };
                self.raw = std::ptr::null_mut();
            }
        }
    }
}

#[cfg(not(any(windows, target_os = "macos")))]
mod win_mf {
    use super::{bgra_to_nv12, bgra_to_yuv420p, yuv420p_to_bgra};
    use std::ffi::{c_char, c_int, c_void, CStr};
    use std::time::Duration;

    extern "C" {
        fn ad_h264_dec_new() -> *mut c_void;
        fn ad_h264_dec_decode(
            d: *mut c_void,
            data: *const u8,
            len: c_int,
            out_y: *mut *const u8,
            out_u: *mut *const u8,
            out_v: *mut *const u8,
            out_w: *mut c_int,
            out_h: *mut c_int,
            out_sy: *mut c_int,
            out_su: *mut c_int,
            out_sv: *mut c_int,
            out_fmt: *mut c_int,
        ) -> c_int;
        fn ad_h264_dec_free(d: *mut c_void);

        fn ad_h264_enc_new(
            w: c_int,
            h: c_int,
            fps: c_int,
            bitrate_bps: c_int,
            allow_hw: c_int,
            allow_sw: c_int,
            name_out: *mut c_char,
            name_cap: c_int,
            is_hw_out: *mut c_int,
        ) -> *mut c_void;
        fn ad_h264_enc_is_nv12(e: *const c_void) -> c_int;
        fn ad_h264_enc_set_bitrate(e: *mut c_void, bitrate_bps: c_int);
        fn ad_h264_enc_encode(
            e: *mut c_void,
            y: *const u8,
            u: *const u8,
            v: *const u8,
            force_kf: c_int,
            out_ptr: *mut *const u8,
            out_len: *mut c_int,
        ) -> c_int;
        fn ad_h264_enc_free(e: *mut c_void);
    }

    pub struct MfH264Encoder {
        raw: *mut c_void,
        width: u32,
        height: u32,
        bitrate_bps: u32,
        is_nv12: bool,
        pub codec_name: String,
        pub is_hardware: bool,
        nv12_buf: Vec<u8>,
        y_buf: Vec<u8>,
        u_buf: Vec<u8>,
        v_buf: Vec<u8>,
    }

    unsafe impl Send for MfH264Encoder {}

    impl Drop for MfH264Encoder {
        fn drop(&mut self) {
            if !self.raw.is_null() {
                unsafe { ad_h264_enc_free(self.raw) };
                self.raw = std::ptr::null_mut();
            }
        }
    }

    impl MfH264Encoder {
        pub fn try_new(width: u32, height: u32, fps: u32, bitrate_bps: u32) -> Option<Self> {
            Self::try_new_with(width, height, fps, bitrate_bps, true, true)
        }

        pub fn try_new_with(
            width: u32,
            height: u32,
            fps: u32,
            bitrate_bps: u32,
            allow_hw: bool,
            allow_sw: bool,
        ) -> Option<Self> {
            let ew = width & !1;
            let eh = height & !1;
            if ew < 2 || eh < 2 {
                return None;
            }
            let mut name_buf = [0 as c_char; 64];
            let mut is_hw: c_int = 0;
            let raw = unsafe {
                ad_h264_enc_new(
                    ew as c_int,
                    eh as c_int,
                    fps.max(1) as c_int,
                    bitrate_bps.clamp(100_000, i32::MAX as u32) as c_int,
                    i32::from(allow_hw),
                    i32::from(allow_sw),
                    name_buf.as_mut_ptr(),
                    name_buf.len() as c_int,
                    &mut is_hw,
                )
            };
            if raw.is_null() {
                return None;
            }
            let is_nv12 = unsafe { ad_h264_enc_is_nv12(raw) } != 0;
            let codec_name = unsafe { CStr::from_ptr(name_buf.as_ptr()) }
                .to_string_lossy()
                .into_owned();
            Some(Self {
                raw,
                width: ew,
                height: eh,
                bitrate_bps,
                is_nv12,
                codec_name,
                is_hardware: is_hw != 0,
                nv12_buf: Vec::new(),
                y_buf: Vec::new(),
                u_buf: Vec::new(),
                v_buf: Vec::new(),
            })
        }

        pub fn dimensions(&self) -> (u32, u32) {
            (self.width, self.height)
        }

        pub fn bitrate(&self) -> u32 {
            self.bitrate_bps
        }

        pub fn poll_output(&mut self, _max_wait: Duration) -> Result<Option<Vec<u8>>, String> {
            Ok(None)
        }

        pub fn set_bitrate(&mut self, bitrate_bps: u32) {
            self.bitrate_bps = bitrate_bps;
            if !self.raw.is_null() {
                unsafe {
                    ad_h264_enc_set_bitrate(
                        self.raw,
                        bitrate_bps.clamp(100_000, i32::MAX as u32) as c_int,
                    )
                };
            }
        }

        pub fn encode_bgra(
            &mut self,
            bgra: &[u8],
            w: u32,
            h: u32,
            force_keyframe: bool,
        ) -> Result<Option<Vec<u8>>, String> {
            let ew = w & !1;
            let eh = h & !1;
            if ew != self.width || eh != self.height {
                return Err("frame dimensions do not match encoder".into());
            }
            if bgra.len() < (w as usize) * (h as usize) * 4 {
                return Err("bgra buffer too small".into());
            }

            let mut out_ptr: *const u8 = std::ptr::null();
            let mut out_len: c_int = 0;

            let rc = if self.is_nv12 {
                bgra_to_nv12(bgra, ew, eh, &mut self.nv12_buf);
                let y_len = (ew as usize) * (eh as usize);
                let y = self.nv12_buf.as_ptr();
                let uv = unsafe { self.nv12_buf.as_ptr().add(y_len) };
                unsafe {
                    ad_h264_enc_encode(
                        self.raw,
                        y,
                        uv,
                        std::ptr::null(),
                        c_int::from(force_keyframe),
                        &mut out_ptr,
                        &mut out_len,
                    )
                }
            } else {
                bgra_to_yuv420p(
                    bgra,
                    ew,
                    eh,
                    &mut self.y_buf,
                    &mut self.u_buf,
                    &mut self.v_buf,
                );
                unsafe {
                    ad_h264_enc_encode(
                        self.raw,
                        self.y_buf.as_ptr(),
                        self.u_buf.as_ptr(),
                        self.v_buf.as_ptr(),
                        c_int::from(force_keyframe),
                        &mut out_ptr,
                        &mut out_len,
                    )
                }
            };

            if rc < 0 {
                return Err("FFmpeg H.264 encode failed".into());
            }
            if rc == 0 || out_ptr.is_null() || out_len <= 0 {
                return Ok(None);
            }
            let slice = unsafe { std::slice::from_raw_parts(out_ptr, out_len as usize) };
            Ok(Some(slice.to_vec()))
        }
    }

    pub struct MfH264Decoder {
        raw: *mut c_void,
        bgra_out: Vec<u8>,
    }

    unsafe impl Send for MfH264Decoder {}

    impl Drop for MfH264Decoder {
        fn drop(&mut self) {
            if !self.raw.is_null() {
                unsafe { ad_h264_dec_free(self.raw) };
                self.raw = std::ptr::null_mut();
            }
        }
    }

    impl MfH264Decoder {
        pub fn try_new() -> Option<Self> {
            let raw = unsafe { ad_h264_dec_new() };
            if raw.is_null() {
                None
            } else {
                Some(Self {
                    raw,
                    bgra_out: Vec::new(),
                })
            }
        }

        pub fn decode_to_bgra(
            &mut self,
            annex_b: &[u8],
            _hint_w: u32,
            _hint_h: u32,
        ) -> Result<Option<(u32, u32, Vec<u8>)>, String> {
            if annex_b.is_empty() {
                return Ok(None);
            }
            let mut py: *const u8 = std::ptr::null();
            let mut pu: *const u8 = std::ptr::null();
            let mut pv: *const u8 = std::ptr::null();
            let mut w: c_int = 0;
            let mut h: c_int = 0;
            let mut sy: c_int = 0;
            let mut su: c_int = 0;
            let mut sv: c_int = 0;
            let mut fmt: c_int = 0;

            let rc = unsafe {
                ad_h264_dec_decode(
                    self.raw,
                    annex_b.as_ptr(),
                    annex_b.len().min(i32::MAX as usize) as c_int,
                    &mut py,
                    &mut pu,
                    &mut pv,
                    &mut w,
                    &mut h,
                    &mut sy,
                    &mut su,
                    &mut sv,
                    &mut fmt,
                )
            };
            if rc < 0 {
                return Err("FFmpeg H.264 decode failed".into());
            }
            if rc == 0 || w <= 0 || h <= 0 || py.is_null() || pu.is_null() {
                return Ok(None);
            }

            let uw = w as usize;
            let uh = h as usize;
            let usy = sy.max(w) as usize;
            let usu = su.max(1) as usize;
            if fmt == 1 {
                // NV12 directo desde líneas Y / UV del AVFrame.
                let y_slice = unsafe { std::slice::from_raw_parts(py, usy * uh) };
                let uv_slice = unsafe { std::slice::from_raw_parts(pu, usu * (uh / 2)) };
                self.bgra_out.resize(uw * uh * 4, 255);
                for row in 0..uh {
                    let y_row = &y_slice[row * usy..row * usy + uw];
                    let uv_row = &uv_slice[(row / 2) * usu..(row / 2) * usu + uw];
                    let dst = &mut self.bgra_out[row * uw * 4..(row + 1) * uw * 4];
                    for col in 0..uw {
                        let y = (y_row[col] as i32 - 16).max(0);
                        let uv_idx = col & !1;
                        let d = uv_row[uv_idx] as i32 - 128;
                        let e = uv_row[uv_idx + 1] as i32 - 128;
                        let c298 = 298 * y;
                        let r = (c298 + 409 * e + 128) >> 8;
                        let g = (c298 - 100 * d - 208 * e + 128) >> 8;
                        let b = (c298 + 516 * d + 128) >> 8;
                        let p = col * 4;
                        dst[p] = b.clamp(0, 255) as u8;
                        dst[p + 1] = g.clamp(0, 255) as u8;
                        dst[p + 2] = r.clamp(0, 255) as u8;
                        dst[p + 3] = 255;
                    }
                }
            } else {
                if pv.is_null() {
                    return Err("missing V plane in YUV420p frame".into());
                }
                let usv = sv.max(1) as usize;
                let y_slice = unsafe { std::slice::from_raw_parts(py, usy * uh) };
                let u_slice = unsafe { std::slice::from_raw_parts(pu, usu * (uh / 2)) };
                let v_slice = unsafe { std::slice::from_raw_parts(pv, usv * (uh / 2)) };
                yuv420p_to_bgra(
                    y_slice,
                    u_slice,
                    v_slice,
                    uw,
                    uh,
                    usy,
                    usu,
                    usv,
                    &mut self.bgra_out,
                );
            }
            Ok(Some((w as u32, h as u32, self.bgra_out.clone())))
        }
    }
}

pub use win_mf::{MfH264Decoder, MfH264Encoder};

/// Returns `true` if the current platform has a working H.264 decoder backend.
pub fn supports_h264_decode() -> bool {
    cfg!(any(windows, target_os = "macos", target_os = "linux"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(target_os = "macos")]
    #[test]
    fn videotoolbox_h264_roundtrip_bgra() {
        let (w, h) = (640u32, 360u32);
        let mut enc = MfH264Encoder::try_new(w, h, 30, 2_000_000).expect("VT H.264 encoder");
        let mut dec = MfH264Decoder::try_new().expect("VT H.264 decoder");

        let mut decoded_frames = 0usize;
        for i in 0..5u8 {
            let mut bgra = vec![0u8; (w * h * 4) as usize];
            let shade = 40u8.saturating_add(i * 35);
            for px in bgra.chunks_exact_mut(4) {
                px[0] = shade;
                px[1] = shade;
                px[2] = shade;
                px[3] = 255;
            }
            let nal = enc
                .encode_bgra(&bgra, w, h, i == 0)
                .expect("encode")
                .expect("Annex-B output");
            if i == 0 {
                assert!(
                    crate::h264_annexb_has_idr(&nal),
                    "first frame must contain IDR + SPS/PPS"
                );
            }
            if let Some((dw, dh, out)) = dec.decode_to_bgra(&nal, w, h).expect("decode") {
                assert_eq!((dw, dh), (w, h));
                assert_eq!(out.len(), (w * h * 4) as usize);
                let mid = (h as usize / 2 * w as usize + w as usize / 2) * 4;
                assert!(
                    (out[mid + 1] as i32 - shade as i32).abs() < 24,
                    "expected ~{shade}, got {}",
                    out[mid + 1]
                );
                decoded_frames += 1;
            }
        }
        assert!(decoded_frames >= 4, "expected decoded frames, got {decoded_frames}");
    }

    #[test]
    fn h264_encode_decode_roundtrip() {
        let (w, h) = (128u32, 128u32);
        let mut enc = MfH264Encoder::try_new(w, h, 30, 1_500_000).expect("FFmpeg H.264 encoder");
        let mut dec = MfH264Decoder::try_new().expect("FFmpeg H.264 decoder");
        let mut bgra = Vec::with_capacity((w * h * 4) as usize);
        for _ in 0..(w * h) {
            bgra.extend_from_slice(&[40u8, 180u8, 60u8, 255u8]);
        }
        let mut decoded_ok = 0usize;
        for i in 0..5 {
            let nal = enc
                .encode_bgra(&bgra, w, h, i == 0)
                .expect("encode")
                .expect("annex-b packet");
            assert!(!nal.is_empty());
            if let Some((dw, dh, out)) = dec.decode_to_bgra(&nal, w, h).expect("decode") {
                assert_eq!((dw, dh), (w, h));
                let center = ((64 * w + 64) * 4) as usize;
                assert!((out[center + 1] as i32 - 180).abs() < 25);
                decoded_ok += 1;
            }
        }
        assert!(decoded_ok >= 3, "decoded only {decoded_ok} frames");
    }

    /// Sin placa con H.264 se usa el codificador de Microsoft: cada cuadro tiene que salir en el
    /// momento (llegó a guardarse 17 cuadros, y el visor nunca recibía video H.264).
    #[cfg(windows)]
    #[test]
    fn software_h264_has_no_delay() {
        for (w, h) in [(128u32, 128u32), (640, 360), (1366, 768)] {
            let mut enc = MfH264Encoder::try_new_with(w, h, 60, 4_000_000, false, true).expect("codificador por software");
            assert!(!enc.is_hardware);
            let mut dec = MfH264Decoder::try_new().expect("decodificador");
            for i in 0..12u32 {
                if i == 6 {
                    enc.set_bitrate(1_500_000);
                }
                let shade = 40 + i as u8 * 15;
                let bgra: Vec<u8> = [shade, shade, shade, 255].repeat((w * h) as usize);
                let nal = enc.encode_bgra(&bgra, w, h, i == 0).expect("encode").unwrap_or_else(|| panic!("{w}x{h}: el cuadro {i} no salió"));
                let (dw, dh, out) = dec.decode_to_bgra(&nal, w, h).expect("decode").unwrap_or_else(|| panic!("{w}x{h}: el cuadro {i} no se decodificó"));
                assert_eq!((dw, dh), (w, h));
                let got = out[((h / 2 * w + w / 2) * 4 + 1) as usize];
                assert!((got as i32 - shade as i32).abs() < 12, "{w}x{h} cuadro {i}: {got} en vez de {shade}");
            }
        }
    }

    /// 1080 rows are not a whole number of macroblocks: the decoder pads its surface to 1088,
    /// and the colour must still line up with the edges (it used to slide 8 rows down).
    #[test]
    fn h264_1080p_colour_stays_on_its_rows() {
        let (w, h) = (1920u32, 1080u32);
        let mut enc = MfH264Encoder::try_new(w, h, 30, 8_000_000).expect("H.264 encoder");
        let mut dec = MfH264Decoder::try_new().expect("H.264 decoder");
        // Top half green, bottom half magenta (BGRA).
        let mut bgra = Vec::with_capacity((w * h * 4) as usize);
        for y in 0..h {
            let px = if y < h / 2 { [40u8, 200, 40, 255] } else { [200u8, 40, 200, 255] };
            for _ in 0..w {
                bgra.extend_from_slice(&px);
            }
        }
        let mut checked = 0;
        for i in 0..8 {
            let Some(nal) = enc.encode_bgra(&bgra, w, h, i == 0).expect("encode") else { continue };
            if let Some((dw, dh, out)) = dec.decode_to_bgra(&nal, w, h).expect("decode") {
                assert_eq!((dw, dh), (w, h));
                // Rows just below the edge must be magenta (high red and blue, low green).
                for row in [h / 2 + 2, h / 2 + 6] {
                    let i = ((row * w + 960) * 4) as usize;
                    let (b, g, r) = (out[i] as i32, out[i + 1] as i32, out[i + 2] as i32);
                    assert!(r > 140 && b > 140 && g < 100, "row {row}: bgr=({b},{g},{r})");
                }
                checked += 1;
            }
        }
        assert!(checked >= 2, "decoded only {checked} frames");
    }

    #[test]
    fn bgra_nv12_roundtrip_preserves_colors() {
        let w = 16u32;
        let h = 16u32;
        let mut src = Vec::with_capacity((w * h * 4) as usize);
        for y in 0..h {
            for x in 0..w {
                let b = ((x * 15) & 0xFF) as u8;
                let g = ((y * 15) & 0xFF) as u8;
                let r = 180u8;
                src.extend_from_slice(&[b, g, r, 255]);
            }
        }
        let mut nv12 = Vec::new();
        bgra_to_nv12(&src, w, h, &mut nv12);
        assert_eq!(nv12.len(), (w * h * 3 / 2) as usize);

        let mut dst = Vec::new();
        nv12_to_bgra(&nv12, w, h, w as usize, w as usize, &mut dst);
        assert_eq!(dst.len(), src.len());

        let center = ((8 * w + 8) * 4) as usize;
        assert!((dst[center + 2] as i32 - src[center + 2] as i32).abs() < 12);
    }
}

#[cfg(test)]
mod nv12_offset_tests {
    use super::nv12_uv_offset;

    #[test]
    fn padded_surface_uses_aligned_height() {
        // 1920x1080 decoded into a 1920x1088 surface.
        assert_eq!(nv12_uv_offset(1920 * 1088 * 3 / 2, 1920, 1080), 1920 * 1088);
        // Unpadded surface.
        assert_eq!(nv12_uv_offset(1920 * 1080 * 3 / 2, 1920, 1080), 1920 * 1080);
        // Nonsense length falls back to the visible height.
        assert_eq!(nv12_uv_offset(10, 1920, 1080), 1920 * 1080);
    }
}
