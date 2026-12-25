//! Porte de `MediaUploadTests.cs` (le nom des fichiers a scanner a ses tests dans `radio-server-data`). Ajout de fichiers depuis un poste et ancienne
//! corbeille (ADR-0035, gardee pour les postes de moins de 1.24) sur une racine temporaire.

use std::collections::HashMap;
use std::io;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::sync::Arc;
use std::task::{Context, Poll};

use chrono::TimeDelta;
use radio_audio::CancellationToken;
use radio_audio::analysis::AudioAnalyzer;
use radio_audio::decoding::FfmpegDecoderFactory;
use radio_contracts::{DateTime, ItemKind, MediaQueryDto, MediaUploadRequest, MediaUploadResultDto, text};
use radio_server_core::{MAX_FILE_NAME_LENGTH, MediaUploadService, choose_target, sanitize_file_name};
use radio_server_data::scanning::MediaScanner;
use radio_server_data::{Category, MediaItem, MediaItemCategory, ScanRoot, hash_path, params};
use tokio::io::{AsyncRead, ReadBuf};

use super::shelf::Shelf;
use crate::common::{TempDir, ffmpeg, invalid, sql, touch, write_wav};

struct Fixture {
    shelf: Shelf,
    dir: TempDir,
    music_root: PathBuf,
    jingle_root: PathBuf,
    classics_root: PathBuf,
    classics: i32,
    current: i32,
    jingle: i32,
    news: i32,
}

impl Fixture {
    async fn new() -> Self {
        let shelf = Shelf::new().await;
        let dir = TempDir::new("upload");
        let classics = shelf.category("CLASSIQUES", ItemKind::Music).await;
        let current = shelf.category("CURRENT", ItemKind::Music).await;
        let jingle = shelf.category("JINGLE", ItemKind::Jingle).await;
        let news = shelf.category("NEWS", ItemKind::News).await;
        for (name, kind, category, is_enabled) in [
            ("musique", ItemKind::Music, current, true),
            ("habillage", ItemKind::Jingle, jingle, true),
            ("classiques", ItemKind::Music, classics, true),
            ("inactive", ItemKind::News, news, false),
        ] {
            let path = dir.join(name);
            if is_enabled {
                std::fs::create_dir(&path).unwrap();
            }
            let mut root = ScanRoot {
                station_id: shelf.station,
                path: path.to_str().unwrap().into(),
                is_enabled,
                default_kind: kind,
                default_category_id: Some(category),
                ..Default::default()
            };
            shelf.db().context().add(&mut root).await.unwrap();
        }
        Fixture {
            music_root: dir.join("musique"),
            jingle_root: dir.join("habillage"),
            classics_root: dir.join("classiques"),
            shelf,
            dir,
            classics,
            current,
            jingle,
            news,
        }
    }

    fn scanner(&self, ffmpeg: Option<PathBuf>) -> MediaScanner {
        let analyzer = ffmpeg.map(|path| Arc::new(AudioAnalyzer::new(Arc::new(FfmpegDecoderFactory::new(&path)))));
        MediaScanner::new(self.shelf.db().clone(), analyzer)
    }

    /// Sans analyse.
    fn service(&self) -> MediaUploadService {
        MediaUploadService::new(self.shelf.db(), self.scanner(None))
    }

    fn wav(&self, name: &str, seconds: f64, frequency: f64) -> PathBuf {
        let path = self.dir.join(name);
        write_wav(&path, seconds, 0.3, frequency);
        path
    }

    async fn send(&self, local: &Path, request: MediaUploadRequest) -> MediaUploadResultDto {
        self.try_send(local, request).await.unwrap()
    }

    async fn try_send(&self, local: &Path, request: MediaUploadRequest) -> radio_server_core::Result<MediaUploadResultDto> {
        self.send_by(&self.service(), local, request, "julie").await
    }

    async fn send_by(
        &self,
        service: &MediaUploadService,
        local: &Path,
        mut request: MediaUploadRequest,
        by: &str,
    ) -> radio_server_core::Result<MediaUploadResultDto> {
        let body = tokio::fs::File::open(local).await.unwrap();
        request.length = std::fs::metadata(local).unwrap().len() as i64;
        service.upload(self.shelf.station, &request, body, by).await
    }

