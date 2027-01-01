//! Dispersion: the index of refraction by wavelength from an Abbe number, and the wavelengths a path can take.
//!
//! A path through a dispersive dielectric keeps one wavelength from there on. The index follows Cauchy's formula with
//! the material's own index at the d line. The three colour responses are fitted to what the reference's renderer shows
//! through a prism of known angle (measured 01/01/2027); each adds up to one, so white light stays white.

use glam::Vec3;
use std::sync::LazyLock;

/// The Fraunhofer lines of the Abbe number, in micrometres: d, F and C.
const D: f32 = 0.58756;
const F: f32 = 0.48613;
const C: f32 = 0.65627;

const FIRST: f32 = 0.380;
const STEP: f32 = 0.001;
const COUNT: usize = 400;

/// The index of refraction at a wavelength (micrometres) for an index at the d line and an Abbe number; an Abbe number
/// or wavelength of 0 means no dispersion.
pub fn ior_at(ior: f32, abbe: f32, wave: f32) -> f32 {
    if abbe <= 0.0 || wave <= 0.0 {
        return ior;
    }
    let inv = |l: f32| 1.0 / (l * l);
    let b = (ior - 1.0) / (abbe * (inv(F) - inv(C)));
    (ior + b * (inv(wave) - inv(D))).max(1.0001)
}

struct Spectrum {
    /// The chance of each step of the spectrum, summed up to and with it.
    cdf: [f32; COUNT],
    /// What a path of that wavelength carries of red, green and blue: 1 each on average.
    weight: [Vec3; COUNT],
}

static SPECTRUM: LazyLock<Spectrum> = LazyLock::new(|| {
    let bell = |l: f32, peak: f32, below: f32, above: f32| {
        let x = (l - peak) / if l < peak { below } else { above };
        (-0.5 * x * x).exp()
    };
    let mut r = [Vec3::ZERO; COUNT];
    let mut sum = Vec3::ZERO;
    for (i, v) in r.iter_mut().enumerate() {
        let l = FIRST + STEP * (i as f32 + 0.5);
        // Red has a second, small response at the violet end.
        *v = Vec3::new(bell(l, 0.604, 0.034, 0.029) + 0.07 * bell(l, 0.435, 0.022, 0.022), bell(l, 0.541, 0.032, 0.0355), bell(l, 0.4535, 0.0245, 0.0245));
        sum += *v;
    }
    let mut s = Spectrum { cdf: [0.0; COUNT], weight: [Vec3::ZERO; COUNT] };
    let mut run = 0.0;
    for i in 0..COUNT {
        let c = r[i] / sum;
        let p = c.element_sum() / 3.0;
        run += p;
        s.cdf[i] = run;
        s.weight[i] = c / p.max(1e-20);
    }
    s
});

/// A wavelength (micrometres) picked by `u`, and the colour a path of it carries.
pub fn sample(u: f32) -> (f32, Vec3) {
    let s = &*SPECTRUM;
    let i = s.cdf.partition_point(|&c| c <= u).min(COUNT - 1);
    let below = if i > 0 { s.cdf[i - 1] } else { 0.0 };
    let inside = ((u - below) / (s.cdf[i] - below).max(1e-20)).clamp(0.0, 1.0);
    (FIRST + STEP * (i as f32 + inside), s.weight[i])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn white_light_stays_white() {
        let n = 20000;
        let sum: Vec3 = (0..n).map(|i| sample((i as f32 + 0.5) / n as f32).1).sum();
        assert!((sum / n as f32 - Vec3::ONE).abs().max_element() < 2e-3, "{sum}");
    }

    #[test]
    fn the_index_gives_back_its_abbe_number() {
        let n = |l| ior_at(1.5, 20.0, l);
        assert!(((n(D) - 1.0) / (n(F) - n(C)) - 20.0).abs() < 0.05);
        assert!(n(0.42) > n(0.65), "blue bends more than red");
        assert_eq!(ior_at(1.5, 0.0, 0.42), 1.5);
    }
}
