//! Une ligne ajoutee ne reprend jamais l'identifiant d'une ligne deja la. En C#, le studio local copiait la playlist du serveur sans avancer le compteur : ses propres insertions
//! portaient les identifiants 1, 2, 3… deja pris, et un geste sur l'une touchait l'autre.

use std::collections::HashSet;

use radio_automation::*;

use crate::common::{ids, item};

fn numbered(id: i64) -> PlaylistEntry {
    PlaylistEntry {
        id,
        ..item(&format!("n{id}"), 5.0)
    }
}

#[test]
fn a_line_added_to_a_copied_playlist_gets_a_free_identifier() {
    let p = Playlist::new();
    p.mutate(|list| list.extend([3, 1, 2].map(|id| EntryRef::new(numbered(id)))));
    let added = [
        p.append(item("ajout", 5.0)),
        p.insert(0, item("en tete", 5.0)),
        p.insert_before(1, item("avant", 5.0)).unwrap(),
    ];
    assert_eq!(added.map(|e| e.id()), [4, 5, 6]);
    assert!(p.remove(4), "le geste touche la ligne ajoutee, pas une ligne du serveur");
    assert_eq!(ids(&p), [5, 3, 6, 1, 2]);
}

#[test]
fn every_way_of_adding_a_numbered_line_moves_the_counter() {
    let p = Playlist::new();
    p.append(numbered(10));
    assert_eq!(p.new_id(), 11);
    p.append_range([numbered(20), numbered(15)]);
    assert_eq!(p.append(item("a", 5.0)).id(), 21);
    p.insert_at(numbered(30), |list| Some(list.len()));
    assert_eq!(p.append(item("b", 5.0)).id(), 31);
    p.insert_hour(crate::common::sim_t0(), [numbered(40)]);
    assert_eq!(p.append(item("c", 5.0)).id(), 41);
    let all = ids(&p);
    assert_eq!(all.iter().collect::<HashSet<_>>().len(), all.len());
}