    async fn page(&self, query: MediaQueryDto) -> (i32, Vec<i64>) {
        let page = self.shelf.library().page(self.shelf.station, &query).await.unwrap();
        (page.total, page.items.iter().map(|i| i.id).collect())
    }

    async fn count(&self) -> i64 {
        self.shelf.db().context().query::<MediaItem>().count().await.unwrap()
    }
}

fn request(category_id: i32, file_name: &str) -> MediaUploadRequest {
    MediaUploadRequest {
        category_id,
        file_name: file_name.into(),
        ..Default::default()
    }
}

fn files(folder: &Path) -> Vec<String> {
    let names = std::fs::read_dir(folder).unwrap();
    names.map(|e| e.unwrap().file_name().into_string().unwrap()).collect()
}

fn folder_of(result: &MediaUploadResultDto) -> &Path {
    Path::new(&result.stored_path).parent().unwrap()
}

fn name_of(result: &MediaUploadResultDto) -> &str {
    result.stored_path.rsplit('/').next().unwrap()
}

fn filter(filter: &str) -> MediaQueryDto {
    MediaQueryDto {
        filter: Some(filter.into()),
        ..Default::default()
    }
}

fn search(text: &str) -> MediaQueryDto {
    MediaQueryDto {
        text: Some(text.into()),
        ..Default::default()
    }
}

#[tokio::test]
async fn upload_stores_the_file_in_the_category_root_and_completes_the_record() {
    let f = Fixture::new().await;
    let ffmpeg = ffmpeg();
    let analyzed = ffmpeg.is_some();
    let service = MediaUploadService::new(f.shelf.db(), f.scanner(ffmpeg));
    let name = "Angele - Bruxelles je t'aime.wav";
    let local = f.wav(name, 2.0, 440.0);
    let result = f.send_by(&service, &local, request(f.classics, name), "julie").await.unwrap();

    assert!(result.created);
    let stored = f.classics_root.join(name);
    assert_eq!(
        Path::new(&result.stored_path),
        stored,
        "la racine dont la categorie par defaut est CLASSIQUES"
    );
    assert_eq!(files(&f.classics_root), [name], "le fichier partiel a ete renomme");
    let item = &result.item;
    assert_eq!(
        (item.category_id, item.category_name.as_deref()),
        (Some(f.classics), Some("CLASSIQUES"))
    );
    assert_eq!(item.kind, ItemKind::Music);
    // Tags absents : repli sur « Artiste - Titre » du nom de fichier.
    assert_eq!((item.title.as_str(), item.artist.as_str()), ("Bruxelles je t'aime", "Angele"));
    assert!(item.comment.as_deref().unwrap().contains("Ajouté depuis le poste par julie le "));
    assert!(item.is_enabled && !item.is_missing);
    assert_eq!(item.file_size, std::fs::metadata(&local).unwrap().len() as i64);
    if analyzed {
        assert!((1900..=2100).contains(&item.duration_ms));
        assert!(item.analyzed_at.is_some() && item.loudness_lufs.is_some());
        assert_eq!(result.warning, None);
    } else {
        assert!(result.warning.unwrap().contains("analyse impossible"));
    }

    // Visible dans la mediatheque par defaut, avec le texte de recherche.
    assert_eq!(f.page(search("angele bruxelles")).await.1, [item.id]);
    let row = f.shelf.read(item.id).await;
    assert_eq!(row.file_path_hash, hash_path(&result.stored_path));
    assert!(row.content_hash.is_some_and(|h| !h.is_empty()));
}

