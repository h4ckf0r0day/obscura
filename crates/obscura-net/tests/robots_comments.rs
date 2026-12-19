use obscura_net::RobotsCache;

#[test]
fn trailing_comments_do_not_change_user_agent_selection() {
    for agent in [
        "* # all crawlers",
        "Obscura # this crawler",
        "*#comment",
        "Obscura#comment",
    ] {
        let cache = RobotsCache::new();
        cache.parse_and_store(
            "example.test",
            &format!("User-agent: {agent}\nDisallow: /private\n"),
            "Obscura",
        );
        assert!(!cache.is_allowed("example.test", "/private"), "{agent}");
        assert!(cache.is_allowed("example.test", "/public"), "{agent}");
    }
}

#[test]
fn trailing_comments_do_not_change_disallow_rules() {
    for rule in ["/private # internal pages", "/private#comment"] {
        let cache = RobotsCache::new();
        cache.parse_and_store(
            "example.test",
            &format!("User-agent: *\nDisallow: {rule}\n"),
            "Obscura",
        );
        assert!(!cache.is_allowed("example.test", "/private/page"), "{rule}");
        assert!(cache.is_allowed("example.test", "/public"), "{rule}");
    }
}

#[test]
fn trailing_comments_preserve_allow_rules_and_end_anchors() {
    let cache = RobotsCache::new();
    cache.parse_and_store(
        "example.test",
        "User-agent: *\nDisallow: /private\nAllow: /private/public$ # exact exception\n",
        "Obscura",
    );
    assert!(cache.is_allowed("example.test", "/private/public"));
    assert!(!cache.is_allowed("example.test", "/private/public/child"));
    assert!(!cache.is_allowed("example.test", "/private/other"));
}

#[test]
fn percent_encoded_hashes_remain_part_of_path_patterns() {
    let cache = RobotsCache::new();
    cache.parse_and_store(
        "example.test",
        "# full-line comment\nUser-agent: *\nDisallow: /encoded%23hash\nDisallow: # empty rule\n",
        "Obscura",
    );
    assert!(!cache.is_allowed("example.test", "/encoded%23hash/page"));
    assert!(cache.is_allowed("example.test", "/encoded"));
    assert!(cache.is_allowed("example.test", "/public"));
}
