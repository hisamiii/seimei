use super::speech::{RATE, resample};
pub fn pcm_to_i16(pcm: &[u8]) -> Vec<i16> {
    pcm.as_chunks::<2>().0.iter().map(|b| i16::from_le_bytes(*b)).collect()
}
pub fn i16_to_pcm(samples: &[i16]) -> Vec<u8> {
    samples.iter().flat_map(|s| s.to_le_bytes()).collect()
}
pub fn wav(pcm: &[i16]) -> Vec<u8> {
    let data = (pcm.len() * 2) as u32;
    let mut w = Vec::with_capacity(44 + data as usize);
    w.extend_from_slice(b"RIFF");
    w.extend_from_slice(&(36 + data).to_le_bytes());
    w.extend_from_slice(b"WAVEfmt \x10\0\0\0\x01\0\x01\0");
    w.extend_from_slice(&RATE.to_le_bytes());
    w.extend_from_slice(&(RATE * 2).to_le_bytes());
    w.extend_from_slice(b"\x02\0\x10\0data");
    w.extend_from_slice(&data.to_le_bytes());
    w.extend(i16_to_pcm(pcm));
    w
}
pub struct WavPcm<'a> {
    pub sample_rate: u32,
    pub channels: u16,
    pub pcm: &'a [u8],
}
const MIN_WAV_RATE: u32 = 8_000;
const MAX_WAV_RATE: u32 = 192_000;
const MAX_WAV_CHANNELS: u16 = 8;
pub fn parse_wav(wav: &[u8]) -> Result<WavPcm<'_>, String> {
    if wav.len() < 44 || &wav[..4] != b"RIFF" || &wav[8..12] != b"WAVE" {
        return Err("invalid WAV header".into());
    }
    let (mut pos, mut sample_rate, mut channels, mut bits) = (12usize, 16_000u32, 1u16, 16u16);
    while pos + 8 <= wav.len() {
        let id = &wav[pos..pos + 4];
        let size = u32::from_le_bytes([wav[pos + 4], wav[pos + 5], wav[pos + 6], wav[pos + 7]]) as usize;
        let (start, end) = (pos + 8, (pos + 8).saturating_add(size).min(wav.len()));
        if id == b"fmt " && end >= start + 16 {
            channels = u16::from_le_bytes([wav[start + 2], wav[start + 3]]);
            sample_rate = u32::from_le_bytes([wav[start + 4], wav[start + 5], wav[start + 6], wav[start + 7]]);
            bits = u16::from_le_bytes([wav[start + 14], wav[start + 15]]);
        } else if id == b"data" {
            if bits != 16
                || channels == 0
                || channels > MAX_WAV_CHANNELS
                || !(MIN_WAV_RATE..=MAX_WAV_RATE).contains(&sample_rate)
            {
                return Err(format!("unsupported WAV format: {sample_rate} Hz, {channels} ch, {bits}-bit"));
            }
            return Ok(WavPcm { sample_rate, channels, pcm: &wav[start..end] });
        }
        pos = start.saturating_add(size + (size & 1));
    }
    Err("WAV missing data chunk".into())
}
pub fn to_16k_mono(pcm: &[u8], sample_rate: u32, channels: u16) -> Vec<u8> {
    let ch = usize::from(channels.max(1));
    let all = pcm_to_i16(pcm);
    let samples: Vec<i16> = if ch == 1 {
        all
    } else {
        all.chunks_exact(ch).map(|f| (f.iter().map(|&s| i32::from(s)).sum::<i32>() / ch as i32) as i16).collect()
    };
    i16_to_pcm(&resample(&samples, sample_rate, RATE))
}
pub fn decode_audio(raw: &[u8], default_rate: u32) -> Result<Vec<u8>, String> {
    if raw.is_empty() {
        return Err("empty audio".into());
    }
    if raw.len() >= 44 && &raw[..4] == b"RIFF" {
        let parsed = parse_wav(raw)?;
        return Ok(to_16k_mono(parsed.pcm, parsed.sample_rate, parsed.channels));
    }
    Ok(i16_to_pcm(&resample(&pcm_to_i16(raw), default_rate, RATE)))
}