#[tokio::test]
async fn title_and_artist_from_the_workstation_win_when_file_tags_are_not_kept() {
    let f = Fixture::new().await;
    let local = f.wav("prise brute.wav", 1.5, 440.0);
    let ignored = MediaUploadRequest {
        title: Some("Ignoré".into()),
        artist: Some("Ignoré".into()),
        ..request(f.current, "prise brute.wav")
    };
    let kept = f.send(&local, ignored).await;
    assert_eq!(kept.item.title, "prise brute", "les tags (ici le nom du fichier) font foi");

    let local = f.wav("prise brute 2.wav", 1.5, 660.0);
    let given = MediaUploadRequest {
        keep_file_tags: false,
        title: Some("Jingle du matin".into()),
        artist: Some("Antenne".into()),
        ..request(f.current, "prise brute 2.wav")
    };
    let forced = f.send(&local, given).await;
    assert_eq!(
        (forced.item.title.as_str(), forced.item.artist.as_str()),
        ("Jingle du matin", "Antenne")
    );
    assert_eq!(
        f.page(search("antenne matin")).await.1,
        [forced.item.id],
        "texte de recherche recalcule"
    );
}

#[tokio::test]
async fn root_is_chosen_by_category_then_by_kind_then_first_enabled_and_missing_root_is_refused() {
    let f = Fixture::new().await;
    // Categorie sans racine propre mais de famille Jingle -> racine habillage.
    let sweep = f.shelf.category("SWEEP", ItemKind::Jingle).await;
    let by_kind = f.send(&f.wav("sweep.wav", 1.5, 440.0), request(sweep, "sweep.wav")).await;
    assert_eq!(folder_of(&by_kind), f.jingle_root);
    assert_eq!(by_kind.item.kind, ItemKind::Jingle);

    // Famille News : seule racine News desactivee -> premiere racine active (musique).
    let first = f.send(&f.wav("flash.wav", 1.5, 880.0), request(f.news, "flash.wav")).await;
    assert_eq!(folder_of(&first), f.music_root);
    assert_eq!(first.item.kind, ItemKind::News);

    // Aucune racine active : refus explicite, rien d'ecrit.
    sql(f.shelf.db(), "UPDATE `ScanRoots` SET `IsEnabled` = 0").await;
    let lost = f.try_send(&f.wav("perdu.wav", 1.5, 440.0), request(f.classics, "perdu.wav")).await;
    assert!(invalid(lost).contains("aucune racine de stockage"));

    // Categorie d'une autre station / inconnue.
    let unknown = f.try_send(&f.wav("x.wav", 1.5, 440.0), request(99_999, "x.wav")).await;
    assert!(invalid(unknown).contains("Catégorie"));
}

#[tokio::test]
async fn upload_goes_to_the_folder_where_the_category_or_its_parent_already_has_its_files() {
    // Rangement migré de mAirList : « 3 Hit » (enfant de « 1 MUSIQUE », sans racine propre) a ses fichiers dans classiques/Hit ; la racine de type Musique
    // choisie avant (musique) n'est pas la bonne.
    let f = Fixture::new().await;
    let hit_dir = f.classics_root.join("Hit");
    std::fs::create_dir(&hit_dir).unwrap();
    let music = f.shelf.category("MUSIQUE", ItemKind::Music).await;
    let hit = f.shelf.category_in(f.shelf.station, "HIT", ItemKind::Music, Some(music)).await;
    let superhit = f.shelf.category_in(f.shelf.station, "SUPERHIT", ItemKind::Music, Some(music)).await;
    for (category, path) in [
        (hit, hit_dir.join("a.mp3")),
        (hit, hit_dir.join("b.mp3")),
        (hit, f.music_root.join("egare.mp3")),
        (music, f.classics_root.join("m.mp3")),
    ] {
        let path = path.to_str().unwrap();
        let item = MediaItem {
            file_path: path.into(),
            file_path_hash: hash_path(path),
            ..f.shelf.item("deja la", Some(category), ItemKind::Music)
        };
        f.shelf.add_item(item).await;
    }

    let new = f.send(&f.wav("nouveau-hit.wav", 1.5, 440.0), request(hit, "nouveau-hit.wav")).await;
    assert_eq!(folder_of(&new), hit_dir);
    assert!(Path::new(&new.stored_path).exists());

    // Categorie sans fichier : le dossier de sa famille (parent).
    let other = f.send(&f.wav("superhit.wav", 1.5, 660.0), request(superhit, "superhit.wav")).await;
    assert_eq!(folder_of(&other), f.classics_root);
}

