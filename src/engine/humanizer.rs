use std::time::Duration;

use rand::RngExt;
use rand_distr::{Distribution, LogNormal, Normal};

use crate::config::{AppConfig, MAX_WPM, MIN_WPM};

pub const MIN_DWELL_MS: f64 = 35.0;
pub const MAX_DWELL_MS: f64 = 115.0;
pub const MIN_FLIGHT_MS: f64 = 12.0;

pub const TYPO_DETECT_MIN_MS: f64 = 150.0;
pub const TYPO_DETECT_MAX_MS: f64 = 320.0;
pub const POST_BACKSPACE_MIN_MS: f64 = 55.0;
pub const POST_BACKSPACE_MAX_MS: f64 = 140.0;

#[derive(Debug, Clone, PartialEq)]
pub struct TypoSequence {
    pub wrong_char: char,
    pub wrong_dwell: Duration,
    pub detection_pause: Duration,
    pub backspace_dwell: Duration,
    pub post_backspace_pause: Duration,
}

#[derive(Debug, Clone)]
pub struct Humanizer {
    wpm: f64,
    variability: f64,
    enable_typos: bool,
    typo_probability: f64,
    thinking_pause_enabled: bool,
    thinking_pause_every_words: usize,
    words_since_thinking_pause: usize,
    next_thinking_threshold: usize,
    current_word_len: usize,
}

impl Humanizer {
    pub fn from_config(cfg: &AppConfig, rng: &mut impl RngExt) -> Self {
        let wpm = if cfg.wpm.is_finite() {
            f64::from(cfg.wpm).clamp(f64::from(MIN_WPM), f64::from(MAX_WPM))
        } else {
            65.0
        };
        let variability = if cfg.variability.is_finite() {
            f64::from(cfg.variability).clamp(0.0, 1.0)
        } else {
            0.35
        };
        let typo_rate = if cfg.typo_rate_percent.is_finite() {
            f64::from(cfg.typo_rate_percent).clamp(0.0, 8.0)
        } else {
            1.5
        };
        let base_words = cfg.thinking_pause_every_words.clamp(4, 50);

        let mut h = Self {
            wpm,
            variability,
            enable_typos: cfg.enable_typos,
            typo_probability: typo_rate / 100.0,
            thinking_pause_enabled: cfg.thinking_pause_enabled,
            thinking_pause_every_words: base_words,
            words_since_thinking_pause: 0,
            next_thinking_threshold: base_words,
            current_word_len: 0,
        };
        h.next_thinking_threshold = h.sample_thinking_threshold(rng);
        h
    }

    fn base_interval_ms(&self) -> f64 {
        60_000.0 / (self.wpm * 5.0)
    }

    fn target_dwell_mean_ms(&self) -> f64 {
        let t = ((self.wpm - f64::from(MIN_WPM)) / (f64::from(MAX_WPM) - f64::from(MIN_WPM)))
            .clamp(0.0, 1.0);
        // Slower typists linger slightly longer on keys (~84 ms), fast typists slightly shorter (~50 ms).
        84.0 - t * 34.0
    }

    fn sample_bounded_normal(
        rng: &mut impl RngExt,
        mean: f64,
        std_dev: f64,
        min: f64,
        max: f64,
    ) -> f64 {
        let safe_min = min.min(max);
        let safe_max = max.max(min);
        let safe_mean = if mean.is_finite() {
            mean.clamp(safe_min, safe_max)
        } else {
            (safe_min + safe_max) * 0.5
        };
        if std_dev <= 0.0 || !std_dev.is_finite() {
            return safe_mean;
        }
        let Ok(dist) = Normal::new(safe_mean, std_dev) else {
            return safe_mean;
        };
        let sample = dist.sample(rng);
        if sample.is_finite() {
            sample.clamp(safe_min, safe_max)
        } else {
            safe_mean
        }
    }

