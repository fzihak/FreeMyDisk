use freemydisk_core::privacy::{PrivacyCategoryKind, PrivacyService};
use freemydisk_platform::{PlatformError, PlatformPrivacy, RawBrowserProfile};
use std::sync::{Arc, Mutex};

struct MockPrivacyPlatform {
    profiles: Vec<RawBrowserProfile>,
    cleaned_activity_called: Arc<Mutex<bool>>,
}

impl PlatformPrivacy for MockPrivacyPlatform {
    fn list_browser_profiles(&self) -> Result<Vec<RawBrowserProfile>, PlatformError> {
        Ok(self.profiles.clone())
    }

    fn clean_system_activity_traces(&self) -> Result<u64, PlatformError> {
        *self.cleaned_activity_called.lock().unwrap() = true;
        Ok(1024 * 1024)
    }
}

#[test]
fn test_privacy_scanning_and_cleaning() {
    let temp_dir = tempfile::tempdir().unwrap();
    let profile_dir = temp_dir.path().join("Default");
    let cache_dir = profile_dir.join(r"Cache\Cache_Data");
    std::fs::create_dir_all(&cache_dir).unwrap();
    std::fs::write(cache_dir.join("data_0"), "cached web content").unwrap();

    let history_file = profile_dir.join("History");
    std::fs::write(&history_file, "sqlite history data").unwrap();

    let mock_profiles = vec![RawBrowserProfile {
        browser_id: "chrome".to_string(),
        browser_name: "Google Chrome".to_string(),
        profile_name: "Default".to_string(),
        profile_path: profile_dir,
        is_running: false,
    }];

    let cleaned_activity = Arc::new(Mutex::new(false));

    let priv_platform = Box::new(MockPrivacyPlatform {
        profiles: mock_profiles,
        cleaned_activity_called: Arc::clone(&cleaned_activity),
    });
    let service = PrivacyService::with_platform(priv_platform);
    let scan_res = service
        .scan_privacy_items()
        .expect("Scan privacy items should succeed");

    assert!(!scan_res.items.is_empty());
    let cache_item = scan_res
        .items
        .iter()
        .find(|i| i.category == PrivacyCategoryKind::Cache)
        .expect("Cache item should exist");
    assert_eq!(cache_item.browser_id, "chrome");
    assert!(cache_item.size_bytes > 0);

    let history_item = scan_res
        .items
        .iter()
        .find(|i| i.category == PrivacyCategoryKind::History)
        .expect("History item should exist");
    assert_eq!(history_item.profile_name, "Default");

    // Test clean privacy items
    let to_clean = vec![cache_item.id.clone(), "system:recent_activity".to_string()];
    let result = service
        .clean_privacy_items(&to_clean, &["google.com".to_string()])
        .expect("Clean should succeed");

    assert!(result.reclaimed_bytes > 0);
    assert!(result.skipped_browser_running.is_empty());
    assert!(*cleaned_activity.lock().unwrap());
    // Privacy data is deleted outright, not left recoverable in the Recycle Bin.
    assert!(!cache_dir.join("data_0").exists());
}