#[test]
fn target_folder_must_exist_and_be_covered_by_an_enabled_root() {
    let category = |id, kind| Category {
        id,
        kind,
        ..Default::default()
    };
    let (hit, jingle) = (category(7, ItemKind::Music), category(8, ItemKind::Jingle));
    let root = |id, path: &str, default_kind, recursive| ScanRoot {
        id,
        path: path.into(),
        default_kind,
        recursive,
        ..Default::default()
    };
    let roots = [
        root(2, "/srv/audio/flat", ItemKind::Jingle, false),
        root(1, "/srv/audio/Musique", ItemKind::Music, true),
    ];
    let choose = |roots: &[ScanRoot], category: &Category, paths: &[&str]| {
        let paths: Vec<String> = paths.iter().map(|p| (*p).to_owned()).collect();
        let exists = |folder: &str| folder != "/srv/audio/Musique/supprime";
        choose_target(roots, category, &paths, exists).map(|(root, folder)| (root.id, folder))
    };
    let found = |id, folder: &str| Some((id, folder.to_owned()));

    let used = [
        "/srv/audio/Musique/HIT/a.mp3",
        "/srv/audio/Musique/HIT/b.mp3",
        "/srv/audio/Musique/c.mp3",
    ];
    assert_eq!(choose(&roots, &hit, &used), found(1, "/srv/audio/Musique/HIT"));
    // Dossier disparu ou hors de toute racine : dossier suivant, sinon la racine choisie par categorie / type.
    let gone = [
        "/srv/audio/Musique/supprime/a.mp3",
        "/srv/audio/Musique/supprime/b.mp3",
        "/autre/x.mp3",
        "/srv/audio/Musique/c.mp3",
    ];
    assert_eq!(choose(&roots, &hit, &gone), found(1, "/srv/audio/Musique"));
    let outside = ["/autre/x.mp3", "/srv/audio/MusiqueBis/y.mp3"];
    assert_eq!(choose(&roots, &hit, &outside), found(1, "/srv/audio/Musique"));
    // Racine non recursive : ses sous-dossiers ne sont pas a elle.
    assert_eq!(
        choose(&roots, &jingle, &["/srv/audio/flat/sous/j.mp3"]),
        found(2, "/srv/audio/flat")
    );
    assert_eq!(choose(&[], &hit, &["/srv/audio/Musique/HIT/a.mp3"]), None);
}

#[tokio::test]
async fn file_names_are_sanitised_and_collisions_get_a_numbered_suffix() {
    let windows = r"C:\Users\flo\Mes titres\Zaho: <Éclairs>*?.MP3";
    assert_eq!(sanitize_file_name(windows), "Zaho Éclairs.MP3");
    assert_eq!(sanitize_file_name("../../etc/passwd.flac"), "passwd.flac");
    assert_eq!(sanitize_file_name("  ..  .wav"), "fichier.wav");
    assert_eq!(sanitize_file_name(""), "fichier");
    let long = sanitize_file_name(&format!("{}.flac", "a".repeat(300)));
    assert_eq!(text::len(&long), MAX_FILE_NAME_LENGTH);
    assert!(long.ends_with(".flac"));
    assert_eq!(sanitize_file_name("con\ttrol\u{1}.ogg"), "control.ogg");

    let f = Fixture::new().await;
    let a = f.send(&f.wav("a.wav", 1.5, 300.0), request(f.classics, "Mon:titre?.wav")).await;
    assert_eq!(name_of(&a), "Montitre.wav");
    let b = f.send(&f.wav("b.wav", 1.5, 500.0), request(f.classics, "Mon:titre?.wav")).await;
    assert_eq!(name_of(&b), "Montitre (2).wav", "meme nom, contenu different");
    let c = f.send(&f.wav("c.wav", 1.5, 700.0), request(f.classics, "Montitre.wav")).await;
    assert_eq!(name_of(&c), "Montitre (3).wav");
    assert!(a.item.id != b.item.id && b.item.id != c.item.id && a.item.id != c.item.id);

    for name in ["sans-extension", "virus.exe"] {
        let bad = f.try_send(&f.wav("d.wav", 1.5, 440.0), request(f.classics, name)).await;
        assert!(invalid(bad).contains("extension"));
    }
    assert_eq!(files(&f.classics_root).len(), 3, "les refus ne laissent rien");
}