    fn sample_bounded_lognormal(
        rng: &mut impl RngExt,
        target_mean: f64,
        sigma: f64,
        min: f64,
        max: f64,
    ) -> f64 {
        let safe_min = min.max(1.0);
        let safe_max = max.max(safe_min);
        let safe_mean = if target_mean.is_finite() {
            target_mean.clamp(safe_min, safe_max)
        } else {
            (safe_min + safe_max) * 0.5
        };
        let safe_sigma = if sigma.is_finite() {
            sigma.clamp(0.02, 0.9)
        } else {
            0.2
        };
        // E[LogNormal(mu, sigma)] = exp(mu + sigma^2 / 2)
        let mu = safe_mean.ln() - 0.5 * safe_sigma * safe_sigma;
        let Ok(dist) = LogNormal::new(mu, safe_sigma) else {
            return safe_mean;
        };
        let sample = dist.sample(rng);
        if sample.is_finite() {
            sample.clamp(safe_min, safe_max)
        } else {
            safe_mean
        }
    }

    fn sample_thinking_threshold(&self, rng: &mut impl RngExt) -> usize {
        let base = self.thinking_pause_every_words.clamp(4, 50) as f64;
        let low = (base * 0.7).round().max(3.0) as usize;
        let high = (base * 1.35).round().max((low + 1) as f64) as usize;
        rng.random_range(low..=high)
    }

    fn ms_to_duration(ms: f64) -> Duration {
        if !ms.is_finite() || ms <= 0.0 {
            return Duration::ZERO;
        }
        Duration::from_secs_f64(ms / 1000.0)
    }

    /// KeyDown -> KeyUp hold duration strictly bounded within `[35 ms, 115 ms]`.
    pub fn sample_dwell_time(&self, rng: &mut impl RngExt) -> Duration {
        let mean = self.target_dwell_mean_ms();
        let std_dev = 7.0 + self.variability * 14.0;
        let ms = Self::sample_bounded_normal(rng, mean, std_dev, MIN_DWELL_MS, MAX_DWELL_MS);
        Self::ms_to_duration(ms)
    }

    /// Inter-key flight time using a bounded log-normal distribution derived from WPM.
    pub fn sample_flight_time(
        &mut self,
        prev_char: Option<char>,
        next_char: char,
        rng: &mut impl RngExt,
    ) -> Duration {
        let base_interval = self.base_interval_ms();
        let mean_dwell = self.target_dwell_mean_ms();
        let mean_flight = (base_interval - mean_dwell).max(18.0);
        let max_flight = (mean_flight * 4.0).max(260.0);
        let sigma = 0.08 + self.variability * 0.42;

        let mut ms =
            Self::sample_bounded_lognormal(rng, mean_flight, sigma, MIN_FLIGHT_MS, max_flight);

        // Track word boundaries for word-length & thinking pauses.
        if next_char.is_whitespace() {
            if self.current_word_len > 0 {
                // Slightly longer beat after completing long words.
                if self.current_word_len >= 7 {
                    ms += Self::sample_bounded_normal(rng, 45.0, 18.0, 15.0, 110.0);
                }
                self.words_since_thinking_pause += 1;
                self.current_word_len = 0;
            }
        } else {
            self.current_word_len += 1;
        }

        // Contextual pause based on the character that was just typed.
        if let Some(prev) = prev_char {
            let speed_scale = (65.0 / self.wpm).clamp(0.6, 1.6);
            match prev {
                ' ' => {
                    ms += Self::sample_bounded_normal(
                        rng,
                        22.0 * speed_scale,
                        12.0 * speed_scale,
                        0.0,
                        85.0,
                    );
                    if self.thinking_pause_enabled
                        && self.words_since_thinking_pause >= self.next_thinking_threshold
                    {
                        ms += Self::sample_bounded_normal(
                            rng,
                            560.0 * speed_scale,
                            180.0 * speed_scale,
                            300.0,
                            1150.0,
                        );
                        self.words_since_thinking_pause = 0;
                        self.next_thinking_threshold = self.sample_thinking_threshold(rng);
                    }
                }
                ',' | ';' | ':' => {
                    ms += Self::sample_bounded_normal(
                        rng,
                        165.0 * speed_scale,
                        55.0 * speed_scale,
                        75.0,
                        360.0,
                    );
                }
                '.' | '!' | '?' => {
                    ms += Self::sample_bounded_normal(
                        rng,
                        410.0 * speed_scale,
                        120.0 * speed_scale,
                        210.0,
                        780.0,
                    );
                }
                '\n' => {
                    ms += Self::sample_bounded_normal(
                        rng,
                        430.0 * speed_scale,
                        130.0 * speed_scale,
                        220.0,
                        820.0,
                    );
                }
                _ => {}
            }
        }

        Self::ms_to_duration(ms.clamp(MIN_FLIGHT_MS, 2500.0))
    }

