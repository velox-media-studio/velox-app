use super::*;

fn candidate_strings(input: &str) -> Vec<String> {
    probe_candidates(input)
        .expect("candidates")
        .into_iter()
        .map(|url| url.to_string())
        .collect()
}

#[test]
fn missing_scheme_and_port_tries_https_then_http_on_8096() {
    let candidates = candidate_strings("example.invalid");
    assert_eq!(
        candidates,
        vec![
            "https://example.invalid:8096/",
            "https://example.invalid/",
            "http://example.invalid:8096/",
            "http://example.invalid/"
        ]
    );
}

#[test]
fn explicit_scheme_without_port_tries_default_then_8096_and_keeps_subpath() {
    let candidates = candidate_strings("https://example.invalid/proxy/stable/");
    assert_eq!(
        candidates,
        vec![
            "https://example.invalid/proxy/stable",
            "https://example.invalid:8096/proxy/stable"
        ]
    );
}

#[test]
fn explicit_port_keeps_single_path_and_implicit_scheme_tries_https_first() {
    let candidates = candidate_strings("http://example.invalid:9000/a/b/");
    assert_eq!(candidates, vec!["http://example.invalid:9000/a/b"]);
    let implicit = candidate_strings("example.invalid:9000/a");
    assert_eq!(
        implicit,
        vec![
            "https://example.invalid:9000/a",
            "http://example.invalid:9000/a"
        ]
    );
}

#[test]
fn invalid_addresses_are_rejected() {
    for input in [
        "",
        "   ",
        "ftp://example.invalid",
        "http://user:secret@example.invalid",
        "https://example.invalid/a?x=1",
        "http://example.invalid/#frag",
    ] {
        assert_eq!(
            probe_candidates(input).err(),
            Some(MediaServerError::InvalidAddress),
            "input: {input}"
        );
    }
}

#[test]
fn local_address_rules_cover_private_ranges_and_names() {
    for host in [
        "10.1.2.3",
        "172.16.0.1",
        "172.31.255.255",
        "192.168.1.10",
        "169.254.2.3",
        "127.0.0.1",
        "100.64.0.1",
        "100.127.255.254",
        "fc00::1",
        "fd12::3",
        "fe80::1",
        "::1",
        "nas",
        "media.local",
        "media.lan",
        "media.home",
        "media.home.arpa",
        "media.internal",
    ] {
        assert!(is_local_address_host(host), "should be local: {host}");
    }
    for host in ["8.8.8.8", "2001:db8::1", "media.example.com"] {
        assert!(!is_local_address_host(host), "should be public: {host}");
    }
}

#[test]
fn server_urls_keep_reverse_proxy_subpath_and_strip_tokens() {
    let base = Url::parse("https://example.invalid/stable").expect("base");
    let resolved = resolve_server_url(
        &base,
        "/videos/id/master.m3u8?PlaySessionId=ps-1&Tag=v1&ApiKey=fake-key",
    )
    .expect("resolve");
    assert!(resolved.same_origin);
    assert_eq!(resolved.url.path(), "/stable/videos/id/master.m3u8");
    let mut url = resolved.url;
    assert!(strip_token_query(&mut url));
    let query: Vec<(String, String)> = url
        .query_pairs()
        .map(|(key, value)| (key.into_owned(), value.into_owned()))
        .collect();
    assert_eq!(
        query,
        vec![
            ("PlaySessionId".to_string(), "ps-1".to_string()),
            ("Tag".to_string(), "v1".to_string())
        ]
    );
}

#[test]
fn absolute_foreign_urls_are_preserved_and_flagged() {
    let base = Url::parse("https://example.invalid/stable").expect("base");
    let raw = concat!("https://cdn.example.invalid/sub?api_key=", "fake-key");
    let resolved = resolve_server_url(&base, raw).expect("resolve");
    assert!(!resolved.same_origin);
    assert_eq!(resolved.raw_absolute.as_deref(), Some(raw));
    assert_eq!(resolved.url.as_str(), raw);
}

#[test]
fn explicit_default_port_is_not_treated_as_missing() {
    let plan = address_plan("https://example.invalid:443/path").expect("plan");
    let urls: Vec<String> = plan.candidates.iter().map(|url| url.to_string()).collect();
    assert_eq!(urls, vec!["https://example.invalid/path"]);
    assert_eq!(plan.original_port, Some(443));

    let http_plan = address_plan("http://example.invalid:80").expect("http plan");
    let http_urls: Vec<String> = http_plan
        .candidates
        .iter()
        .map(|url| url.to_string())
        .collect();
    assert_eq!(http_urls, vec!["http://example.invalid/"]);
}

#[test]
fn unbracketed_ipv6_addresses_are_recognized() {
    let plan = address_plan("2001:db8::1").expect("ipv6 plan");
    let urls: Vec<String> = plan.candidates.iter().map(|url| url.to_string()).collect();
    assert_eq!(
        urls,
        vec![
            "https://[2001:db8::1]:8096/",
            "https://[2001:db8::1]/",
            "http://[2001:db8::1]:8096/",
            "http://[2001:db8::1]/"
        ]
    );
    assert!(!plan.is_local);

    let loopback = address_plan("::1").expect("loopback");
    assert!(loopback.is_local);
    assert_eq!(loopback.candidates[0].host_str(), Some("[::1]"));
    let with_scheme = address_plan("http://::1").expect("scheme ipv6");
    assert_eq!(with_scheme.candidates[0].to_string(), "http://[::1]/");
}

