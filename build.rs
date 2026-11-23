// Captures the exact moment this binary was compiled, so a running
// process can always report how stale it is. This directly targets the
// class of bug where an old process keeps answering requests long after
// the source has moved on (see: the October hud-server that silently
// lacked every auth endpoint added since).
//
// Deliberately has no `cargo:rerun-if-changed` directives, so Cargo uses
// its default behavior: re-run this script (and refresh the timestamp)
// whenever any file in the crate changes and a real rebuild happens. A
// `cargo run` with no source changes will NOT get a new timestamp, which
// is correct: nothing was actually rebuilt.
fn main() {
    let build_timestamp_unix = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| duration.as_secs())
        .unwrap_or(0);
    println!("cargo:rustc-env=BUILD_TIMESTAMP_UNIX={build_timestamp_unix}");
}