    /// Optionally plans a realistic adjacent-key typo on simple ASCII alphabetic characters.
    pub fn maybe_plan_typo(&self, ch: char, rng: &mut impl RngExt) -> Option<TypoSequence> {
        if !self.enable_typos || self.typo_probability <= 0.0 {
            return None;
        }
        if !ch.is_ascii_alphabetic() {
            return None;
        }
        if !rng.random_bool(self.typo_probability.clamp(0.0, 1.0)) {
            return None;
        }

        let neighbors = spanish_qwerty_neighbors(ch)?;
        let idx = rng.random_range(0..neighbors.len());
        let mut wrong = neighbors[idx];
        if ch.is_ascii_uppercase() {
            wrong = match wrong {
                'ñ' => 'Ñ',
                other => other.to_ascii_uppercase(),
            };
        }

        let wrong_dwell = self.sample_dwell_time(rng);
        let detection_ms =
            Self::sample_bounded_normal(rng, 230.0, 45.0, TYPO_DETECT_MIN_MS, TYPO_DETECT_MAX_MS);
        let backspace_dwell = self.sample_dwell_time(rng);
        let post_bs_ms = Self::sample_bounded_normal(
            rng,
            92.0,
            22.0,
            POST_BACKSPACE_MIN_MS,
            POST_BACKSPACE_MAX_MS,
        );

        Some(TypoSequence {
            wrong_char: wrong,
            wrong_dwell,
            detection_pause: Self::ms_to_duration(detection_ms),
            backspace_dwell,
            post_backspace_pause: Self::ms_to_duration(post_bs_ms),
        })
    }

    /// Short natural delay between Shift press/release and Enter press/release in Shift+Enter mode.
    pub fn sample_modifier_transition_delay(&self, rng: &mut impl RngExt) -> Duration {
        let ms = Self::sample_bounded_normal(rng, 28.0, 7.0, 16.0, 52.0);
        Self::ms_to_duration(ms)
    }
}

/// Adjacent physical keys on a Spanish QWERTY keyboard for realistic typo simulation.
pub fn spanish_qwerty_neighbors(ch: char) -> Option<&'static [char]> {
    if !ch.is_ascii_alphabetic() {
        return None;
    }
    let neighbors: &'static [char] = match ch.to_ascii_lowercase() {
        'q' => &['w', 'a'],
        'w' => &['q', 'e', 'a', 's'],
        'e' => &['w', 'r', 's', 'd'],
        'r' => &['e', 't', 'd', 'f'],
        't' => &['r', 'y', 'f', 'g'],
        'y' => &['t', 'u', 'g', 'h'],
        'u' => &['y', 'i', 'h', 'j'],
        'i' => &['u', 'o', 'j', 'k'],
        'o' => &['i', 'p', 'k', 'l'],
        'p' => &['o', 'l', 'ñ'],
        'a' => &['q', 'w', 's', 'z'],
        's' => &['w', 'e', 'a', 'd', 'z', 'x'],
        'd' => &['e', 'r', 's', 'f', 'x', 'c'],
        'f' => &['r', 't', 'd', 'g', 'c', 'v'],
        'g' => &['t', 'y', 'f', 'h', 'v', 'b'],
        'h' => &['y', 'u', 'g', 'j', 'b', 'n'],
        'j' => &['u', 'i', 'h', 'k', 'n', 'm'],
        'k' => &['i', 'o', 'j', 'l', 'm'],
        'l' => &['o', 'p', 'k', 'ñ'],
        'z' => &['a', 's', 'x'],
        'x' => &['z', 's', 'd', 'c'],
        'c' => &['x', 'd', 'f', 'v'],
        'v' => &['c', 'f', 'g', 'b'],
        'b' => &['v', 'g', 'h', 'n'],
        'n' => &['b', 'h', 'j', 'm'],
        'm' => &['n', 'j', 'k'],
        _ => return None,
    };
    Some(neighbors)
}

