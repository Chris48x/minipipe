// Music vs speech: spectral flatness (geometric mean / arithmetic mean of bin powers).
// Measured against real audio on Chris's machine (see the v3 log): speech is strongly
// harmonic and scores very low, ~0.001–0.02. Music carries percussion, cymbals and
// broadband mixing, which spreads the bins and scores higher, ~0.05–0.2. So HIGH flatness
// means music here, and the gate in main.rs fires above 0.05.
// An earlier version of this comment had it backwards; the behaviour was always the
// latter, and MUSIC_MAX below was dead code disagreeing with it.
// Per-frame: 1024-sample Hann window (64 ms), 512 hop; frames below an energy gate are
// skipped so silence doesn't poison the average.

const N: usize = 1024;
const HOP: usize = 512;
/// Music scores ABOVE this; the caller in main.rs is what applies it.
pub const MUSIC_MIN: f32 = 0.05;

/// Mean spectral flatness over the energetic frames of 16 kHz mono pcm.
/// `gate`: minimum frame RMS to count (silence/hum shouldn't poison the average);
/// frames are weighted by their energy, so loud tonal music dominates the result.
/// Low (~0.001–0.02) = speech; high (~0.05–0.2) = music.
/// Returns 0.0 when there are no frames above the energy gate, i.e. effectively silence —
/// it must stay below MUSIC_MIN so quiet audio isn't discarded as music.
pub fn mean_flatness(pcm: &[f32], gate: f32) -> f32 {
    if pcm.len() < N { return 0.0; }
    let win: Vec<f32> = (0..N).map(|i| 0.5 - 0.5 * (2.0 * std::f32::consts::PI * i as f32 / (N - 1) as f32).cos()).collect();
    let mut re = vec![0f32; N];
    let mut im = vec![0f32; N];
    let mut wsum = 0f64;
    let mut acc = 0f64;
    let mut pos = 0usize;
    while pos + N <= pcm.len() {
        for i in 0..N { re[i] = pcm[pos + i] * win[i]; im[i] = 0.0; }
        let rms = (re.iter().map(|x| x * x).sum::<f32>() / N as f32).sqrt();
        if rms >= gate {
            fft(&mut re, &mut im);
            // flatness over bins 10..N/2 — i.e. above ~150 Hz: room hum and mains noise live
            // below that and are ultra-tonal, which would otherwise dominate everything
            let mut logsum = 0f64;
            let mut sum = 0f64;
            let mut cnt = 0usize;
            for k in 10..N / 2 {
                let p = (re[k] * re[k] + im[k] * im[k]) as f64 + 1e-12;
                logsum += p.ln();
                sum += p;
                cnt += 1;
            }
            if cnt > 0 {
                let geo = (logsum / cnt as f64).exp();
                let ari = sum / cnt as f64;
                if ari > 0.0 {
                    let flat = (geo / ari) as f64;
                    let w = (rms * rms) as f64; // energy-weighted: loud tonal frames decide
                    acc += flat * w;
                    wsum += w;
                }
            }
        }
        pos += HOP;
    }
    if wsum <= 0.0 { return 0.0; }
    (acc / wsum) as f32
}

/// In-place iterative radix-2 Cooley–Tukey.
fn fft(re: &mut [f32], im: &mut [f32]) {
    let n = re.len();
    let mut j = 0usize;
    for i in 1..n {
        let mut bit = n >> 1;
        while j & bit != 0 { j ^= bit; bit >>= 1; }
        j |= bit;
        if i < j { re.swap(i, j); im.swap(i, j); }
    }
    let mut len = 2;
    while len <= n {
        let ang = -2.0 * std::f32::consts::PI / len as f32;
        let (wr, wi) = (ang.cos(), ang.sin());
        let mut i = 0;
        while i < n {
            let (mut cr, mut ci) = (1.0f32, 0.0f32);
            for k in i..i + len / 2 {
                let (ar, ai) = (re[k], im[k]);
                let (br, bi) = (re[k + len / 2] * cr - im[k + len / 2] * ci,
                                re[k + len / 2] * ci + im[k + len / 2] * cr);
                re[k] = ar + br; im[k] = ai + bi;
                re[k + len / 2] = ar - br; im[k + len / 2] = ai - bi;
                let ncr = cr * wr - ci * wi;
                ci = cr * wi + ci * wr;
                cr = ncr;
            }
            i += len;
        }
        len <<= 1;
    }
}