#[tokio::test]
async fn length_mismatch_and_empty_body_are_refused_and_leave_no_partial_file() {
    let f = Fixture::new().await;
    let service = f.service();
    let content = std::fs::read(f.wav("court.wav", 1.5, 440.0)).unwrap();
    let short = MediaUploadRequest {
        length: content.len() as i64 + 10,
        ..request(f.classics, "court.wav")
    };
    let short = service.upload(f.shelf.station, &short, content.as_slice(), "julie").await;
    assert!(invalid(short).contains("taille reçue"));
    let empty = service
        .upload(f.shelf.station, &request(f.classics, "vide.wav"), tokio::io::empty(), "julie")
        .await;
    assert!(invalid(empty).contains("vide"));
    assert!(files(&f.classics_root).is_empty());
    assert_eq!(f.count().await, 0);
}

#[tokio::test]
async fn same_content_is_not_stored_twice_and_a_missing_record_is_reattached() {
    let f = Fixture::new().await;
    let name = "Groupe - Original.wav";
    let local = f.wav(name, 1.2, 440.0);
    let first = f.send(&local, request(f.classics, name)).await;
    assert!(first.created);
    let id = first.item.id;

    // Meme contenu sous un autre nom : la copie est effacee, la fiche existante revient avec un avertissement.
    let again = f.send(&local, request(f.current, "copie.wav")).await;
    assert!(!again.created);
    assert_eq!(again.item.id, id);
    assert_eq!(again.item.category_id, Some(f.classics), "la fiche existante n'est pas modifiee");
    assert_eq!(again.stored_path, first.stored_path);
    assert_eq!(again.warning.as_deref(), Some("fichier identique déjà présent : Original"));
    assert_eq!(files(&f.classics_root), [name]);
    assert!(files(&f.music_root).is_empty());

    // Hors diffusion (ancienne corbeille d'un poste de moins de 1.24) : l'avertissement le dit.
    let library = f.shelf.library();
    assert!(library.trash(id).await.unwrap());
    let trashed = f.send(&local, request(f.classics, "copie2.wav")).await;
    assert!(trashed.warning.unwrap().contains("(hors diffusion)"));
    assert!(library.restore(id).await.unwrap());

    // Fichier disparu du serveur puis renvoye depuis le poste : la fiche (marqueurs manuels, historique) est reliee au nouveau fichier.
    std::fs::remove_file(&first.stored_path).unwrap();
    sql(
        f.shelf.db(),
        "UPDATE `MediaItems` SET `IsMissing` = 1, `CueInMs` = 1234, `PlayCount` = 7",
    )
    .await;
    let new_name = "Groupe - Original (2026).wav";
    let back = f.send_by(&f.service(), &local, request(f.current, new_name), "marc").await.unwrap();
    assert!(!back.created);
    assert_eq!(back.item.id, id);
    assert!(!back.item.is_missing);
    assert_eq!(back.item.category_id, Some(f.current), "la categorie demandee s'applique");
    assert_eq!(back.item.cues.cue_in_ms, 1234, "marqueur manuel conserve");
    assert_eq!(back.item.play_count, 7);
    assert_eq!(Path::new(&back.item.file_path), f.music_root.join(new_name));
    assert!(back.item.comment.unwrap().contains("par marc"));
    assert!(back.warning.unwrap().contains("fichier retrouvé"));
    assert_eq!(f.count().await, 1, "pas de seconde fiche");
}

