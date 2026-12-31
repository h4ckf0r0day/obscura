#![cfg(unix)]

use std::path::Path;
use std::time::Duration;

#[test]
fn probe_and_session_fail_closed_on_missing_or_incomplete_runtime_dir() {
    let helper = Path::new(env!("CARGO_BIN_EXE_obscura-webgl-helper"));
    let missing = Path::new("/nonexistent-obscura-webgl-runtime-dir");

    assert!(obscura_webgl::probe(helper, missing, Duration::from_secs(2)).is_err());
    assert!(obscura_webgl::Session::start_webgl(helper, missing, 4, 4, Duration::from_secs(2)).is_err());

    let incomplete = std::env::temp_dir().join(format!(
        "obscura-webgl-incomplete-runtime-{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&incomplete);
    std::fs::create_dir_all(&incomplete).unwrap();

    let probe_err = obscura_webgl::probe(helper, &incomplete, Duration::from_secs(2)).unwrap_err();
    let session_err =
        obscura_webgl::Session::start_webgl(helper, &incomplete, 4, 4, Duration::from_secs(2))
            .err()
            .expect("incomplete runtime directory must fail closed");
    let _ = std::fs::remove_dir_all(&incomplete);

    assert!(
        probe_err.to_string().contains("missing"),
        "expected missing runtime file error from probe, got: {probe_err:#}"
    );
    assert!(
        session_err.to_string().contains("missing"),
        "expected missing runtime file error from Session, got: {session_err:#}"
    );
}
