//! Mediatheque : `scan`, `analyze`, `search`, `stream`, `command`, `mask`, `stats`, `media`.

use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicI32, Ordering};
use std::time::Instant;

use radio_audio::CancellationToken;
use radio_automation::PlaylistEntry;
use radio_automation::actions::ActionList;
use radio_contracts::text::upper;
use radio_contracts::{DateTime, ItemKind, MediaDeleteRequest, MediaSearchRequest, week_masks};
use radio_server_core::administration::MediaAdminService;
use radio_server_core::scheduling::SchedulingService;
use radio_server_core::{DeletionAuthor, MediaDeletionService, MediaLibraryService};
use radio_server_data::scanning::{FileProcessed, MediaScanner, MediaWatcher, ScanOptions, ScanProgress, read_tags};
use radio_server_data::{
    Category, MediaItem, RadioDbContext, ScanRoot, ScanRun, Station, Tracked, hash_path, media_search, normalize_search_text, params,
};

use super::format::{self, days_hms, mm_ss};
use super::{COMMAND_LINE, Cli};
use crate::error::{HostError, Result};
use crate::signals::stop_requested;

pub async fn scan(cli: &Cli<'_>, station: &str, directory: Option<&str>) -> Result<u8> {
    let station = cli.station(station).await?;
    let db = cli.db()?;
    let roots = match directory {
        Some(directory) => vec![root_of(cli, &station, &format::full_path(directory)).await?],
        None => MediaAdminService::new(db).enabled_roots(station.id).await?,
    };
    if roots.is_empty() {
        tracing::warn!("Aucune racine de scan : `root add` d'abord");
        return Ok(1);
    }
    let mut options = ScanOptions {
        analyze: !cli.options.has("no-analyze"),
        force_reanalyze: cli.options.has("force"),
        keep_metadata: cli.options.has("keep-metadata"),
        max_parallel_analysis: usize::try_from(cli.options.int("parallel", 0)).unwrap_or(0),
        ..Default::default()
    };
    let analyzer = cli.settings.analyzer().filter(|_| options.analyze);
    if options.analyze && analyzer.is_none() {
        tracing::warn!("ffmpeg introuvable : scan sans analyse (RADIO_FFMPEG pour le designer)");
        options.analyze = false;
    }
    let mut watchers = Vec::new();
    for root in roots {
        let scanner = MediaScanner::new(db.clone(), analyzer.clone());
        let start = Instant::now();
        let run = scanner.scan(&root, &options, Some(progress()), &CancellationToken::new()).await?;
        tracing::info!(
            "Scan {} : {} fichiers, +{} ~{} doublons {} manquants {} erreurs {} en {:.1} s",
            root.path,
            run.files_seen,
            run.added,
            run.updated,
            run.duplicates,
            run.missing,
            run.errors,
            start.elapsed().as_secs_f64()
        );
        if cli.options.has("watch") {
            let excluded = MediaScanner::foreign_roots_under(db, &root).await?;
            let watcher = MediaWatcher::new(root, scanner, None, excluded, Some(watched()));
            watchers.push(watcher.map_err(|error| HostError::Other("System.IO.IOException", error.to_string()))?);
        }
    }
    if !watchers.is_empty() {
        tracing::info!("Surveillance active sur {} racine(s). Ctrl+C pour arreter.", watchers.len());
        stop_requested(0).cancelled().await;
        for watcher in watchers {
            watcher.stop().await;
        }
    }
    Ok(0)
}

/// Un dossier qui n'est pas une racine enregistree se scanne aussi.
async fn root_of(cli: &Cli<'_>, station: &Station, path: &str) -> Result<ScanRoot> {
    let mut db = cli.db()?.context();
    let known = db
        .query::<ScanRoot>()
        .filter("`StationId` = ? AND `Path` = ?", params![station.id, path])
        .first()
        .await?;
    Ok(known.unwrap_or_else(|| ScanRoot {
        station_id: station.id,
        path: path.to_owned(),
        ..Default::default()
    }))
}

/// Une ligne tous les 100 fichiers.
fn progress() -> Arc<dyn Fn(ScanProgress) + Send + Sync> {
    let last = AtomicI32::new(0);
    Arc::new(move |p| {
        if last.swap(p.seen / 100, Ordering::Relaxed) != p.seen / 100 {
            tracing::info!(
                "  {} vus, {} ajoutes, {} mis a jour, {} doublons, {} erreurs",
                p.seen,
                p.added,
                p.updated,
                p.duplicates,
                p.errors
            );
        }
    })
}

