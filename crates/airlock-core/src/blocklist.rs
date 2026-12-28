//! Hosts that never contribute to a task. Matched on domain suffix.

const TRACKERS: &[&str] = &[
    "2mdn.net",
    "adform.net",
    "adnxs.com",
    "adsrvr.org",
    "adsystem.com",
    "amazon-adsystem.com",
    "amplitude.com",
    "app-measurement.com",
    "bat.bing.com",
    "bluekai.com",
    "casalemedia.com",
    "chartbeat.com",
    "chartbeat.net",
    "clarity.ms",
    "criteo.com",
    "criteo.net",
    "crwdcntrl.net",
    "demdex.net",
    "doubleclick.net",
    "everesttech.net",
    "facebook.net",
    "fullstory.com",
    "google-analytics.com",
    "googleadservices.com",
    "googlesyndication.com",
    "googletagmanager.com",
    "googletagservices.com",
    "heap.io",
    "heapanalytics.com",
    "hotjar.com",
    "hotjar.io",
    "imrworldwide.com",
    "krxd.net",
    "mathtag.com",
    "mixpanel.com",
    "moatads.com",
    "mouseflow.com",
    "newrelic.com",
    "nr-data.net",
    "omtrdc.net",
    "openx.net",
    "outbrain.com",
    "parsely.com",
    "pubmatic.com",
    "quantserve.com",
    "rlcdn.com",
    "rubiconproject.com",
    "scorecardresearch.com",
    "segment.com",
    "segment.io",
    "sharethrough.com",
    "smartadserver.com",
    "taboola.com",
    "tapad.com",
    "tiqcdn.com",
    "yieldmo.com",
];

pub fn is_tracker(host: &str) -> bool {
    suffix_match(host, |d| TRACKERS.binary_search(&d).is_ok())
}

/// Calls `hit` with `host` and each parent domain in turn.
fn suffix_match(host: &str, hit: impl Fn(&str) -> bool) -> bool {
    let mut rest = host;
    loop {
        if hit(rest) {
            return true;
        }
        match rest.split_once('.') {
            Some((_, parent)) => rest = parent,
            None => return false,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn list_is_sorted_for_binary_search() {
        assert!(TRACKERS.is_sorted());
    }

    #[test]
    fn matches_on_label_boundaries_only() {
        assert!(is_tracker("www.google-analytics.com"));
        assert!(is_tracker("doubleclick.net"));
        assert!(!is_tracker("notdoubleclick.net"));
        assert!(!is_tracker("google.com"));
        assert!(!is_tracker("segment.com.example.org"));
    }
}
