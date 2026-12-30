//! What the models of the large providers cost, as of December 2026. Nobody tells a program,
//! so the amounts are only shown as approximate, and not at all for a model that is not here.

use airlock_core::vault::providers::Wire;

use crate::wire::{Usage, home};

pub struct Known {
    id: &'static str,
    pub name: &'static str,
    /// Dollars for a million tokens: read, read again, kept, written.
    price: [f64; 4],
    pub window: Option<u64>,
    pub output: Option<u64>,
}

const fn k(id: &'static str, name: &'static str, price: [f64; 4]) -> Known {
    Known {
        id,
        name,
        price,
        window: None,
        output: None,
    }
}

const fn gpt(id: &'static str, name: &'static str, price: [f64; 4]) -> Known {
    Known {
        window: Some(1_050_000),
        output: Some(128_000),
        ..k(id, name, price)
    }
}

/// A longer id before a shorter one that it begins with.
static KNOWN: &[Known] = &[
    k(
        "claude-fable-5-2",
        "Claude Fable 5.2",
        [8.0, 0.2, 10.0, 40.0],
    ),
    k(
        "claude-fable-5-1",
        "Claude Fable 5.1",
        [10.0, 0.25, 12.5, 50.0],
    ),
    k("claude-fable-5", "Claude Fable 5", [10.0, 1.0, 12.5, 50.0]),
    k("claude-opus-5-6", "Claude Opus 5.6", [4.0, 0.2, 5.0, 20.0]),
    k("claude-opus-5-5", "Claude Opus 5.5", [4.0, 0.2, 5.0, 20.0]),
    k("claude-opus-5", "Claude Opus 5", [5.0, 0.5, 6.25, 25.0]),
    k("claude-opus-4-8", "Claude Opus 4.8", [5.0, 0.5, 6.25, 25.0]),
    k("claude-opus-4-7", "Claude Opus 4.7", [5.0, 0.5, 6.25, 25.0]),
    k("claude-opus-4-6", "Claude Opus 4.6", [5.0, 0.5, 6.25, 25.0]),
    k(
        "claude-sonnet-5-6",
        "Claude Sonnet 5.6",
        [2.0, 0.1, 2.5, 10.0],
    ),
    k(
        "claude-sonnet-5-5",
        "Claude Sonnet 5.5",
        [2.0, 0.1, 2.5, 10.0],
    ),
    k("claude-sonnet-5", "Claude Sonnet 5", [2.0, 0.2, 2.5, 10.0]),
    k(
        "claude-sonnet-4-6",
        "Claude Sonnet 4.6",
        [3.0, 0.3, 3.75, 15.0],
    ),
    k(
        "claude-haiku-5-5",
        "Claude Haiku 5.5",
        [0.1, 0.01, 0.125, 0.5],
    ),
    k(
        "claude-haiku-4-5",
        "Claude Haiku 4.5",
        [1.0, 0.1, 1.25, 5.0],
    ),
    gpt("gpt-6.3-astra", "GPT-6.3 Astra", [8.0, 0.4, 10.0, 40.0]),
    gpt("gpt-6.2-astra", "GPT-6.2 Astra", [8.0, 0.4, 10.0, 40.0]),
    gpt("gpt-6-astra", "GPT-6 Astra", [10.0, 1.0, 12.5, 50.0]),
    gpt("gpt-6.2-sol", "GPT-6.2 Sol", [2.0, 0.1, 2.5, 10.0]),
    gpt("gpt-6.1-sol", "GPT-6.1 Sol", [2.0, 0.1, 2.5, 10.0]),
    gpt("gpt-6-sol", "GPT-6 Sol", [2.0, 0.2, 2.5, 10.0]),
    gpt("gpt-6.1-terra", "GPT-6.1 Terra", [1.0, 0.05, 1.25, 5.0]),
    gpt("gpt-6-luna", "GPT-6 Luna", [0.1, 0.01, 0.125, 0.5]),
    k("gemini-4-carbon", "Gemini 4 Carbon", [4.0, 0.2, 4.0, 20.0]),
    k("gemini-4-neon", "Gemini 4 Neon", [3.0, 0.15, 3.0, 15.0]),
    k("gemini-helium", "Gemini Helium", [1.5, 0.075, 1.5, 7.5]),
];

/// Also finds a model with a date behind its name, but not a variant of it.
pub fn known(id: &str) -> Option<&'static Known> {
    KNOWN.iter().find(|k| {
        let rest = id.strip_prefix(k.id);
        rest.is_some_and(|r| {
            r.is_empty()
                || r.strip_prefix('-').is_some_and(|d| {
                    d.len() >= 8 && d.bytes().all(|b| b.is_ascii_digit() || b == b'-')
                })
        })
    })
}

/// Dollars for a million tokens that a model reads and writes, if they are known.
pub fn per_million(wire: Wire, url: &str, model: &str) -> Option<(f64, f64)> {
    let k = known(model).filter(|_| home(wire) == Some(url))?;
    Some((k.price[0], k.price[3]))
}

/// What an answer cost in dollars, if that is known.
pub fn cost(wire: Wire, url: &str, model: &str, u: Usage) -> Option<f64> {
    // Others may sell the same model for something else.
    if home(wire) != Some(url) {
        return None;
    }
    let mut p = known(model)?.price;
    if model.starts_with("claude-haiku-5-5") && u.read() > 100_000 {
        p = p.map(|p| p * 5.0);
    }
    if model.starts_with("gpt-6") && u.read() > 272_000 {
        p = [p[0] * 2.0, p[1] * 2.0, p[2] * 2.0, p[3] * 1.5];
    }
    let n = [u.input, u.cached, u.written, u.output];
    Some(n.iter().zip(p).map(|(n, p)| *n as f64 * p / 1e6).sum())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_price_is_only_known_for_the_model_itself_at_its_maker() {
        let u = Usage {
            input: 1_000_000,
            cached: 0,
            written: 0,
            output: 100_000,
        };
        let at = |url, m| cost(Wire::Anthropic, url, m, u);
        let home = "https://api.anthropic.com";
        assert_eq!(at(home, "claude-sonnet-5-6"), Some(3.0));
        assert_eq!(at(home, "claude-sonnet-4-6-20260101"), Some(4.5));
        assert_eq!(at(home, "claude-sonnet-5-9"), None);
        assert_eq!(at("https://ai.example", "claude-sonnet-5-6"), None);
        assert_eq!(at(home, "claude-haiku-5-5"), Some(0.75));
        let list = |url| per_million(Wire::Anthropic, url, "claude-sonnet-5-6");
        assert_eq!(
            (list(home), list("https://ai.example")),
            (Some((2.0, 10.0)), None)
        );
    }
}