fn watched() -> FileProcessed {
    Arc::new(|path, item| match item {
        Some(item) => tracing::info!("Surveillance : {path} -> {} - {}", item.artist, item.title),
        None => tracing::info!("Surveillance : {path} -> supprime"),
    })
}

pub fn analyze(cli: &Cli<'_>, path: &str) -> Result<u8> {
    let analyzer = cli
        .settings
        .analyzer()
        .ok_or_else(|| HostError::invalid("ffmpeg introuvable (RADIO_FFMPEG)."))?;
    let start = Instant::now();
    let r = analyzer.analyze_file(path, &CancellationToken::new())?;
    let tags = read_tags(path);
    let known = |value: Option<i32>| value.map(|v| v.to_string()).unwrap_or_default();
    let or_none = |value: Option<i32>| value.map_or_else(|| "—".to_owned(), |ms| format!("{ms} ms"));
    let (codec, rate, bitrate) = (tags.codec.unwrap_or_default(), known(tags.sample_rate), known(tags.bitrate_kbps));
    say!("{} - {}  [{codec} {rate} Hz {bitrate} kbps]", tags.artist, tags.title);
    say!("Duree         : {}.{:03}", mm_ss(r.duration_ms.into()), r.duration_ms % 1000);
    // Un fichier muet mesure moins l'infini.
    let loudness = if r.integrated_lufs.is_finite() {
        format!("{:.1} LUFS", r.integrated_lufs)
    } else {
        "fichier muet".to_owned()
    };
    let peak = if r.true_peak_dbtp.is_finite() {
        format!("{:.1} dBTP", r.true_peak_dbtp)
    } else {
        "aucun".to_owned()
    };
    say!(
        "Loudness      : {loudness}  LRA {:.1} LU  true peak {peak}  ReplayGain {} dB",
        r.loudness_range_lu,
        signed_gain(r.replay_gain_db)
    );
    say!("Cue-in        : {} ms   cue-out : {} ms", r.cues.cue_in_ms, r.cues.cue_out_ms);
    let (fade_in, outro, segue) = (
        or_none(r.cues.fade_in_end_ms),
        or_none(r.cues.outro_start_ms),
        or_none(r.cues.segue_ms),
    );
    say!("Fade-in       : {fade_in}   outro : {outro}   segue : {segue}");
    say!("Analyse en {:.2} s", start.elapsed().as_secs_f64());
    Ok(0)
}

/// `+0.0;-0.0` ; ce qui s'arrondit a zero est positif.
fn signed_gain(db: f64) -> String {
    let text = radio_contracts::text::fixed(db.abs(), 1);
    if db < 0.0 && text != "0.0" {
        format!("-{text}")
    } else {
        format!("+{text}")
    }
}

pub async fn search(cli: &Cli<'_>, station: &str, text: &str) -> Result<u8> {
    let station = cli.station(station).await?;
    let request = MediaSearchRequest {
        station_id: station.id,
        text: Some(text.to_owned()),
        kind: cli.options.get("kind").and_then(ItemKind::parse),
        take: cli.options.int("take", 50),
        ..Default::default()
    };
    let start = Instant::now();
    let found = media_search::run(&mut cli.db()?.context(), &request).await?;
    for m in &found {
        let loudness = m.loudness_lufs.map(|lufs| format!("{lufs:.1} LUFS")).unwrap_or_default();
        say!(
            "{:>6}  {:<10} {:<28} {:<40} {}  {loudness}",
            m.id,
            m.kind,
            m.artist,
            m.title,
            mm_ss(m.duration_ms.into())
        );
    }
    say!("{} resultat(s) en {} ms", found.len(), start.elapsed().as_millis());
    Ok(0)
}

pub async fn add_stream(cli: &Cli<'_>, station: &str, name: &str, url: &str) -> Result<u8> {
    let station = cli.station(station).await?;
    if !PlaylistEntry::is_url_path(Some(url)) {
        return Err(HostError::argument(
            "URL attendue (http://, https://, icecast://, srt://, rtmp://, rtsp://, udp://)",
        ));
    }
    let duration_ms = cli.options.int("duration", 3600).max(1).saturating_mul(1000);
    let id = save_element(cli, &station, ItemKind::Stream, name, url, duration_ms).await?;
    tracing::info!("Flux #{id} « {name} » : {url} ({} s nominal)", duration_ms / 1000);
    Ok(0)
}