#[tokio::test]
async fn a_reattached_record_loses_the_secondary_category_that_becomes_its_primary_and_those_of_another_nature() {
    // Categories secondaires : la fiche reliee prend la categorie demandee ; elle ne la garde pas aussi en secondaire, et une nature nouvelle retire les
    // secondaires qu'elle n'admet plus.
    let f = Fixture::new().await;
    let local = f.wav("Groupe - Double.wav", 1.1, 523.0);
    let id = f.send(&local, request(f.classics, "Groupe - Double.wav")).await.item.id;
    for (number, secondary, category, kind) in [
        (2, f.current, f.current, ItemKind::Music),
        (3, f.classics, f.jingle, ItemKind::Jingle),
    ] {
        std::fs::remove_file(f.shelf.read(id).await.file_path).unwrap();
        let mut db = f.shelf.db().context();
        let item = db.query::<MediaItem>().filter("`Id` = ?", params![id]);
        item.update("`IsMissing` = ?", params![true]).await.unwrap();
        db.query::<MediaItemCategory>().delete().await.unwrap();
        let mut row = MediaItemCategory {
            media_item_id: id,
            category_id: secondary,
            ..Default::default()
        };
        db.add(&mut row).await.unwrap();

        let back = f.send(&local, request(category, &format!("Groupe - Double ({number}).wav"))).await;
        assert_eq!(back.item.id, id);
        assert_eq!((back.item.category_id, back.item.kind), (Some(category), kind));
        assert_eq!(back.item.secondary_category_ids, Some(Vec::new()));
        assert!(f.shelf.categories_of(id).await.1.is_empty());
    }
}

#[tokio::test]
async fn old_poste_trash_puts_items_out_of_rotation_hides_them_and_restore_brings_them_back() {
    let f = Fixture::new().await;
    let library = f.shelf.library();
    let a = f
        .send(&f.wav("Un - Deux.wav", 1.5, 330.0), request(f.classics, "Un - Deux.wav"))
        .await;
    let b = f
        .send(&f.wav("Trois - Quatre.wav", 1.5, 550.0), request(f.classics, "Trois - Quatre.wav"))
        .await;
    let (a, stored, b) = (a.item.id, a.stored_path, b.item.id);

    assert!(library.trash(a).await.unwrap());
    assert!(!library.trash(a).await.unwrap(), "deja a la corbeille");
    assert!(!library.trash(999_999).await.unwrap(), "inconnu");
    assert!(Path::new(&stored).exists(), "le fichier reste sur le disque");

    assert_eq!(f.page(MediaQueryDto::default()).await.1, [b]);
    assert_eq!(f.page(filter("live")).await.1, [b]);
    let category = MediaQueryDto {
        category_id: Some(f.classics),
        ..Default::default()
    };
    assert_eq!(f.page(category).await.0, 1);
    assert_eq!(f.page(search("deux")).await.0, 0, "la recherche par defaut ignore la corbeille");
    assert_eq!(f.page(filter("trash")).await.1, [a]);
    assert_eq!(f.page(filter("all")).await.0, 2);
    let tree = library.tree(f.shelf.station).await.unwrap();
    assert_eq!(tree.total, 1);
    let nodes: HashMap<&str, _> = tree.nodes.iter().map(|n| (n.key.as_str(), n)).collect();
    assert_eq!((nodes["trash"].count, nodes["trash"].filter.as_deref()), (1, Some("trash")));
    assert_eq!(nodes[format!("cat:{}", f.classics).as_str()].count, 1);
    assert!(!library.detail(a).await.unwrap().unwrap().is_enabled);

    // Un element a la corbeille dont le fichier disparait reste dans la corbeille (pas seulement dans « manquants »).
    let missing = async |value: i32| {
        sql(
            f.shelf.db(),
            &format!("UPDATE `MediaItems` SET `IsMissing` = {value} WHERE `Id` = {a}"),
        )
        .await
    };
    missing(1).await;
    assert_eq!(f.page(filter("trash")).await.0, 1);
    assert_eq!(f.page(filter("disabled")).await.0, 0, "« hors diffusion » = fichier present");
    missing(0).await;

    assert!(library.restore(a).await.unwrap());
    assert!(!library.restore(a).await.unwrap(), "deja actif");
    assert!(!library.restore(999_999).await.unwrap());
    assert_eq!(f.page(MediaQueryDto::default()).await.0, 2);
    let tree = library.tree(f.shelf.station).await.unwrap();
    assert_eq!(tree.nodes.iter().find(|n| n.key == "trash").unwrap().count, 0);
}

