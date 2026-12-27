//! Sound as samples, as bytes and as a WAV file, always in memory.
use std::f64::consts::PI;
use std::fmt;

use crate::engine::RATE;

/// 16 bit samples from little endian bytes. `None` when half a sample is left over.
pub fn samples(bytes: &[u8]) -> Option<Vec<i16>> {
    bytes.len().is_multiple_of(2).then(|| bytes.chunks_exact(2).map(|two| i16::from_le_bytes([two[0], two[1]])).collect())
}

pub fn bytes(sound: &[i16]) -> Vec<u8> {
    sound.iter().flat_map(|one| one.to_le_bytes()).collect()
}

/// The sound as a WAV file.
pub fn wav(sound: &[i16]) -> Vec<u8> {
    let length = (sound.len() * 2) as u32;
    let mut file = Vec::with_capacity(44 + sound.len() * 2);
    file.extend_from_slice(b"RIFF");
    file.extend_from_slice(&(36 + length).to_le_bytes());
    file.extend_from_slice(b"WAVEfmt \x10\0\0\0\x01\0\x01\0");
    file.extend_from_slice(&RATE.to_le_bytes());
    file.extend_from_slice(&(RATE * 2).to_le_bytes());
    file.extend_from_slice(b"\x02\0\x10\0data");
    file.extend_from_slice(&length.to_le_bytes());
    file.extend(bytes(sound));
    file
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct NotSound;

impl fmt::Display for NotSound {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("This is no WAV file that Eva can read. Use an uncompressed one.")
    }
}

impl std::error::Error for NotSound {}

const PCM: u16 = 1;
const FLOAT: u16 = 3;
/// The real format stands further back.
const EXTENDED: u16 = 0xFFFE;

/// Read an uncompressed WAV file of any usual kind, as one channel with [`RATE`].
pub fn read_wav(file: &[u8]) -> Result<Vec<i16>, NotSound> {
    if file.get(..4) != Some(b"RIFF") || file.get(8..12) != Some(b"WAVE") {
        return Err(NotSound);
    }
    let (mut at, mut kind) = (12, None);
    while let Some(head) = file.get(at..at + 8) {
        let length = u32::from_le_bytes([head[4], head[5], head[6], head[7]]) as usize;
        let rest = &file[at + 8..];
        // A recorder that was cut off leaves a length that is too large.
        let part = &rest[..length.min(rest.len())];
        match &head[..4] {
            b"fmt " => kind = Some(Kind::read(part).ok_or(NotSound)?),
            b"data" => return kind.ok_or(NotSound)?.sound(part),
            _ => {}
        }
        at += 8 + length + length % 2;
    }
    Err(NotSound)
}

struct Kind {
    float: bool,
    channels: usize,
    rate: u32,
    bytes: usize,
}

impl Kind {
    fn read(part: &[u8]) -> Option<Self> {
        let two = |at: usize| Some(u16::from_le_bytes([*part.get(at)?, *part.get(at + 1)?]));
        let format = if two(0)? == EXTENDED { two(24)? } else { two(0)? };
        let rate = u32::from(two(4)?) | u32::from(two(6)?) << 16;
        let kind = Self { float: format == FLOAT, channels: two(2)? as usize, rate, bytes: two(14)? as usize / 8 };
        let known = match format {
            PCM => (2..=4).contains(&kind.bytes),
            FLOAT => kind.bytes == 4,
            _ => false,
        };
        (known && (1..=32).contains(&kind.channels) && (4_000..=384_000).contains(&rate)).then_some(kind)
    }

    fn sound(&self, part: &[u8]) -> Result<Vec<i16>, NotSound> {
        let one = |raw: &[u8]| match (self.float, raw) {
            (true, &[a, b, c, d]) => f64::from(f32::from_le_bytes([a, b, c, d])) * 32768.0,
            // The upper bytes of a longer sample are the sample with 16 bits.
            (_, &[.., low, high]) => f64::from(i16::from_le_bytes([low, high])),
            _ => 0.0,
        };
        let all = |frame: &[u8]| frame.chunks_exact(self.bytes).map(one).sum::<f64>() / self.channels as f64;
        let sound: Vec<f64> = part.chunks_exact(self.bytes * self.channels).map(all).collect();
        Ok(at_our_rate(&sound, self.rate).into_iter().map(|s| s.round().clamp(-32768.0, 32767.0) as i16).collect())
    }
}

