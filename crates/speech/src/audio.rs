//! Samples: loudness for the level meter, resampling to 16 kHz, and WAV files.

use std::f64::consts::PI;

use crate::{Result, err};

/// 16 kHz mono 16-bit: what Handy's --transcribe-file takes.
pub const RATE: u32 = 16000;

/// Loudness of a chunk, 0..1 (RMS on a log scale; speech lands around 0.5-0.9).
pub fn level(samples: &[i16]) -> f32 {
    if samples.is_empty() {
        return 0.0;
    }
    let sum: f64 = samples.iter().map(|&x| f64::from(x) * f64::from(x)).sum();
    let rms = (sum / samples.len() as f64).sqrt();
    ((20.0 * rms.max(1.0).log10() - 25.0) / 45.0).clamp(0.0, 1.0) as f32
}

fn sinc(x: f64) -> f64 {
    if x == 0.0 { 1.0 } else { (PI * x).sin() / (PI * x) }
}

fn gcd(a: u32, b: u32) -> u32 {
    if b == 0 { a } else { gcd(b, a % b) }
}

/// The most weights worked out ahead (8 bytes each).
const MOST_WEIGHTS: usize = 1 << 18;

/// One output sample: the input around `center` (the taps from
/// `center - half + 1` on), weighed by `weight(tap)`.
fn mix(input: &[f32], center: isize, half: isize, weight: impl Fn(usize) -> f64) -> f32 {
    let first = center - half + 1;
    let (mut acc, mut weights) = (0.0, 0.0);
    for k in first.max(0)..=(center + half).min(input.len() as isize - 1) {
        let w = weight((k - first) as usize);
        acc += w * f64::from(input[k as usize]);
        weights += w;
    }
    (if weights == 0.0 { 0.0 } else { acc / weights }) as f32
}

/// The lowest sample rate taken (telephone audio is 8 kHz).
pub const LOWEST_RATE: u32 = 1_000;

/// Band-limited resampling (Hann-windowed sinc), so a 48 kHz microphone
/// doesn't fold noise above 8 kHz into the speech band at 16 kHz. Nothing
/// for a rate under LOWEST_RATE.
pub fn resample(input: &[f32], from: u32, to: u32) -> Vec<f32> {
    if from == to || input.is_empty() {
        return input.to_vec();
    }
    // Under it, a broken rate would ask for impossibly many samples.
    if from < LOWEST_RATE || to < LOWEST_RATE {
        return vec![];
    }
    let ratio = f64::from(from) / f64::from(to);
    let cutoff = (1.0 / ratio).min(1.0); // of the input's Nyquist frequency
    let half = (16.0 * ratio.max(1.0)).ceil() as isize; // window, in input samples each side
    let n_out = (input.len() as f64 / ratio).floor() as usize;
    // x: how far a tap is from the output sample, in input samples.
    let weight = |x: f64| cutoff * sinc(cutoff * x) * 0.5 * (1.0 + (PI * x / half as f64).cos());
    // The weights depend only on where an output sample falls between two
    // input ones, which repeats every `phases` samples (once for 48 kHz, 160
    // for 44.1 kHz): worked out once each, not with a sine and a cosine per
    // tap, which took seconds for a long recording.
    let g = gcd(from, to);
    let (step, phases) = (u64::from(from / g), u64::from(to / g));
    let taps = 2 * half as usize;
    if phases as usize * taps <= MOST_WEIGHTS {
        let table: Vec<f64> = (0..phases)
            .flat_map(|r| {
                let between = r as f64 / phases as f64;
                (0..taps).map(move |j| weight(between + (half - 1 - j as isize) as f64))
            })
            .collect();
        return (0..n_out as u64)
            .map(|n| {
                let at = n * step; // the output sample's place, in input samples * phases
                let weights = &table[(at % phases) as usize * taps..][..taps];
                mix(input, (at / phases) as isize, half, |j| weights[j])
            })
            .collect();
    }
    (0..n_out)
        .map(|n| {
            let t = n as f64 * ratio;
            let center = t.floor() as isize;
            mix(input, center, half, |j| weight(t - (center - half + 1 + j as isize) as f64))
        })
        .collect()
}

/// A 16-bit mono WAV file at `rate`.
pub fn wav_bytes(samples: &[i16], rate: u32) -> Vec<u8> {
    let data = (samples.len() * 2) as u32;
    let mut out = Vec::with_capacity(44 + data as usize);
    out.extend_from_slice(b"RIFF");
    out.extend_from_slice(&(36 + data).to_le_bytes());
    out.extend_from_slice(b"WAVEfmt ");
    out.extend_from_slice(&16u32.to_le_bytes()); // fmt chunk size
    out.extend_from_slice(&1u16.to_le_bytes()); // PCM
    out.extend_from_slice(&1u16.to_le_bytes()); // mono
    out.extend_from_slice(&rate.to_le_bytes());
    out.extend_from_slice(&(rate * 2).to_le_bytes()); // bytes per second
    out.extend_from_slice(&2u16.to_le_bytes()); // block align
    out.extend_from_slice(&16u16.to_le_bytes()); // bits per sample
    out.extend_from_slice(b"data");
    out.extend_from_slice(&data.to_le_bytes());
    for s in samples {
        out.extend_from_slice(&s.to_le_bytes());
    }
    out
}

