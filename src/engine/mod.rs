pub mod humanizer;
pub mod typer;

use crate::config::AppConfig;

/// Normalizes CRLF (`\r\n`) and lone CR (`\r`) line endings into LF (`\n`).
pub fn normalize_newlines(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut chars = input.chars().peekable();
    while let Some(ch) = chars.next() {
        match ch {
            '\r' => {
                if matches!(chars.peek(), Some('\n')) {
                    chars.next();
                }
                out.push('\n');
            }
            other => out.push(other),
        }
    }
    out
}

#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct TextStats {
    pub chars: usize,
    pub words: usize,
    pub lines: usize,
    pub estimated_seconds: f64,
}

/// Computes character/word/line counts and an approximate typing duration for the UI.
pub fn compute_text_stats(raw_text: &str, cfg: &AppConfig) -> TextStats {
    let normalized = normalize_newlines(raw_text);
    let chars = normalized.chars().count();
    let words = normalized.split_whitespace().count();
    let lines = if normalized.is_empty() {
        0
    } else {
        normalized.bytes().filter(|&b| b == b'\n').count() + 1
    };

    if chars == 0 {
        return TextStats {
            chars,
            words,
            lines,
            estimated_seconds: 0.0,
        };
    }

    let wpm = f64::from(cfg.wpm.clamp(30.0, 140.0));
    let ms_per_char = 60_000.0 / (wpm * 5.0);
    let mut total_ms = f64::from(cfg.initial_delay_ms as u32) + (chars as f64) * ms_per_char;

    for ch in normalized.chars() {
        match ch {
            ' ' => total_ms += 22.0,
            ',' | ';' | ':' => total_ms += 165.0,
            '.' | '!' | '?' => total_ms += 410.0,
            '\n' => total_ms += 430.0,
            _ => {}
        }
    }

    if cfg.thinking_pause_enabled && cfg.thinking_pause_every_words > 0 && words > 0 {
        let pauses = words / cfg.thinking_pause_every_words;
        total_ms += (pauses as f64) * 560.0;
    }

    if cfg.enable_typos && cfg.typo_rate_percent > 0.0 {
        let ascii_letters = normalized
            .chars()
            .filter(|c| c.is_ascii_alphabetic())
            .count();
        let expected_typos = (ascii_letters as f64) * (f64::from(cfg.typo_rate_percent) / 100.0);
        // Wrong char + detection pause (~235 ms) + backspace (~95 ms) + recovery (~95 ms)
        total_ms += expected_typos * (ms_per_char + 425.0);
    }

    TextStats {
        chars,
        words,
        lines,
        estimated_seconds: (total_ms / 1000.0).max(0.0),
    }
}

pub fn format_duration_es(seconds: f64) -> String {
    if !seconds.is_finite() || seconds <= 0.0 {
        return "0 s".to_string();
    }
    let total_secs = seconds.round() as u64;
    let mins = total_secs / 60;
    let secs = total_secs % 60;
    if mins == 0 {
        format!("{secs} s")
    } else {
        format!("{mins} min {secs:02} s")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalize_crlf_and_cr_preserves_spanish_unicode() {
        let raw = "Hola ñandú.\r\n¿Cómo estás?\r¡Bien, pingüino! «ÁÉÍÓÚ»\nLínea final";
        let normalized = normalize_newlines(raw);
        assert_eq!(
            normalized,
            "Hola ñandú.\n¿Cómo estás?\n¡Bien, pingüino! «ÁÉÍÓÚ»\nLínea final"
        );
        assert!(!normalized.contains('\r'));
    }

    #[test]
    fn normalize_empty_and_consecutive_newlines() {
        assert_eq!(normalize_newlines(""), "");
        assert_eq!(normalize_newlines("\r\n\r\n\r\n"), "\n\n\n");
        assert_eq!(normalize_newlines("\r\r\n\n"), "\n\n\n");
    }

    #[test]
    fn text_stats_counts_and_estimates_reasonably() {
        let cfg = AppConfig::default();
        let empty = compute_text_stats("", &cfg);
        assert_eq!(empty.chars, 0);
        assert_eq!(empty.words, 0);
        assert_eq!(empty.lines, 0);
        assert_eq!(empty.estimated_seconds, 0.0);

        let sample = "Hola, mundo.\r\n¿Todo bien?";
        let stats = compute_text_stats(sample, &cfg);
        assert_eq!(stats.lines, 2);
        assert_eq!(stats.words, 4);
        assert_eq!(stats.chars, normalize_newlines(sample).chars().count());
        assert!(stats.estimated_seconds > 1.5);
    }
}
