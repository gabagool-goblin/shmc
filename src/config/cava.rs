//! The `[cava]` settings.

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct CavaConfig {
    pub enabled: bool,
    pub path: String,
    pub framerate: u32,
    /// Audio source; empty = the platform default.
    pub source: String,
    /// Seconds cava keeps capturing when paused or hidden (0 = stop at once).
    pub pause_grace_secs: u64,
    /// "balanced", "smooth", "snappy" or "custom", which reads the five below.
    pub style: String,
    /// cava `smoothing:noise_reduction`.
    pub noise_reduction: i64,
    /// cava `general:autosens`.
    pub autosens: bool,
    /// cava `general:sensitivity`.
    pub sensitivity: i64,
    /// cava `general:lower_cutoff_freq`.
    pub lower_cutoff_hz: i64,
    /// cava `general:higher_cutoff_freq`, above the lower one.
    pub higher_cutoff_hz: i64,
}

pub const CAVA_NOISE_REDUCTION: (i64, i64) = (0, 100);
pub const CAVA_SENSITIVITY: (i64, i64) = (1, 300);
pub const CAVA_LOWER_CUTOFF_HZ: (i64, i64) = (10, 1000);
pub const CAVA_HIGHER_CUTOFF_HZ: (i64, i64) = (1000, 20000);
pub const CAVA_FRAMERATE: (u32, u32) = (1, 120);

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CavaSettings {
    pub noise_reduction: i64,
    pub autosens: bool,
    pub sensitivity: i64,
    pub lower_cutoff_hz: i64,
    pub higher_cutoff_hz: i64,
}

impl CavaConfig {
    pub fn framerate(&self) -> u32 {
        self.framerate.clamp(CAVA_FRAMERATE.0, CAVA_FRAMERATE.1)
    }

    pub fn settings(&self) -> CavaSettings {
        let d = CavaConfig::default();
        let in_range = |v: i64, (lo, hi): (i64, i64), default: i64| {
            if (lo..=hi).contains(&v) {
                v
            } else {
                default
            }
        };
        let custom = self.style == "custom";
        if !custom {
            return CavaSettings {
                noise_reduction: crate::playback::cava::preset_noise_reduction(&self.style),
                autosens: d.autosens,
                sensitivity: d.sensitivity,
                lower_cutoff_hz: d.lower_cutoff_hz,
                higher_cutoff_hz: d.higher_cutoff_hz,
            };
        }
        let mut s = CavaSettings {
            noise_reduction: in_range(
                self.noise_reduction,
                CAVA_NOISE_REDUCTION,
                d.noise_reduction,
            ),
            autosens: self.autosens,
            sensitivity: in_range(self.sensitivity, CAVA_SENSITIVITY, d.sensitivity),
            lower_cutoff_hz: in_range(
                self.lower_cutoff_hz,
                CAVA_LOWER_CUTOFF_HZ,
                d.lower_cutoff_hz,
            ),
            higher_cutoff_hz: in_range(
                self.higher_cutoff_hz,
                CAVA_HIGHER_CUTOFF_HZ,
                d.higher_cutoff_hz,
            ),
        };
        if s.lower_cutoff_hz >= s.higher_cutoff_hz {
            s.lower_cutoff_hz = d.lower_cutoff_hz;
            s.higher_cutoff_hz = d.higher_cutoff_hz;
        }
        s
    }

    /// Names the keys, never the values.
    pub fn problems(&self) -> Vec<String> {
        let mut out = Vec::new();
        if self.framerate() != self.framerate {
            let (lo, hi) = CAVA_FRAMERATE;
            out.push(format!("cava.framerate must be {lo}-{hi}; using {}", self.framerate()));
        }
        if !["balanced", "smooth", "snappy", "custom"].contains(&self.style.as_str()) {
            out.push(
                "cava.style is not balanced, smooth, snappy or custom; using balanced".to_string(),
            );
            return out;
        }
        if self.style != "custom" {
            return out;
        }
        for (key, v, (lo, hi)) in [
            ("cava.noise_reduction", self.noise_reduction, CAVA_NOISE_REDUCTION),
            ("cava.sensitivity", self.sensitivity, CAVA_SENSITIVITY),
            ("cava.lower_cutoff_hz", self.lower_cutoff_hz, CAVA_LOWER_CUTOFF_HZ),
            ("cava.higher_cutoff_hz", self.higher_cutoff_hz, CAVA_HIGHER_CUTOFF_HZ),
        ] {
            if !(lo..=hi).contains(&v) {
                out.push(format!("{key} must be {lo}-{hi}; using the default"));
            }
        }
        // A substituted default never clashes with the other one.
        let both_valid = (CAVA_LOWER_CUTOFF_HZ.0..=CAVA_LOWER_CUTOFF_HZ.1)
            .contains(&self.lower_cutoff_hz)
            && (CAVA_HIGHER_CUTOFF_HZ.0..=CAVA_HIGHER_CUTOFF_HZ.1).contains(&self.higher_cutoff_hz);
        if both_valid && self.lower_cutoff_hz >= self.higher_cutoff_hz {
            out.push(
                "cava.lower_cutoff_hz must be below cava.higher_cutoff_hz; using the defaults"
                    .to_string(),
            );
        }
        out
    }
}

impl Default for CavaConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            path: "cava".into(),
            framerate: 60,
            source: String::new(),
            pause_grace_secs: 30,
            style: "balanced".into(),
            noise_reduction: 77,
            autosens: true,
            sensitivity: 100,
            lower_cutoff_hz: 50,
            higher_cutoff_hz: 10000,
        }
    }
}
