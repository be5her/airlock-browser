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

/// The list entry that covers `host`, if any.
pub fn tracker(host: &str) -> Option<&'static str> {
    let mut rest = host;
    loop {
        if let Ok(i) = TRACKERS.binary_search(&rest) {
            return Some(TRACKERS[i]);
        }
        match rest.split_once('.') {
            Some((_, parent)) => rest = parent,
            None => return None,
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
        assert_eq!(
            tracker("www.google-analytics.com"),
            Some("google-analytics.com")
        );
        assert!(tracker("doubleclick.net").is_some());
        assert!(tracker("notdoubleclick.net").is_none());
        assert!(tracker("google.com").is_none());
        assert!(tracker("segment.com.example.org").is_none());
    }
}