/// A 16-bit PCM WAV file as 16 kHz mono (channels mixed, resampled).
pub fn read_wav(bytes: &[u8]) -> Result<Vec<i16>> {
    if bytes.len() < 12 || &bytes[..4] != b"RIFF" || &bytes[8..12] != b"WAVE" {
        return err("not a WAV file");
    }
    let (mut pos, mut format, mut samples) = (12, None, None);
    while pos + 8 <= bytes.len() {
        let id = &bytes[pos..pos + 4];
        let size = u32::from_le_bytes(bytes[pos + 4..pos + 8].try_into().unwrap()) as usize;
        let body = &bytes[pos + 8..(pos + 8 + size).min(bytes.len())];
        if id == b"fmt " && body.len() >= 16 {
            let u16_at = |i: usize| u16::from_le_bytes([body[i], body[i + 1]]);
            let rate = u32::from_le_bytes(body[4..8].try_into().unwrap());
            format = Some((u16_at(0), u16_at(2), rate, u16_at(14)));
        } else if id == b"data" {
            samples = Some(body);
        }
        pos += 8 + size + size % 2;
    }
    let (Some((tag, channels, rate, bits)), Some(data)) = (format, samples) else {
        return err("WAV file without format or data");
    };
    if tag != 1 || bits != 16 || channels == 0 {
        return err(format!("WAV file isn't 16-bit PCM (format {tag}, {bits} bits)"));
    }
    // A broken header's rate would make resampling ask for impossible sizes.
    if rate < LOWEST_RATE {
        return err(format!("WAV file's sample rate ({rate} Hz) isn't a real one"));
    }
    let frames: Vec<f32> = data
        .chunks_exact(2 * channels as usize)
        .map(|frame| {
            let sum: f32 = frame.as_chunks::<2>().0.iter().map(|&s| f32::from(i16::from_le_bytes(s))).sum();
            sum / f32::from(channels)
        })
        .collect();
    Ok(resample(&frames, rate, RATE).into_iter().map(|s| s.round().clamp(-32768.0, 32767.0) as i16).collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// resample as it was, a sine and a cosine per tap: what the weights
    /// worked out ahead must match.
    fn resample_slow(input: &[f32], from: u32, to: u32) -> Vec<f32> {
        let ratio = f64::from(from) / f64::from(to);
        let cutoff = (1.0 / ratio).min(1.0);
        let half = (16.0 * ratio.max(1.0)).ceil() as isize;
        let n_out = (input.len() as f64 / ratio).floor() as usize;
        (0..n_out)
            .map(|n| {
                let t = n as f64 * ratio;
                let center = t.floor() as isize;
                let (mut acc, mut weights) = (0.0, 0.0);
                for k in (center - half + 1).max(0)..=(center + half).min(input.len() as isize - 1) {
                    let x = t - k as f64;
                    let window = 0.5 * (1.0 + (PI * x / half as f64).cos());
                    let w = cutoff * sinc(cutoff * x) * window;
                    acc += w * f64::from(input[k as usize]);
                    weights += w;
                }
                (if weights == 0.0 { 0.0 } else { acc / weights }) as f32
            })
            .collect()
    }

    #[test]
    fn resample_matches_the_slow_way() {
        // A tone plus noise (a fixed pseudo-random sequence).
        let mut seed = 12345u32;
        let signal: Vec<f32> = (0..20_000)
            .map(|i| {
                seed = seed.wrapping_mul(1_103_515_245).wrapping_add(12_345);
                (i as f32 * 0.05).sin() * 800.0 + f32::from((seed >> 16) as u16 % 400) - 200.0
            })
            .collect();
        for from in [48_000, 44_100, 22_050, 8_000, 44_101] {
            let (fast, slow) = (resample(&signal, from, RATE), resample_slow(&signal, from, RATE));
            assert_eq!(fast.len(), slow.len(), "{from}");
            let worst = fast.iter().zip(&slow).map(|(a, b)| (a - b).abs()).fold(0.0, f32::max);
            assert!(worst < 1e-3, "{from} Hz: off by {worst}");
        }
    }

    #[test]
    fn wav_with_a_broken_rate_is_refused() {
        // Rate 1 would ask for 16000 output samples per input one.
        for rate in [0, 1, LOWEST_RATE - 1] {
            let mut wav = wav_bytes(&[0; 100], 16_000);
            wav[24..28].copy_from_slice(&u32::to_le_bytes(rate));
            assert!(read_wav(&wav).unwrap_err().0.contains("sample rate"), "{rate}");
        }
        assert!(resample(&[0.0; 100], 1, RATE).is_empty());
        assert_eq!(read_wav(&wav_bytes(&[5; 100], 16_000)).unwrap(), vec![5; 100]);
        // A high rate only makes less: 768 kHz is a real one.
        assert_eq!(read_wav(&wav_bytes(&[0; 4800], 768_000)).unwrap().len(), 100);
    }
}
