//! One-time codes as authenticator apps make them (RFC 6238).

use std::time::{Duration, SystemTime, UNIX_EPOCH};

use hmac::{Hmac, Mac};
use zeroize::Zeroizing;

use crate::error::{Error, Result};

enum Hash {
    Sha1,
    Sha256,
    Sha512,
}

pub(crate) struct Totp {
    key: Zeroizing<Vec<u8>>,
    hash: Hash,
    digits: u32,
    period: u64,
}

impl Totp {
    /// Reads what sites show when an authenticator is set up: the key alone, or the
    /// whole `otpauth://` address from the QR code.
    pub fn parse(s: &str) -> Result<Self> {
        let s = s.trim();
        let bad = |why: &str| Error::bad(format!("that is not an authenticator key: {why}"));
        let mut out = Self {
            key: Zeroizing::default(),
            hash: Hash::Sha1,
            digits: 6,
            period: 30,
        };
        let mut secret = Zeroizing::new(s.to_string());
        if s.to_ascii_lowercase().starts_with("otpauth:") {
            let u = url::Url::parse(s).map_err(|_| bad("the address cannot be read"))?;
            if u.host_str() != Some("totp") {
                return Err(bad("only time-based codes are supported"));
            }
            secret.clear();
            for (k, v) in u.query_pairs() {
                match &*k {
                    "secret" => *secret = v.into_owned(),
                    "digits" => out.digits = v.parse().map_err(|_| bad("digits"))?,
                    "period" => out.period = v.parse().map_err(|_| bad("period"))?,
                    "algorithm" => {
                        out.hash = match &*v.to_ascii_uppercase() {
                            "SHA1" => Hash::Sha1,
                            "SHA256" => Hash::Sha256,
                            "SHA512" => Hash::Sha512,
                            _ => return Err(bad("unknown algorithm")),
                        }
                    }
                    _ => {}
                }
            }
        }
        if !(6..=8).contains(&out.digits) || !(10..=300).contains(&out.period) {
            return Err(bad("unusual settings"));
        }
        out.key = base32(&secret).ok_or_else(|| bad("it has letters A to Z and digits 2 to 7"))?;
        if out.key.len() < 10 {
            return Err(bad("it is too short"));
        }
        Ok(out)
    }

    fn at(&self, unix: u64) -> String {
        let counter = (unix / self.period).to_be_bytes();
        macro_rules! mac {
            ($h:ty) => {{
                let mut m = Hmac::<$h>::new_from_slice(&self.key).expect("any length works");
                m.update(&counter);
                m.finalize().into_bytes().to_vec()
            }};
        }
        let h = match self.hash {
            Hash::Sha1 => mac!(sha1::Sha1),
            Hash::Sha256 => mac!(sha2::Sha256),
            Hash::Sha512 => mac!(sha2::Sha512),
        };
        let at = usize::from(h[h.len() - 1] & 15);
        let n = u32::from_be_bytes(h[at..at + 4].try_into().expect("four bytes")) & 0x7fff_ffff;
        let width = self.digits as usize;
        format!("{:0width$}", n % 10u32.pow(self.digits))
    }

    /// The current code. Waits for the next one if this one is about to run out.
    pub async fn code(&self) -> String {
        let now = || {
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap_or_default()
        };
        let left = self.period - now().as_secs() % self.period;
        if left <= 3 {
            tokio::time::sleep(Duration::from_secs(left)).await;
        }
        self.at(now().as_secs())
    }
}

/// All ways a site may show this key.
pub(crate) fn spellings(stored: &str) -> Vec<Zeroizing<String>> {
    let mut all = vec![Zeroizing::new(stored.trim().to_string())];
    let mut key = all[0].clone();
    if let Ok(u) = url::Url::parse(stored.trim())
        && let Some((_, v)) = u.query_pairs().find(|(k, _)| k == "secret")
    {
        *key = v.into_owned();
    }
    let upper: Zeroizing<String> = Zeroizing::new(
        key.chars()
            .filter(|c| c.is_ascii_alphanumeric())
            .map(|c| c.to_ascii_uppercase())
            .collect(),
    );
    for sep in ["", " ", "-"] {
        let parts: Vec<&str> = upper
            .as_bytes()
            .chunks(4)
            .map(|c| std::str::from_utf8(c).expect("ascii"))
            .collect();
        let t = Zeroizing::new(parts.join(sep));
        all.push(Zeroizing::new(t.to_ascii_lowercase()));
        all.push(t);
    }
    all
}

fn base32(s: &str) -> Option<Zeroizing<Vec<u8>>> {
    let mut out = Zeroizing::new(Vec::new());
    let (mut bits, mut n) = (0u32, 0);
    for c in s.chars().filter(|c| !matches!(c, ' ' | '-' | '=')) {
        let v = match c.to_ascii_uppercase() {
            c @ 'A'..='Z' => c as u32 - 'A' as u32,
            c @ '2'..='7' => c as u32 - '2' as u32 + 26,
            _ => return None,
        };
        bits = (bits << 5 | v) & 0xfff;
        n += 5;
        if n >= 8 {
            n -= 8;
            out.push((bits >> n) as u8);
        }
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_key_is_known_in_every_way_it_is_written() {
        for stored in [
            "gezd gnbv gy3t qojq",
            "GEZDGNBVGY3TQOJQ",
            "otpauth://totp/x?secret=GEZDGNBVGY3TQOJQ&issuer=y",
        ] {
            let all: Vec<String> = spellings(stored).iter().map(|s| s.to_string()).collect();
            for shown in [
                stored,
                "GEZDGNBVGY3TQOJQ",
                "gezdgnbvgy3tqojq",
                "GEZD GNBV GY3T QOJQ",
                "gezd-gnbv-gy3t-qojq",
            ] {
                assert!(all.iter().any(|s| s == shown), "{stored}: {shown}");
            }
        }
    }

    #[test]
    fn codes_match_the_standard() {
        // RFC 6238, appendix B.
        let sha1 = "GEZDGNBVGY3TQOJQGEZDGNBVGY3TQOJQ";
        let sha256 = "GEZDGNBVGY3TQOJQGEZDGNBVGY3TQOJQGEZDGNBVGY3TQOJQGEZA";
        let uri = |s: &str, a: &str| {
            format!("otpauth://totp/x?secret={s}&digits=8&algorithm={a}&issuer=y")
        };
        for (t, a, b) in [
            (59, "94287082", "46119246"),
            (1_111_111_109, "07081804", "68084774"),
            (20_000_000_000, "65353130", "77737706"),
        ] {
            assert_eq!(Totp::parse(&uri(sha1, "SHA1")).unwrap().at(t), a);
            assert_eq!(Totp::parse(&uri(sha256, "SHA256")).unwrap().at(t), b);
        }
        let plain = Totp::parse(" gezd gnbv gy3t qojq gezd gnbv gy3t qojq ").unwrap();
        assert_eq!(plain.at(59), "287082");
        for wrong in [
            "",
            "hunter2!",
            "ABCD",
            "otpauth://hotp/x?secret=GEZDGNBVGY3TQOJQ",
        ] {
            assert!(Totp::parse(wrong).is_err(), "{wrong}");
        }
    }
}
