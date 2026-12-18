//! Run the loopback fixture server for manual CLI demonstrations.
//!
//! Usage:
//!   cargo run -p kickdl-fixture --example serve_media -- [synthetic|media] [port]
//!
//! With `media`, eight colored six-second marker segments are generated with
//! FFmpeg and served cyclically for all 2,400 playlist entries. Press Ctrl+C to
//! print a sanitized request summary.

use std::sync::atomic::Ordering;

use kickdl_fixture::{generate_cyclic_segments, FixtureConfig, FixtureServer, MediaSource};

#[tokio::main]
async fn main() {
    let mut args = std::env::args().skip(1);
    let mode = args.next().unwrap_or_else(|| "synthetic".to_string());
    let port: u16 = args.next().and_then(|p| p.parse().ok()).unwrap_or(8787);
    let media = if mode == "media" {
        let dir = std::env::temp_dir().join("kickdl-fixture-media");
        let _ = std::fs::remove_dir_all(&dir);
        generate_cyclic_segments(&dir, 48.0, 5).expect("ffmpeg must generate test media");
        MediaSource::from_directory(&dir, &["ts"]).expect("generated segments must be readable")
    } else {
        MediaSource::Synthetic
    };
    let config = FixtureConfig {
        media,
        ..Default::default()
    };
    let server = FixtureServer::start_on_port(config, port)
        .await
        .expect("fixture server must bind the loopback port");
    println!("fixture base: {}", server.base_url());
    println!("master playlist: {}", server.playlist_url());
    println!("mode: {mode} (synthetic responses are not live media or playable media)");
    println!("press Ctrl+C to stop and print the request summary");
    let _ = tokio::signal::ctrl_c().await;
    let requests = server.requests();
    let media_requests = server.media_requests();
    let unique: std::collections::BTreeSet<String> = media_requests
        .iter()
        .map(|r| format!("{} {}", r.method, r.path))
        .collect();
    let playlists = server.playlist_requests().len();
    println!("total requests: {}", requests.len());
    println!("playlist GETs: {playlists}");
    println!("media GETs: {}", media_requests.len());
    println!("distinct media URLs: {}", unique.len());
    println!("denied media: {}", server.denied_media_count());
    println!("completed media: {}", server.completed_media_count());
    let _ = server;
    let _ = Ordering::SeqCst;
}