#[tokio::test]
async fn watcher_rescan_of_an_uploaded_file_keeps_the_operator_title_and_note() {
    // La surveillance repasse derriere l'ajout (meme fichier, inchange) : elle ne doit pas remplacer ce que le poste a pose.
    let f = Fixture::new().await;
    let given = MediaUploadRequest {
        keep_file_tags: false,
        title: Some("Titre du poste".into()),
        artist: Some("Artiste du poste".into()),
        ..request(f.classics, "brut.wav")
    };
    let service = MediaUploadService::new(f.shelf.db(), f.scanner(ffmpeg()));
    let sent = f.send_by(&service, &f.wav("brut.wav", 1.5, 440.0), given, "julie").await.unwrap();
    let mut db = f.shelf.db().context();
    let root = db
        .query::<ScanRoot>()
        .filter("`Path` = ?", params![f.classics_root.to_str().unwrap()]);
    let root = root.first().await.unwrap().unwrap();
    let scanner = f.scanner(ffmpeg());
    let cancel = CancellationToken::new();
    let rescan = async || {
        scanner
            .scan_file(&root, &sent.stored_path, true, false, &cancel)
            .await
            .unwrap()
            .unwrap()
    };
    let rescanned = rescan().await;
    assert_eq!(rescanned.id, sent.item.id);
    assert_eq!(
        (rescanned.title.as_str(), rescanned.artist.as_str()),
        ("Titre du poste", "Artiste du poste")
    );
    assert!(rescanned.comment.unwrap().contains("Ajouté depuis le poste"));
    assert_eq!(rescanned.category_id, Some(f.classics));

    // Fichier reellement modifie : le scan relit bien.
    let stored = Path::new(&sent.stored_path);
    write_wav(stored, 3.0, 0.3, 440.0);
    touch(stored, DateTime::utc_now() + TimeDelta::minutes(1));
    let changed = rescan().await;
    assert!(changed.file_size > rescanned.file_size);
    assert_eq!(changed.title, "brut", "un fichier change est relu comme par la surveillance");
}

/// Corrige : un nom de moins de 200 caracteres mais de plus de 255 octets (accents, emoji) faisait echouer l'ajout et laissait le fichier partiel.
#[tokio::test]
async fn a_name_too_long_for_the_disk_is_shortened() {
    let f = Fixture::new().await;
    let name = format!("{}.wav", "é".repeat(190));
    let sent = f.send(&f.wav("long.wav", 1.5, 440.0), request(f.classics, &name)).await;
    assert!(Path::new(&sent.stored_path).exists());
    assert!(name_of(&sent).len() <= 255 && name_of(&sent).ends_with("é.wav"));
    assert_eq!(files(&f.classics_root).len(), 1);
}

/// Un envoi abandonne par le poste ne laisse rien dans la mediatheque.
#[tokio::test]
async fn an_upload_dropped_halfway_leaves_no_partial_file() {
    struct Stuck(bool);
    impl AsyncRead for Stuck {
        fn poll_read(mut self: Pin<&mut Self>, _: &mut Context<'_>, buf: &mut ReadBuf<'_>) -> Poll<io::Result<()>> {
            if std::mem::replace(&mut self.0, true) {
                return Poll::Pending;
            }
            buf.put_slice(b"debut");
            Poll::Ready(Ok(()))
        }
    }
    let f = Fixture::new().await;
    let service = f.service();
    let request = request(f.classics, "coupe.wav");
    let upload = service.upload(f.shelf.station, &request, Stuck(false), "julie");
    let waited = tokio::time::timeout(std::time::Duration::from_millis(300), upload).await;
    assert!(waited.is_err());
    crate::common::http::eventually("menage", || files(&f.classics_root).is_empty()).await;
    assert_eq!(f.count().await, 0);
}