pub async fn add_command(cli: &Cli<'_>, station: &str, name: &str) -> Result<u8> {
    let station = cli.station(station).await?;
    let actions = cli
        .options
        .get("actions")
        .ok_or_else(|| HostError::argument("--actions \"Action1; Action2\" obligatoire"))?
        .trim();
    // Valide la syntaxe avant d'ecrire.
    ActionList::parse_text(actions, None)?;
    let path = format!("{}{actions}", PlaylistEntry::COMMAND_SCHEME);
    let id = save_element(cli, &station, ItemKind::Command, name, &path, 0).await?;
    tracing::info!("Commande #{id} « {name} » : {actions}");
    Ok(0)
}

/// Un element sans fichier (ADR-0030), reconnu a son chemin : le meme chemin met a jour la meme fiche.
async fn save_element(cli: &Cli<'_>, station: &Station, kind: ItemKind, name: &str, path: &str, duration_ms: i32) -> Result<i64> {
    let mut db = cli.db()?.context();
    let category = match cli.options.get("category") {
        Some(code) => Some(category(&mut db, station.id, code).await?.id),
        None => None,
    };
    let hash = hash_path(path);
    let known = db
        .query::<MediaItem>()
        .filter("`StationId` = ? AND `FilePathHash` = ?", params![station.id, &hash]);
    let known = known.tracked_first().await?;
    let fill = |item: &mut MediaItem| {
        item.kind = kind;
        item.title = name.to_owned();
        item.artist = String::new();
        item.duration_ms = duration_ms;
        item.auto_cue_out_ms = Some(duration_ms);
        item.category_id = category;
        item.is_enabled = true;
        item.is_missing = false;
        item.updated_at = DateTime::utc_now();
        item.search_text = normalize_search_text(&[Some(""), Some(name), None, None]);
    };
    if let Some(mut item) = known {
        fill(&mut item);
        db.update(&mut item).await?;
        return Ok(item.id);
    }
    let mut item = MediaItem {
        station_id: station.id,
        file_path: path.to_owned(),
        file_path_hash: hash,
        ..Default::default()
    };
    fill(&mut item);
    db.add(&mut item).await?;
    Ok(item.id)
}

pub async fn category(db: &mut RadioDbContext, station_id: i32, code: &str) -> Result<Category> {
    let found = db
        .query::<Category>()
        .filter("`StationId` = ? AND `Code` = ?", params![station_id, upper(code)])
        .first()
        .await?;
    found.ok_or_else(|| HostError::argument(format!("Categorie inconnue : {code}")))
}

/// Lignes « id;masque168 » (restrictions mAirList converties).
pub async fn import_masks(cli: &Cli<'_>, station: &str, file: &str) -> Result<u8> {
    let station = cli.station(station).await?;
    let mut db = cli.db()?.context();
    let mut changed: Vec<Tracked<MediaItem>> = Vec::new();
    for (number, line) in format::import_lines(file)? {
        let mut fields = line.split(';').map(str::trim);
        let id = fields.next().and_then(|id| id.parse::<i64>().ok());
        let mask = fields.next().filter(|mask| is_week_mask(mask));
        let (Some(id), Some(mask)) = (id, mask) else {
            return Err(HostError::argument(format!(
                "Ligne {number} : attendu « id;masque de 168 caracteres 0/1 »"
            )));
        };
        // Une fiche citee deux fois garde le dernier masque.
        if let Some(item) = changed.iter_mut().find(|item| item.id == id) {
            set_mask(item, mask);
            continue;
        }
        let Some(mut item) = item_query(&mut db, station.id, id).tracked_first().await? else {
            tracing::warn!("Ligne {number} : element #{id} inconnu, ignore");
            continue;
        };
        set_mask(&mut item, mask);
        changed.push(item);
    }
    let mut save = db.save();
    for item in &mut changed {
        save.update(item);
    }
    save.commit().await?;
    tracing::info!("{} masque(s) de diffusion importe(s)", changed.len());
    Ok(0)
}

fn item_query(db: &mut RadioDbContext, station_id: i32, id: i64) -> radio_server_data::Query<'_, MediaItem> {
    db.query::<MediaItem>()
        .filter("`Id` = ? AND `StationId` = ?", params![id, station_id])
}

