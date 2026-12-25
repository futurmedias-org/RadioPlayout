//! Vues, polices et icone du poste, embarquees dans le programme (`build.rs`).

use radio_ui::assets::Assets;

mod embedded {
    include!(concat!(env!("OUT_DIR"), "/assets.rs"));
}

const ROOT: &str = "avares://Radio.Client.Desktop/";

/// Fichiers de `src/Client/Radio.Client.Desktop`, sous leur adresse Avalonia.
#[derive(Debug, Clone, Copy)]
pub struct EmbeddedAssets;

impl Assets for EmbeddedAssets {
    fn load(&self, uri: &str) -> Option<Vec<u8>> {
        let path = uri.strip_prefix(ROOT)?;
        let index = embedded::FILES.binary_search_by(|(name, _)| (*name).cmp(path)).ok()?;
        Some(embedded::FILES[index].1.to_vec())
    }

    /// Fichiers et sous-dossiers, dans l'ordre des noms.
    fn list(&self, folder: &str) -> Vec<String> {
        let folder = folder.trim_end_matches('/');
        let Some(path) = format!("{folder}/").strip_prefix(ROOT).map(str::to_owned) else {
            return Vec::new();
        };
        let inside = embedded::FILES.iter().filter_map(|(name, _)| name.strip_prefix(&path));
        let mut names: Vec<_> = inside.map(|rest| rest.split('/').next().unwrap_or(rest)).collect();
        names.sort_unstable();
        names.dedup();
        names.into_iter().map(|name| format!("{folder}/{name}")).collect()
    }
}

/// Image de la fenetre dans la barre des taches : la plus grande de l'icone du poste, si elle y est en PNG.
pub fn icon() -> Option<Vec<u8>> {
    let ico = embedded::ICON;
    let word = |at: usize| Some(usize::from(u16::from_le_bytes(ico.get(at..at + 2)?.try_into().ok()?)));
    let long = |at: usize| Some(u32::from_le_bytes(ico.get(at..at + 4)?.try_into().ok()?) as usize);
    let images = (0..word(4)?).filter_map(|i| {
        let (size, offset) = (long(6 + i * 16 + 8)?, long(6 + i * 16 + 12)?);
        ico.get(offset..offset.checked_add(size)?)
    });
    images
        .filter(|image| image.starts_with(b"\x89PNG"))
        .max_by_key(|image| image.len())
        .map(<[u8]>::to_vec)
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use radio_ui::assets::FolderAssets;

    use super::*;

    #[test]
    fn embedded_files_are_those_of_the_folder() {
        let folder = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../src/Client/Radio.Client.Desktop");
        let disk = FolderAssets::new().with("Radio.Client.Desktop", folder);
        for name in ["App.axaml", "Design/Fonts/Inter-Regular.ttf", "Views/Shell/ShellView.axaml"] {
            let uri = format!("{ROOT}{name}");
            assert_eq!(EmbeddedAssets.load(&uri), disk.load(&uri), "{name}");
        }
        assert!(EmbeddedAssets.load("avares://Autre/App.axaml").is_none());
        for name in ["Views", "Views/Shell", "Design/Fonts"] {
            let uri = format!("{ROOT}{name}");
            let is_asset = |uri: &String| [".axaml", ".ttf", ".png"].iter().any(|e| uri.ends_with(e)) || !uri[ROOT.len()..].contains('.');
            let expected: Vec<_> = disk.list(&uri).into_iter().filter(is_asset).collect();
            assert_eq!(EmbeddedAssets.list(&uri), expected, "{name}");
        }
    }

    #[test]
    fn the_icon_of_the_window_is_a_png() {
        assert!(icon().is_some_and(|png| png.len() > 1000));
    }
}