/// Zero crossings of the filter on each side.
const WIDTH: f64 = 12.0;

/// The same sound with [`RATE`] samples a second, without what that rate cannot hold.
fn at_our_rate(sound: &[f64], rate: u32) -> Vec<f64> {
    if rate == RATE {
        return sound.to_vec();
    }
    let step = f64::from(rate) / f64::from(RATE);
    let slow = step.max(1.0) / 0.95;
    let reach = WIDTH * slow;
    let weight = |distance: f64| {
        let x = PI * distance / slow;
        let wave = if x.abs() < 1e-9 { 1.0 } else { x.sin() / x };
        wave * (0.5 + 0.5 * (PI * distance / reach).cos()) / slow
    };
    let count = (sound.len() as f64 / step) as usize;
    let one = |n: usize| {
        let middle = n as f64 * step;
        let from = (middle - reach).ceil().max(0.0) as usize;
        let to = ((middle + reach) as usize + 1).min(sound.len());
        (from..to).map(|at| sound[at] * weight(at as f64 - middle)).sum()
    };
    (0..count).map(one).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn file(format: u16, channels: u16, rate: u32, bits: u16, data: &[u8]) -> Vec<u8> {
        let mut out = b"RIFF\0\0\0\0WAVELIST\x03\0\0\0abc\0fmt \x10\0\0\0".to_vec();
        out.extend(format.to_le_bytes().iter().chain(&channels.to_le_bytes()));
        out.extend(rate.to_le_bytes());
        out.extend([0; 6]);
        out.extend(bits.to_le_bytes());
        out.extend(b"data");
        out.extend((data.len() as u32).to_le_bytes());
        out.extend(data);
        out
    }

    #[test]
    fn a_wav_file_comes_back_as_the_same_sound() {
        let sound: Vec<i16> = (0..1000).map(|n| (n * 31 % 7000) as i16 - 3500).collect();
        assert_eq!(read_wav(&wav(&sound)), Ok(sound.clone()));
        assert_eq!(samples(&bytes(&sound)), Some(sound));
        assert_eq!(samples(&[1, 2, 3]), None);
    }

    #[test]
    fn other_kinds_of_wav_become_one_channel() {
        let two = [100i16, 300, -100, -300].map(i16::to_le_bytes).concat();
        assert_eq!(read_wav(&file(PCM, 2, RATE, 16, &two)), Ok(vec![200, -200]));
        assert_eq!(read_wav(&file(PCM, 1, RATE, 24, &[0, 0, 1, 0, 0, 0xFF])), Ok(vec![256, -256]));
        assert_eq!(read_wav(&file(FLOAT, 1, RATE, 32, &0.5f32.to_le_bytes())), Ok(vec![16384]));
    }

    #[test]
    fn a_faster_recording_keeps_its_tone_and_loses_what_we_cannot_hold() {
        let tone = |hertz: f64| {
            let one = |n: i32| (10_000.0 * (2.0 * PI * hertz * f64::from(n) / 48_000.0).sin()) as i16;
            let data: Vec<u8> = (0..48_000).flat_map(|n| one(n).to_le_bytes()).collect();
            let sound = read_wav(&file(PCM, 1, 48_000, 16, &data)).unwrap();
            assert_eq!(sound.len(), 16_000);
            (sound.iter().map(|s| f64::from(*s).powi(2)).sum::<f64>() / 16_000.0).sqrt()
        };
        assert!((tone(1_000.0) - 7071.0).abs() < 100.0, "{}", tone(1_000.0));
        assert!(tone(12_000.0) < 100.0, "{}", tone(12_000.0));
    }

    #[test]
    fn other_files_are_refused() {
        let cut = wav(&[1, 2, 3])[..30].to_vec();
        for bad in [b"ID3 not sound".to_vec(), Vec::new(), cut, file(6, 1, 8_000, 8, &[1, 2]), file(PCM, 0, RATE, 16, &[1, 2])] {
            assert_eq!(read_wav(&bad), Err(NotSound));
        }
    }
}
