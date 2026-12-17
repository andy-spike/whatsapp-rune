use std::sync::atomic::{AtomicU32, Ordering};

use audiopus::coder::Encoder;
use audiopus::{Application, Bitrate, Channels, SampleRate};
use ogg::{PacketWriteEndInfo, PacketWriter};

use super::{MediaError, Result};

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

#[cfg(test)]
mod tests {
    use rune::AudioClip;

    use super::*;
    use crate::media::test_dir::TestDir;

    #[test]
    fn encodes_decodable_ogg_opus_with_trimmed_duration() {
        let rate = 16_000;
        let frames = rate as usize * 2;
        let samples: Vec<f32> = (0..frames)
            .map(|i| (i as f32 * 440.0 * std::f32::consts::TAU / rate as f32).sin() * 0.5)
            .collect();
        let bytes = encode_ogg_opus(&samples, rate).unwrap();
        assert!(bytes.starts_with(b"OggS"));
        assert!(bytes.windows(8).any(|window| window == b"OpusHead"));
        assert!(bytes.windows(8).any(|window| window == b"OpusTags"));
        let dir = TestDir::new();
        let path = dir.path().join("voice.ogg");
        std::fs::write(&path, &bytes).unwrap();
        let clip = AudioClip::from_file(&path).unwrap();
        assert_eq!(clip.sample_rate(), 48_000);
        assert_eq!(clip.channels(), 1);
        assert_eq!(clip.total_frames(), u64::from(rate) * 2 * 3);
        assert!((clip.duration().as_secs_f64() - 2.0).abs() < 0.001);
    }

    #[test]
    fn pages_have_monotonic_granules_across_long_recordings() {
        let rate = 16_000;
        let samples = vec![0.05_f32; rate as usize * 5 + rate as usize / 10];
        let bytes = encode_ogg_opus(&samples, rate).unwrap();
        let mut offset = 0usize;
        let mut granules = Vec::new();
        while offset < bytes.len() {
            assert_eq!(&bytes[offset..offset + 4], b"OggS");
            let granule = i64::from_le_bytes(
                bytes[offset + 6..offset + 14].try_into().unwrap(),
            );
            granules.push(granule);
            let segments = bytes[offset + 26] as usize;
            let data: usize = bytes[offset + 27..offset + 27 + segments]
                .iter()
                .map(|&s| s as usize)
                .sum();
            offset += 27 + segments + data;
        }
        assert!(granules.len() > 2);
        assert!(granules.windows(2).all(|pair| pair[0] <= pair[1]));
        let last = *granules.last().unwrap();
        assert_eq!(last, 312 + samples.len() as i64 * 3);
        let dir = TestDir::new();
        let path = dir.path().join("long.ogg");
        std::fs::write(&path, &bytes).unwrap();
        let clip = AudioClip::from_file(&path).unwrap();
        assert_eq!(clip.total_frames(), samples.len() as u64 * 3);
    }

    #[test]
    fn handles_partial_frames_and_rejects_empty_or_unsupported_input() {
        let bytes = encode_ogg_opus(&[0.1; 321], 16_000).unwrap();
        let dir = TestDir::new();
        let path = dir.path().join("short.ogg");
        std::fs::write(&path, &bytes).unwrap();
        let clip = AudioClip::from_file(&path).unwrap();
        assert_eq!(clip.total_frames(), 321 * 3);
        assert!(matches!(
            encode_ogg_opus(&[], 16_000),
            Err(MediaError::Encode(_))
        ));
        assert!(matches!(
            encode_ogg_opus(&[0.1; 100], 44_100),
            Err(MediaError::Encode(_))
        ));
    }
}
