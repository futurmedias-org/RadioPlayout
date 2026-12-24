//! Texte de recherche et empreinte de chemin, comparés à ceux du C# (`golden/search_text.txt` : texte, texte normalisé, empreinte).

use radio_server_data::{hash_path, normalize_search_text};

#[test]
fn search_text_and_path_hash_are_those_of_the_csharp() {
    let golden = include_str!("golden/search_text.txt");
    assert_eq!(golden.lines().count(), 29);
    for line in golden.lines() {
        let [text, normalized, hash] = line.split('\t').collect::<Vec<_>>()[..] else {
            panic!("{line}")
        };
        assert_eq!(normalize_search_text(&[Some(text)]), normalized, "« {text} »");
        if cfg!(not(windows)) {
            assert_eq!(hash_path(text), hash, "« {text} »");
        }
    }
}
