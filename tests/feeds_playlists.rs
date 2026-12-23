//! Feeds de playlist do YouTube Music usados pelo app Android.
use serde_json::Value;
use videourl::feeds::fetch_feed;

fn items(feed: &str, query: &str) -> Vec<Value> {
    let r = fetch_feed(feed, "", query);
    assert!(r.ok, "{feed}: {}", r.error);
    r.data["items"].as_array().cloned().unwrap_or_default()
}

#[test]
fn busca_de_playlists_exige_consulta() {
    assert_eq!(
        fetch_feed("music_search_playlists", "", "").error,
        "empty query"
    );
}

/// Rodar: cargo test --test feeds_playlists -- --ignored
#[test]
#[ignore = "usa a rede"]
fn real_busca_e_abre_uma_playlist() {
    let found = items("music_search_playlists", "rock anos 80");
    let browse: Vec<&str> = found
        .iter()
        .filter_map(|i| i["browseId"].as_str())
        .filter(|b| b.starts_with("VL"))
        .collect();
    println!("playlists: {} de {}", browse.len(), found.len());
    assert!(!browse.is_empty());
    let tracks = items("music_browse", browse[0]);
    let playable = tracks
        .iter()
        .filter(|t| t["id"].as_str().is_some_and(|s| s.len() == 11))
        .count();
    println!(
        "faixas: {playable} de {}; primeira: {}",
        tracks.len(),
        tracks[0]
    );
    assert!(playable > 0);
    let home = items("music_home", "");
    for h in home.iter().take(8) {
        println!("home {} | {} | {}", h["id"], h["browseId"], h["title"]);
    }
}
