//! Which hosts belong to an account.

use std::net::IpAddr;

use crate::{Error, Result};

/// The site a host belongs to: its registrable domain, or the host itself when it
/// has none (`localhost`, IP addresses).
pub fn site_of(host: &str) -> String {
    let host = clean(host);
    if host.parse::<IpAddr>().is_ok() {
        return host;
    }
    psl::domain_str(&host).map_or(host.clone(), str::to_string)
}

/// Checks a site given by the user and returns its canonical form.
pub fn parse_site(raw: &str) -> Result<String> {
    let bad = |why: &str| Error::BadSite(raw.to_string(), why.to_string());
    let raw_host = raw.trim().trim_start_matches("*.");
    let with_scheme = if raw_host.contains("://") {
        raw_host.to_string()
    } else {
        format!("https://{raw_host}")
    };
    let host = url::Url::parse(&with_scheme)
        .ok()
        .and_then(|u| u.host_str().map(clean))
        .ok_or_else(|| bad("not a host name"))?;
    // `co.uk` or `github.io` would cover sites of unrelated owners.
    let owned =
        host == "localhost" || host.parse::<IpAddr>().is_ok() || psl::domain_str(&host).is_some();
    if !owned {
        return Err(bad("covers sites that belong to different owners"));
    }
    Ok(host)
}

/// Whether `host` is one of `sites` or a subdomain of one.
pub fn covers(sites: &[String], host: &str) -> bool {
    let host = clean(host);
    sites.iter().any(|s| {
        host == *s
            || host
                .strip_suffix(s.as_str())
                .is_some_and(|rest| rest.ends_with('.') && s.parse::<IpAddr>().is_err())
    })
}

fn clean(host: &str) -> String {
    host.trim_matches(['[', ']'])
        .trim_matches('.')
        .to_ascii_lowercase()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sites_follow_ownership() {
        assert_eq!(site_of("mail.google.co.uk"), "google.co.uk");
        assert_eq!(site_of("me.github.io"), "me.github.io");
        assert_eq!(site_of("App.LocalHost"), "app.localhost");
        assert_eq!(site_of("127.0.0.1"), "127.0.0.1");
        for ok in ["GitHub.com", "https://github.com/login", "*.github.com"] {
            assert_eq!(parse_site(ok).unwrap(), "github.com");
        }
        for bad in ["co.uk", "github.io", "com", "", "a b"] {
            assert!(parse_site(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn covering_respects_label_boundaries() {
        let s = ["github.com".to_string(), "10.0.0.1".into()];
        for yes in ["github.com", "api.github.com", "GITHUB.COM.", "10.0.0.1"] {
            assert!(covers(&s, yes), "{yes}");
        }
        for no in [
            "evilgithub.com",
            "github.com.evil.net",
            "com",
            "",
            "x.10.0.0.1",
        ] {
            assert!(!covers(&s, no), "{no}");
        }
    }
}