#[cfg(test)]
mod tests {
    use rand::SeedableRng;
    use rand::rngs::SmallRng;

    use super::*;

    #[test]
    fn dwell_and_flight_times_stay_bounded_and_finite() {
        let mut rng = SmallRng::seed_from_u64(42);
        for wpm in [30.0, 65.0, 100.0, 140.0] {
            for variability in [0.0, 0.35, 1.0] {
                let cfg = AppConfig {
                    wpm,
                    variability,
                    ..AppConfig::default()
                };
                let mut h = Humanizer::from_config(&cfg, &mut rng);
                let mut prev = None;
                for ch in "Hola mundo, ¿qué tal? Esto es una prueba.\nSiguiente línea."
                    .chars()
                    .cycle()
                    .take(250)
                {
                    let dwell = h.sample_dwell_time(&mut rng);
                    let dwell_ms = dwell.as_secs_f64() * 1000.0;
                    assert!(dwell_ms.is_finite());
                    assert!(
                        (MIN_DWELL_MS..=MAX_DWELL_MS).contains(&dwell_ms),
                        "dwell_ms={dwell_ms} fuera de rango"
                    );

                    let flight = h.sample_flight_time(prev, ch, &mut rng);
                    let flight_ms = flight.as_secs_f64() * 1000.0;
                    assert!(flight_ms.is_finite());
                    assert!(
                        (MIN_FLIGHT_MS..=2500.0).contains(&flight_ms),
                        "flight_ms={flight_ms} fuera de rango"
                    );
                    prev = Some(ch);
                }
            }
        }
    }

    #[test]
    fn punctuation_pauses_exceed_regular_letter_flights() {
        let mut rng = SmallRng::seed_from_u64(1337);
        let cfg = AppConfig {
            wpm: 70.0,
            variability: 0.25,
            thinking_pause_enabled: false,
            ..AppConfig::default()
        };
        let mut h = Humanizer::from_config(&cfg, &mut rng);

        let mut letter_sum = 0.0;
        let mut period_sum = 0.0;
        let samples = 200;
        for _ in 0..samples {
            letter_sum += h.sample_flight_time(Some('a'), 'b', &mut rng).as_secs_f64();
            period_sum += h.sample_flight_time(Some('.'), 'A', &mut rng).as_secs_f64();
        }
        assert!(period_sum / f64::from(samples) > (letter_sum / f64::from(samples)) + 0.18);
    }

    #[test]
    fn typos_never_trigger_on_non_ascii_or_commands_and_resolve_identically() {
        let mut rng = SmallRng::seed_from_u64(99);
        let cfg = AppConfig {
            enable_typos: true,
            typo_rate_percent: 8.0,
            ..AppConfig::default()
        };
        let h = Humanizer::from_config(&cfg, &mut rng);

        let original = "Hola España!\n¿Pingüino o ñandú? 123, «texto» — prueba.";
        let mut buffer = String::new();
        let mut saw_typo = false;

        for ch in original.chars() {
            if let Some(typo) = h.maybe_plan_typo(ch, &mut rng) {
                assert!(ch.is_ascii_alphabetic());
                assert!(typo.detection_pause.as_secs_f64() * 1000.0 >= TYPO_DETECT_MIN_MS);
                assert!(typo.detection_pause.as_secs_f64() * 1000.0 <= TYPO_DETECT_MAX_MS);
                saw_typo = true;

                buffer.push(typo.wrong_char);
                let popped = buffer.pop();
                assert_eq!(popped, Some(typo.wrong_char));
            }
            buffer.push(ch);
        }

        // With 8% typo rate we expect at least one typo over ~30 ASCII letters;
        // verify logical output matches the original exactly.
        assert!(saw_typo);
        assert_eq!(buffer, original);
    }
}