#[test]
fn proxy_subpath_deduplication_only_applies_to_server_returned_paths() {
    let base = Url::parse("http://example.invalid/Videos").expect("base");
    let own = join_base_path(&base, "/Videos/item/stream").expect("own");
    assert_eq!(own.path(), "/Videos/Videos/item/stream");
    let served = resolve_server_url(&base, "/Videos/item/master.m3u8?Tag=1").expect("served");
    assert_eq!(served.url.path(), "/Videos/item/master.m3u8");
    let served_other = resolve_server_url(&base, "/other/master.m3u8").expect("served other");
    assert_eq!(served_other.url.path(), "/Videos/other/master.m3u8");
}

#[test]
fn path_segment_encoding_rejects_dots_and_preserves_underscores() {
    assert_eq!(encode_path_segment("ver_2").expect("underscore"), "ver_2");
    assert_eq!(encode_path_segment("a b/c").expect("encoded"), "a%20b%2Fc");
    for invalid in ["", ".", ".."] {
        assert_eq!(
            encode_path_segment(invalid).err(),
            Some(MediaServerError::InvalidIdentifier)
        );
    }
}

#[test]
fn address_changed_matches_same_address_and_default_upgrade() {
    let unchanged: &[(Option<&str>, &str, Option<u16>, &str)] = &[
        (None, "example.invalid", None, "http://example.invalid/"),
        (None, "example.invalid", None, "https://example.invalid/"),
        (
            None,
            "example.invalid",
            Some(8096),
            "http://example.invalid:8096/x",
        ),
        (
            Some("http"),
            "example.invalid",
            None,
            "http://example.invalid/x",
        ),
        (
            Some("http"),
            "example.invalid",
            Some(80),
            "http://example.invalid:80/x",
        ),
        (
            Some("https"),
            "example.invalid",
            None,
            "https://example.invalid/x",
        ),
        (
            Some("https"),
            "example.invalid",
            Some(443),
            "https://example.invalid:443/",
        ),
        (
            Some("https"),
            "example.invalid",
            Some(8443),
            "https://example.invalid:8443/",
        ),
        (
            Some("https"),
            "EXAMPLE.invalid",
            None,
            "https://example.invalid/",
        ),
        // Same-host default HTTP to HTTPS upgrades, implicit or explicit 80 -> 443.
        (
            Some("http"),
            "example.invalid",
            None,
            "https://example.invalid/",
        ),
        (
            Some("http"),
            "example.invalid",
            Some(80),
            "https://example.invalid/",
        ),
        (
            Some("http"),
            "example.invalid",
            None,
            "https://example.invalid:443/",
        ),
        (
            Some("http"),
            "example.invalid",
            Some(80),
            "https://example.invalid:443/",
        ),
        (Some("http"), "[::1]", None, "https://[::1]/"),
    ];
    for (scheme, host, port, final_url) in unchanged {
        let final_url = Url::parse(final_url).expect("final url");
        assert!(
            !address_changed(*scheme, host, *port, &final_url),
            "should be unchanged: scheme={scheme:?} host={host} port={port:?} final={final_url}"
        );
    }
}

#[test]
fn address_changed_rejects_other_hosts_ports_schemes_and_nondefault_upgrades() {
    let changed: &[(Option<&str>, &str, Option<u16>, &str)] = &[
        // Different host or subdomain.
        (
            Some("https"),
            "example.invalid",
            None,
            "https://other.invalid/",
        ),
        (
            Some("https"),
            "example.invalid",
            None,
            "https://sub.example.invalid/",
        ),
        (
            Some("http"),
            "example.invalid",
            Some(80),
            "http://other.invalid/",
        ),
        // Same host, same scheme, different port.
        (
            Some("http"),
            "example.invalid",
            Some(80),
            "http://example.invalid:8080/",
        ),
        (
            Some("http"),
            "example.invalid",
            None,
            "http://example.invalid:8096/",
        ),
        (
            Some("https"),
            "example.invalid",
            None,
            "https://example.invalid:8443/",
        ),
        (
            Some("https"),
            "example.invalid",
            Some(443),
            "https://example.invalid:8443/",
        ),
        (
            None,
            "example.invalid",
            Some(8096),
            "http://example.invalid:8097/",
        ),
        (
            None,
            "example.invalid",
            Some(8096),
            "https://example.invalid:8097/",
        ),
        // HTTPS to HTTP downgrade is never allowed.
        (
            Some("https"),
            "example.invalid",
            None,
            "http://example.invalid/",
        ),
        (
            Some("https"),
            "example.invalid",
            Some(443),
            "http://example.invalid:80/",
        ),
        (
            Some("https"),
            "example.invalid",
            Some(8443),
            "http://example.invalid:8443/",
        ),
        // HTTP to HTTPS only on default 80 -> 443.
        (
            Some("http"),
            "example.invalid",
            None,
            "https://example.invalid:8443/",
        ),
        (
            Some("http"),
            "example.invalid",
            Some(8080),
            "https://example.invalid/",
        ),
        (
            Some("http"),
            "example.invalid",
            Some(8080),
            "https://example.invalid:8080/",
        ),
        (
            Some("http"),
            "example.invalid",
            Some(8096),
            "https://example.invalid:8443/",
        ),
        (
            Some("http"),
            "example.invalid",
            Some(80),
            "https://example.invalid:8443/",
        ),
    ];
    for (scheme, host, port, final_url) in changed {
        let final_url = Url::parse(final_url).expect("final url");
        assert!(
            address_changed(*scheme, host, *port, &final_url),
            "should be changed: scheme={scheme:?} host={host} port={port:?} final={final_url}"
        );
    }
}
