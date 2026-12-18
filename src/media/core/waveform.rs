pub const WAVEFORM_BINS: usize = 64;

const WAVEFORM_FLOOR: f64 = 0.01;

pub fn compute_waveform(samples: &[f32], bins: usize) -> Vec<u8> {
    if samples.is_empty() {
        return vec![0; bins];
    }
    let len = samples.len() as u128;
    let rms: Vec<f64> = (0..bins as u128)
        .map(|bin| {
            let start = (bin * len / bins as u128) as usize;
            let end = ((bin + 1) * len / bins as u128) as usize;
            let slice = &samples[start..end.max(start + 1)];
            let sum: f64 = slice
                .iter()
                .filter(|s| s.is_finite())
                .map(|&s| f64::from(s) * f64::from(s))
                .sum();
            (sum / slice.len() as f64).sqrt()
        })
        .collect();
    let loudest = rms.iter().copied().fold(WAVEFORM_FLOOR, f64::max);
    rms.iter()
        .map(|r| (r / loudest * 100.0).round().min(100.0) as u8)
        .collect()
}
