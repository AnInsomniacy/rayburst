//! What the engine's check found for a browser download, kept until the task
//! is created from it, directly or through the add dialog.
//!
//! The task requests the link again. A server may answer that second request
//! with something else, such as a short page instead of the file it redirected
//! the check to (#871). The task therefore states the length the check saw, so
//! the engine refuses a different body, and also downloads from the address
//! the check landed on when that sends no site credentials to another host.

use crate::aria2::types::Aria2Probe;
use serde_json::Value;
use std::collections::HashMap;
use std::sync::{LazyLock, Mutex};
use std::time::{Duration, Instant};

/// Long enough for an unanswered add dialog; a later task checks nothing.
const KEEP: Duration = Duration::from_secs(15 * 60);

#[derive(Debug, Clone, PartialEq, Eq)]
struct Check {
    landed: Option<String>,
    length: Option<u64>,
    at: Instant,
}

static CHECKS: LazyLock<Mutex<HashMap<String, Check>>> = LazyLock::new(Default::default);

/// Records the check of `url`; `length` is the size of the file it found.
pub(super) fn remember(url: &str, probe: &Aria2Probe, length: Option<u64>) {
    let landed = Some(probe.final_url.clone()).filter(|landed| {
        landed != url
            && url::Url::parse(landed)
                .is_ok_and(|parsed| matches!(parsed.scheme(), "http" | "https"))
    });
    let mut checks = CHECKS
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    checks.retain(|_, check| check.at.elapsed() < KEEP);
    checks.insert(
        url.to_owned(),
        Check {
            landed,
            length,
            at: Instant::now(),
        },
    );
}

/// Applies the check of a single-link task to its sources and options.
pub(super) fn apply(uris: &mut Vec<String>, options: &mut Value) {
    let [url] = uris.as_slice() else { return };
    let Some(check) = CHECKS
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .remove(url)
        .filter(|check| check.at.elapsed() < KEEP)
    else {
        return;
    };
    let Some(map) = options.as_object_mut() else {
        return;
    };
    if let Some(length) = check.length {
        map.entry("expected-length")
            .or_insert_with(|| length.to_string().into());
    }
    if let Some(landed) = check.landed {
        if may_add(url, &landed, options) {
            uris.push(landed);
        }
    }
}

/// The address the check landed on joins as a second source unless the task
/// carries credentials for the link's own host.
fn may_add(url: &str, landed: &str, options: &Value) -> bool {
    let host = |url: &str| {
        url::Url::parse(url)
            .ok()?
            .host_str()
            .map(str::to_ascii_lowercase)
    };
    if host(url) == host(landed) {
        return true;
    }
    !options["header"].as_array().is_some_and(|headers| {
        headers.iter().filter_map(Value::as_str).any(|header| {
            header.split_once(':').is_some_and(|(name, _)| {
                let name = name.trim();
                name.eq_ignore_ascii_case("cookie") || name.eq_ignore_ascii_case("authorization")
            })
        })
    }) && options["http-user"].as_str().is_none_or(str::is_empty)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn probe(final_url: &str) -> Aria2Probe {
        Aria2Probe {
            status: "206".into(),
            final_url: final_url.into(),
            content_type: "application/octet-stream".into(),
            total_length: Some("31657096".into()),
            filename: None,
            resumable: "true".into(),
            error: None,
        }
    }

    #[test]
    fn a_checked_link_states_its_length_and_adds_where_it_landed() {
        let url = "https://a.example/download?id=1";
        remember(
            url,
            &probe("https://cdn.example/file.exe"),
            Some(31_657_096),
        );
        let mut uris = vec![url.to_owned()];
        let mut options = json!({});
        apply(&mut uris, &mut options);
        assert_eq!(options["expected-length"], "31657096");
        assert_eq!(uris, [url, "https://cdn.example/file.exe"]);
        // A check is used once.
        let mut again = vec![url.to_owned()];
        let mut options = json!({});
        apply(&mut again, &mut options);
        assert_eq!(again.len(), 1);
        assert!(options.get("expected-length").is_none());
    }

    #[test]
    fn site_credentials_never_reach_another_host() {
        let url = "https://b.example/download";
        remember(url, &probe("https://cdn.example/b.bin"), Some(10));
        let mut uris = vec![url.to_owned()];
        let mut options = json!({"header": ["Cookie: session=1"]});
        apply(&mut uris, &mut options);
        assert_eq!(uris, [url]);
        assert_eq!(options["expected-length"], "10");

        let same = "https://c.example/download";
        remember(same, &probe("https://c.example/files/c.bin"), Some(10));
        let mut uris = vec![same.to_owned()];
        let mut options = json!({"header": ["Cookie: session=1"]});
        apply(&mut uris, &mut options);
        assert_eq!(uris, [same, "https://c.example/files/c.bin"]);
    }

    #[test]
    fn several_links_or_an_unchecked_link_are_left_alone() {
        let url = "https://d.example/a";
        remember(url, &probe("https://d.example/a"), None);
        let mut uris = vec![url.to_owned(), "https://d.example/b".to_owned()];
        let mut options = json!({});
        apply(&mut uris, &mut options);
        assert_eq!(uris.len(), 2);
        assert_eq!(options, json!({}));
        let mut single = vec![url.to_owned()];
        apply(&mut single, &mut options);
        // Same address and no length: nothing to add.
        assert_eq!(single, [url]);
        assert_eq!(options, json!({}));
    }
}
