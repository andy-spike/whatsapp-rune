use std::sync::atomic::{AtomicU32, Ordering};

use audiopus::coder::Encoder;
use audiopus::{Application, Bitrate, Channels, SampleRate};
use ogg::{PacketWriteEndInfo, PacketWriter};

use crate::media::{MediaError, Result};

const OPUS_FRAME_MS: u32 = 20;
const OPUS_GRANULE_RATE: u64 = 48_000;
const OPUS_GRANULES_PER_FRAME: u64 = 960;
const OPUS_BITRATE: i32 = 24_000;
const PACKETS_PER_PAGE: usize = 50;

static NEXT_SERIAL: AtomicU32 = AtomicU32::new(0x5741_5255);

fn sample_rate(rate: u32) -> Result<SampleRate> {
    match rate {
        8_000 => Ok(SampleRate::Hz8000),
        12_000 => Ok(SampleRate::Hz12000),
        16_000 => Ok(SampleRate::Hz16000),
        24_000 => Ok(SampleRate::Hz24000),
        48_000 => Ok(SampleRate::Hz48000),
        _ => Err(MediaError::Encode(format!(
            "unsupported Opus sample rate: {rate} Hz"
        ))),
    }
}

fn opus_error(error: impl std::fmt::Display) -> MediaError {
    MediaError::Encode(format!("Opus encoder error: {error}"))
}

pub(crate) fn encode_ogg_opus(samples: &[f32], input_rate: u32) -> Result<Vec<u8>> {
    if samples.is_empty() {
        return Err(MediaError::Encode("no audio to encode".into()));
    }
    let rate = sample_rate(input_rate)?;
    let frame_samples = (input_rate / (1_000 / OPUS_FRAME_MS)) as usize;
    if frame_samples == 0 {
        return Err(MediaError::Encode("invalid Opus frame size".into()));
    }
    let mut encoder =
        Encoder::new(rate, Channels::Mono, Application::Voip).map_err(opus_error)?;
    encoder
        .set_bitrate(Bitrate::BitsPerSecond(OPUS_BITRATE))
        .map_err(opus_error)?;
    let lookahead = encoder.lookahead().map_err(opus_error)?;
    let pre_skip = u64::from(lookahead) * OPUS_GRANULE_RATE / u64::from(input_rate);
    if pre_skip > u64::from(u16::MAX) {
        return Err(MediaError::Encode("Opus pre-skip is too large".into()));
    }

    let mut head = Vec::with_capacity(19);
    head.extend_from_slice(b"OpusHead");
    head.push(1);
    head.push(1);
    head.extend_from_slice(&(pre_skip as u16).to_le_bytes());
    head.extend_from_slice(&input_rate.to_le_bytes());
    head.extend_from_slice(&0_i16.to_le_bytes());
    head.push(0);

    let vendor = b"whatsapp-rune";
    let mut tags = Vec::with_capacity(16 + vendor.len());
    tags.extend_from_slice(b"OpusTags");
    tags.extend_from_slice(&(vendor.len() as u32).to_le_bytes());
    tags.extend_from_slice(vendor);
    tags.extend_from_slice(&0_u32.to_le_bytes());

    let serial = NEXT_SERIAL.fetch_add(1, Ordering::Relaxed);
    let mut out = Vec::new();
    let mut writer = PacketWriter::new(&mut out);
    writer
        .write_packet(head, serial, PacketWriteEndInfo::EndPage, 0)
        .map_err(MediaError::Io)?;
    writer
        .write_packet(tags, serial, PacketWriteEndInfo::EndPage, 0)
        .map_err(MediaError::Io)?;

    let source_frames = samples.len().div_ceil(frame_samples);
    let total_packets = source_frames + 1;
    let source_granule =
        pre_skip + samples.len() as u64 * OPUS_GRANULE_RATE / u64::from(input_rate);
    let mut input = vec![0.0_f32; frame_samples];
    let mut packet = vec![0_u8; 4_000];
    for index in 0..total_packets {
        input.fill(0.0);
        if index < source_frames {
            let start = index * frame_samples;
            let end = (start + frame_samples).min(samples.len());
            let count = end - start;
            for (dst, src) in input[..count]
                .iter_mut()
                .zip(&samples[start..start + count])
            {
                *dst = if src.is_finite() {
                    src.clamp(-1.0, 1.0)
                } else {
                    0.0
                };
            }
        }
        let written = encoder
            .encode_float(&input, &mut packet)
            .map_err(opus_error)?;
        let is_last = index + 1 == total_packets;
        let remaining_after = total_packets - (index + 1);
        let end_info = if is_last {
            PacketWriteEndInfo::EndStream
        } else if (index + 1) % PACKETS_PER_PAGE == 0 && remaining_after >= 2 {
            PacketWriteEndInfo::EndPage
        } else {
            PacketWriteEndInfo::NormalPacket
        };
        let granule = if is_last {
            source_granule
        } else {
            (index as u64 + 1) * OPUS_GRANULES_PER_FRAME
        };
        writer
            .write_packet(packet[..written].to_vec(), serial, end_info, granule)
            .map_err(MediaError::Io)?;
    }
    drop(writer);
    Ok(out)
}
