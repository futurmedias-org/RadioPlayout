//! Bande des ajouts de la Médiathèque : ni la barre ni le nom ne passent sur la taille ou l'etat d'une ligne (port d'ImportsBandLayoutTests).

use std::{rc::Rc, time::Duration};

use radio_client_presentation::{library::MediaLibraryScreenViewModel, view_models::MediaImportState};
use radio_ui::{
    model::Data,
    tree::{ElementId, Tree},
    value::{Rect, Size, Value},
};

use super::{
    harness::{DemoPost, PostOptions, wait, wait_until},
    screens, views,
};

const STATES: [(MediaImportState, f64); 7] = [
    (MediaImportState::Pending, 0.0),
    (MediaImportState::Uploading, 0.43),
    (MediaImportState::Analyzing, 1.0),
    (MediaImportState::Added, 1.0),
    (MediaImportState::Duplicate, 1.0),
    (MediaImportState::Cancelled, 0.2),
    (MediaImportState::Error, 0.6),
];

fn named(tree: &Tree, from: ElementId, name: &str) -> Vec<ElementId> {
    let (mut found, mut pending) = (Vec::new(), vec![from]);
    while let Some(id) = pending.pop() {
        if !tree.is_visible(id) {
            continue;
        }
        let element = tree.element(id);
        if element.name.as_deref() == Some(name) {
            found.push(id);
        }
        pending.extend(element.visual_children.iter().rev());
    }
    found
}

/// Rectangle d'un element dans un de ses ancetres.
fn box_in(tree: &Tree, id: ElementId, ancestor: ElementId) -> Rect {
    let mut area = tree.bounds(id);
    let mut parent = tree.element(id).visual_parent;
    while let Some(id) = parent.filter(|id| *id != ancestor) {
        let bounds = tree.bounds(id);
        (area.x, area.y) = (area.x + bounds.x, area.y + bounds.y);
        parent = tree.element(id).visual_parent;
    }
    area
}

fn right(area: Rect) -> f64 {
    area.x + area.width
}

fn show(tree: &mut Tree, size: Size) {
    tree.layout(size);
    tree.advance(Duration::from_millis(40));
    tree.layout(size);
}

fn check(size: Size) {
    let post = DemoPost::open(PostOptions {
        screens: screens::all(),
        ..PostOptions::default()
    });
    let library: Rc<MediaLibraryScreenViewModel> = post.shell.screen("mediatheque").unwrap();
    post.shell.navigate("mediatheque");
    wait_until("la mediatheque", || {
        !library.browser.is_busy.get() && !library.browser.items.is_empty()
    });
    let imports = library.browser.imports.clone();
    // Un nom court et un nom demesure : ni l'un ni l'autre ne passe sur la taille.
    let folder = post.data_dir.join("a-envoyer");
    std::fs::create_dir_all(&folder).unwrap();
    let paths = [0, 1, 2, 3, 4, 5, 6].map(|index| {
        let name = match index % 2 {
            0 => format!("Dorothée - La chanson d'Emilie {index}.mp3"),
            _ => format!("Un artiste au nom vraiment très long - Un titre qui ne finit jamais (version longue remasterisée pour la radio) - Remix {index}.mp3"),
        };
        let path = folder.join(name);
        std::fs::File::create(&path).unwrap().set_len(6_200_000).unwrap();
        path
    });
    // Retenus par leurs tags : rien ne part, le test pose les etats.
    imports.keep_file_tags.set(false);
    let queue = imports.clone();
    assert_eq!(
        wait(async move { queue.enqueue(paths.to_vec(), Some(3), Some("Nouveautés")).await }),
        7
    );
    let items = imports.items.to_vec();
    for (item, (state, progress)) in items.iter().zip(STATES) {
        item.state.set(state);
        item.progress.set(progress);
    }

    let ui = views::application();
    let mut tree = views::open(&ui, "MainWindow", Value::Data(Data::new(post.root.clone())), size);
    let root = tree.root().unwrap();
    // Tous les etats a la fois : le resume s'abrege avant les boutons au lieu de passer dessous.
    let summary = named(&tree, root, "ImportsSummary")[0];
    let header = tree.element(summary).visual_parent.unwrap();
    let actions = named(&tree, header, "ImportsActions")[0];
    assert!(
        right(box_in(&tree, summary, header)) <= box_in(&tree, actions, header).x + 0.5,
        "resume sous les boutons"
    );

    // La liste de la bande montre quelques lignes a la fois : les etats passent par lots.
    for from in [0, 4] {
        let batch = &items[from..(from + 4).min(items.len())];
        imports.items.replace_all(batch.to_vec());
        show(&mut tree, size);
        let rows = named(&tree, root, "ImportRow");
        assert_eq!(rows.len(), batch.len());
        let mut columns = Vec::new();
        for (row, item) in rows.into_iter().zip(batch) {
            let of = |name| named(&tree, row, name).first().map(|id| box_in(&tree, *id, row));
            let (name, area) = (of("ImportName").unwrap(), of("ImportSize").unwrap());
            let state = of("ImportState").unwrap();
            assert!(area.width > 0.0 && state.width > 0.0, "{item:?}");
            assert!(right(name) <= area.x + 0.5, "le nom s'abrege avant la taille : {item:?}");
            assert!(right(area) <= state.x + 0.5, "la taille reste avant l'etat : {item:?}");
            assert!(right(state) <= tree.bounds(row).width + 0.5, "{item:?}");
            let bar = of("ImportProgress");
            assert_eq!(
                bar.is_some(),
                item.is_active(),
                "la barre se montre pendant l'envoi et l'analyse : {item:?}"
            );
            if let Some(bar) = bar {
                assert!(
                    bar.width > 20.0 && bar.x >= right(area) && right(bar) <= state.x,
                    "{item:?} : {bar:?}"
                );
            }
            columns.push((right(area), state.x));
        }
        columns.dedup();
        assert_eq!(columns.len(), 1, "les colonnes tombent au meme endroit sur chaque ligne");
    }
}

#[test]
fn the_progress_bar_never_crosses_the_size_or_the_state_of_a_row() {
    for size in [Size::new(1280.0, 720.0), Size::new(1600.0, 900.0)] {
        check(size);
    }
}