fn is_week_mask(mask: &str) -> bool {
    mask.len() == week_masks::LENGTH as usize && week_masks::is_valid(Some(mask))
}

fn set_mask(item: &mut MediaItem, mask: &str) {
    item.week_mask = week_masks::normalize(Some(mask)).map(str::to_owned);
    item.daypart_hours_mask = 0;
    item.daypart_days_mask = 0;
    item.updated_at = DateTime::utc_now();
}

/// Masque de diffusion de 168 heures (ADR-0028).
pub async fn mask(cli: &Cli<'_>, station: &str, id: &str) -> Result<u8> {
    let station = cli.station(station).await?;
    let id: i64 = format::number(id)?;
    let mut db = cli.db()?.context();
    let item = item_query(&mut db, station.id, id).tracked_first().await?;
    let mut item = item.ok_or_else(|| HostError::argument(format!("Element #{id} inconnu pour {}", station.code)))?;
    let before = item
        .week_mask
        .clone()
        .unwrap_or_else(|| week_masks::from_legacy(item.daypart_hours_mask, item.daypart_days_mask));
    let mut mask = before;
    let options = cli.options;
    if options.has("clear") {
        mask = week_masks::full();
    }
    if let Some(set) = options.get("set") {
        if !is_week_mask(set) {
            return Err(HostError::argument("--set attend 168 caracteres 0/1"));
        }
        mask = set.to_owned();
    }
    for (option, allowed) in [("allow", true), ("deny", false)] {
        if let Some(spec) = options.get(option) {
            mask = apply_hours(&mask, spec, allowed)?;
        }
    }
    if ["clear", "set", "allow", "deny"].iter().any(|option| options.has(option)) {
        if mask.bytes().all(|b| b == b'0') {
            return Err(HostError::argument("Le masque ne laisse aucune heure de diffusion"));
        }
        set_mask(&mut item, &mask);
        db.update(&mut item).await?;
    }
    let unrestricted = if item.week_mask.is_none() { " (aucune restriction)" } else { "" };
    let allowed = week_masks::count(item.week_mask.as_deref());
    say!(
        "#{} {} - {} : {allowed}/168 heures diffusables{unrestricted}",
        item.id,
        item.artist,
        item.title
    );
    say!("        0         1         2");
    say!("        012345678901234567890123");
    for day in [1, 2, 3, 4, 5, 6, 0] {
        let start = week_masks::index(day, 0);
        let hours = mask.get(start..start + 24).unwrap_or_default().replace('1', "#").replace('0', ".");
        say!("  {}   {hours}", format::day_label(day));
    }
    Ok(0)
}

fn apply_hours(mask: &str, spec: &str, allowed: bool) -> Result<String> {
    let (days, hours) = spec
        .trim()
        .split_once(' ')
        .ok_or_else(|| HostError::argument("Attendu « jours heures », ex. \"lun,mar 6-9\" ou \"all 0-5\""))?;
    let hours = format::hours(hours.trim())?;
    let mut mask = mask.to_owned();
    for day in format::days(days)? {
        for hour in &hours {
            if !(0..24).contains(hour) {
                return Err(HostError::argument(format!("Heure inconnue : {hour} (0-23)")));
            }
            mask = week_masks::set(Some(&mask), day, *hour, allowed);
        }
    }
    Ok(mask)
}

pub async fn stats(cli: &Cli<'_>, station: &str) -> Result<u8> {
    let station = cli.station(station).await?;
    let mut db = cli.db()?.context();
    let sql = "SELECT COUNT(*), CAST(COALESCE(SUM(`IsMissing`), 0) AS SIGNED), COUNT(`DuplicateOfId`), COUNT(`AnalyzedAt`) FROM `MediaItems` WHERE `StationId` = ?";
    let (all, missing, duplicates, analyzed) = db
        .rows::<(i64, i64, i64, i64)>(sql, &params![station.id])
        .await?
        .pop()
        .unwrap_or_default();
    say!(
        "Station {} : {all} elements, {missing} manquants, {duplicates} doublons, {analyzed} analyses",
        station.code
    );
    let sql =
        "SELECT `Kind`, COUNT(*), CAST(COALESCE(SUM(`DurationMs`), 0) AS SIGNED) FROM `MediaItems` WHERE `StationId` = ? GROUP BY `Kind`";
    for (kind, count, duration) in db.rows::<(i32, i64, i64)>(sql, &params![station.id]).await? {
        say!("  {:<10} {count:>6}  {}", ItemKind::from_value(kind), days_hms(duration));
    }
    let last = db
        .query::<ScanRun>()
        .filter("`StationId` = ?", params![station.id])
        .order_by("`StartedAt` DESC")
        .first()
        .await?;
    if let Some(last) = last {
        let at = last.started_at.naive().format("%Y-%m-%d %H:%M:%SZ");
        say!(
            "  dernier scan {at} : {} vus, +{} ~{}, {} erreurs",
            last.files_seen,
            last.added,
            last.updated,
            last.errors
        );
    }
    Ok(0)
}