#[test]
fn test_firefox_places_bookmark_preservation() {
    let temp_dir = tempfile::tempdir().unwrap();
    let profile_dir = temp_dir.path().join("firefox_prof");
    std::fs::create_dir_all(&profile_dir).unwrap();

    let places_path = profile_dir.join("places.sqlite");
    {
        let conn = rusqlite::Connection::open(&places_path).unwrap();
        conn.execute(
            "CREATE TABLE moz_places (id INTEGER PRIMARY KEY, url TEXT, title TEXT);",
            [],
        )
        .unwrap();
        conn.execute(
            "CREATE TABLE moz_bookmarks (id INTEGER PRIMARY KEY, fk INTEGER, title TEXT);",
            [],
        )
        .unwrap();
        conn.execute(
            "CREATE TABLE moz_historyvisits (id INTEGER PRIMARY KEY, place_id INTEGER, visit_date INTEGER);",
            [],
        )
        .unwrap();
        conn.execute(
            "CREATE TABLE moz_inputhistory (place_id INTEGER, input TEXT);",
            [],
        )
        .unwrap();
        conn.execute(
            "CREATE TABLE moz_annos (id INTEGER PRIMARY KEY, place_id INTEGER);",
            [],
        )
        .unwrap();

        // 1. Place 1 is bookmarked
        conn.execute(
            "INSERT INTO moz_places (id, url, title) VALUES (1, 'https://github.com', 'GitHub');",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO moz_bookmarks (id, fk, title) VALUES (10, 1, 'My Bookmark');",
            [],
        )
        .unwrap();

        // 2. Place 2 is an unbookmarked historical visit
        conn.execute(
            "INSERT INTO moz_places (id, url, title) VALUES (2, 'https://reddit.com', 'Reddit');",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO moz_historyvisits (id, place_id, visit_date) VALUES (100, 2, 1700000000);",
            [],
        )
        .unwrap();
    }

    let mock_profiles = vec![RawBrowserProfile {
        browser_id: "firefox".to_string(),
        browser_name: "Mozilla Firefox".to_string(),
        profile_name: "firefox_prof".to_string(),
        profile_path: profile_dir,
        is_running: false,
    }];

    let priv_platform = Box::new(MockPrivacyPlatform {
        profiles: mock_profiles,
        cleaned_activity_called: Arc::new(Mutex::new(false)),
    });
    let service = PrivacyService::with_platform(priv_platform);
    let scan = service.scan_privacy_items().unwrap();
    let history_item = scan
        .items
        .into_iter()
        .find(|i| i.category == PrivacyCategoryKind::History)
        .unwrap();

    // The reported size is the real change of places.sqlite, which a tiny test
    // database may not show; the rows checked below prove the clean ran.
    service
        .clean_privacy_items(&[history_item.id], &[])
        .unwrap();

    // Verify places.sqlite still exists on disk (NEVER trashed!)
    assert!(places_path.exists());

    // Verify bookmark is still intact, but reddit history visit is gone
    let conn = rusqlite::Connection::open(&places_path).unwrap();
    let bookmark_count: i64 = conn
        .query_row("SELECT COUNT(*) FROM moz_bookmarks;", [], |row| row.get(0))
        .unwrap();
    assert_eq!(bookmark_count, 1);

    let bookmarked_place: String = conn
        .query_row("SELECT url FROM moz_places WHERE id = 1;", [], |row| {
            row.get(0)
        })
        .unwrap();
    assert_eq!(bookmarked_place, "https://github.com");

    let unbookmarked_exists: i64 = conn
        .query_row("SELECT COUNT(*) FROM moz_places WHERE id = 2;", [], |row| {
            row.get(0)
        })
        .unwrap();
    assert_eq!(unbookmarked_exists, 0);

    let visits_count: i64 = conn
        .query_row("SELECT COUNT(*) FROM moz_historyvisits;", [], |row| {
            row.get(0)
        })
        .unwrap();
    assert_eq!(visits_count, 0);
}

#[test]
fn cookie_whitelist_keeps_only_whitelisted_hosts() {
    use freemydisk_core::privacy::delete_cookies_except;
    let conn = rusqlite::Connection::open_in_memory().unwrap();
    conn.execute("CREATE TABLE cookies (host_key TEXT)", [])
        .unwrap();
    for host in [
        "example.com",
        ".example.com",
        "www.example.com",
        "badexample.com",
        "tracker.net",
        "a_b.org",
    ] {
        conn.execute("INSERT INTO cookies VALUES (?1)", [host])
            .unwrap();
    }
    // An entry with SQL in it is ignored, not run.
    let whitelist = vec![".Example.com".to_string(), "x' OR '1'='1".to_string()];
    let deleted = delete_cookies_except(&conn, "cookies", "host_key", &whitelist).unwrap();
    assert_eq!(deleted, 3);
    let mut left: Vec<String> = conn
        .prepare("SELECT host_key FROM cookies")
        .unwrap()
        .query_map([], |r| r.get(0))
        .unwrap()
        .map(Result::unwrap)
        .collect();
    left.sort();
    assert_eq!(left, vec![".example.com", "example.com", "www.example.com"]);
}

#[test]
fn history_of_a_running_browser_is_reported_as_skipped() {
    let temp_dir = tempfile::tempdir().unwrap();
    let profile_dir = temp_dir.path().join("Default");
    std::fs::create_dir_all(&profile_dir).unwrap();
    std::fs::write(profile_dir.join("History"), "sqlite history data").unwrap();

    let service = PrivacyService::with_platform(Box::new(MockPrivacyPlatform {
        profiles: vec![RawBrowserProfile {
            browser_id: "chrome".to_string(),
            browser_name: "Google Chrome".to_string(),
            profile_name: "Default".to_string(),
            profile_path: profile_dir.clone(),
            is_running: true,
        }],
        cleaned_activity_called: Arc::new(Mutex::new(false)),
    }));
    let history = service
        .scan_privacy_items()
        .unwrap()
        .items
        .into_iter()
        .find(|i| i.category == PrivacyCategoryKind::History)
        .unwrap();

    let result = service.clean_privacy_items(&[history.id], &[]).unwrap();
    assert_eq!(
        result.skipped_browser_running,
        vec!["Google Chrome".to_string()]
    );
    assert!(profile_dir.join("History").exists());
}