/// Suppression definitive (complement ADR-0035), memes regles et meme audit que l'API. Sans `--confirm`, l'apercu seul : rien n'est ecrit.
pub async fn delete(cli: &Cli<'_>, station: &str, ids: &[&str]) -> Result<u8> {
    let station = cli.station(station).await?;
    let ids = ids.iter().map(|id| format::number(id)).collect::<Result<Vec<i64>>>()?;
    let db = cli.db()?;
    let scheduler = Arc::new(SchedulingService::new(db.clone()));
    let deletion = MediaDeletionService::new(db, scheduler, [cli.settings.voice_track_root.clone()], None);
    let request = MediaDeleteRequest {
        ids,
        confirmed: cli.options.has("confirm"),
    };
    let author = DeletionAuthor {
        user: COMMAND_LINE.to_owned(),
        remote: None,
        from: Some(crate::configuration::machine_name()),
    };
    let result = deletion.delete(station.id, &request, &author).await?;
    if result.ignored > 0 {
        tracing::warn!("{} element(s) inconnu(s) pour {}", result.ignored, station.code);
    }
    for refused in &result.refused {
        tracing::warn!("#{} {} : non supprime, {}", refused.id, refused.label, refused.reason);
    }
    if !result.applied {
        let Some(question) = &result.confirm_question else {
            tracing::warn!("Rien a supprimer");
            return Ok(1);
        };
        say!("{question}");
        say!("{}", result.confirm_detail.as_deref().unwrap_or_default());
        say!("Rien n'a ete supprime : relancez avec --confirm pour supprimer definitivement.");
        return Ok(1);
    }
    for deleted in &result.deleted {
        tracing::info!(
            "#{} {} supprime ({} : {})",
            deleted.id,
            deleted.label,
            deleted.file_path,
            deleted.file
        );
    }
    if result.lines_replaced + result.lines_removed > 0 {
        tracing::info!(
            "Heures a venir : {} ligne(s) remplacee(s), {} retiree(s) ou videe(s)",
            result.lines_replaced,
            result.lines_removed
        );
    }
    for note in result.notes.iter().flatten() {
        tracing::warn!("{note}");
    }
    Ok(u8::from(result.deleted.is_empty() || !result.refused.is_empty()))
}

/// Remet en diffusion une fiche hors diffusion (ancienne corbeille, migration).
pub async fn restore(cli: &Cli<'_>, station: &str, id: &str) -> Result<u8> {
    let station = cli.station(station).await?;
    let id: i64 = format::number(id)?;
    let db = cli.db()?;
    let item = item_query(&mut db.context(), station.id, id).first().await?;
    let item = item.ok_or_else(|| HostError::argument(format!("Element #{id} inconnu pour {}", station.code)))?;
    let (artist, title) = (&item.artist, &item.title);
    if !MediaLibraryService::new(db).restore(id).await? {
        tracing::warn!("#{id} {artist} - {title} : deja diffusable");
        return Ok(1);
    }
    tracing::info!("#{id} {artist} - {title} : remis en diffusion");
    let details = format!("#{id} {artist} – {title} : remis en diffusion");
    super::audit(cli, COMMAND_LINE, "media.restore", Some(station.id), &details).await?;
    Ok(0)
}

pub fn trash() -> u8 {
    tracing::error!(
        "media trash n'existe plus (plus de corbeille) : media delete <station> <id> [--confirm] supprime definitivement la fiche et son fichier"
    );
    super::UNKNOWN
}

/// Nom de fichier d'un chemin.
pub fn file_name(path: &str) -> String {
    Path::new(path)
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_default()
}
