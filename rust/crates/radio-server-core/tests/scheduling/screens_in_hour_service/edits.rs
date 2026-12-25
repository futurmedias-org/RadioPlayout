//! Porte de `ScreensInHourServiceTests.Edits.cs` : ecrans dans une heure du LOG (contrat 1.34, complement ADR-0026 du 2026-11-17). Retirer un spot de l'ecran depuis l'heure
//! (meme rang dans l'heure d'ecran, doublons compris, rapprochement du chargeur intact), deplacer l'ecran entier, ecriture d'un seul tenant face au chargeur, « Monter » la
//! ligne qui suit un ecran. L'interception des transactions du C# est remplacee par `LogLoader::with_before_take`.

use radio_contracts::{ConflictSeverity, ScheduleConflictDto, ScreenMovePreviewDto, ScreenMoveTiming, screen_blocks};
use radio_server_core::scheduling::scheduling_service::{HourClaim, ScreenLineRemoval, TestHook, claim_hour};
use radio_server_data::LogHourRow;

use super::*;
use crate::common::sql;
use crate::library_station::{not_found, once};

const STEVEN: Author<'static> = Author {
    by: Some("steven"),
    from: Some("poste-1"),
};

pub(super) fn before() -> DateTime {
    t0() - hours(1)
}

/// 13 h a Paris, la deuxieme heure generee.
fn h1() -> DateTime {
    t0() + hours(1)
}

impl Station {
    /// Le chargement automatique, lance au milieu d'une edition.
    fn loading(&self, store: &Arc<dyn LoaderPlaylist>, now: DateTime) -> TestHook {
        let (loader, store, id) = (self.st.loader(), store.clone(), self.id);
        once(move || async move {
            loader.load_due_hours(id, &store, now, minutes(20)).await.unwrap();
        })
    }

    pub(super) async fn take_out(&self, hour: DateTime, list: i32, entry: i64) -> ScreenLineRemoval {
        let done = self
            .svc
            .remove_screen_line_from_hour(self.id, hour, list, entry, before(), STEVEN)
            .await;
        done.unwrap()
    }

    async fn move_screen(&self, hour: DateTime, list: i32, to: usize, version: Option<i32>, timing: ScreenMoveTiming) -> Moved {
        let to = i32::try_from(to).unwrap_or(i32::MAX);
        let moved = self
            .svc
            .move_screen_in_hour(self.id, hour, list, to, version, before(), STEVEN, timing);
        moved.await
    }

    async fn move_line(&self, entry: i64, to: usize) -> Vec<LogEntryDto> {
        let moved = self.svc.move_entry(self.id, entry, to as i32, STEVEN, None).await;
        moved.unwrap().entries
    }
}

type Moved = Result<LogHourDto, SchedulingError>;

fn contiguous(entries: &[LogEntryDto], list: i32) -> bool {
    screen_blocks::is_contiguous(entries, list, |e| e.screen_list_id)
}

fn index_of(entries: &[LogEntryDto], id: i64) -> usize {
    entries.iter().position(|e| e.id == id).unwrap()
}

fn titles(rows: &[LogEntryRow]) -> Vec<&str> {
    rows.iter().map(|r| r.title.as_str()).collect()
}

/// Les lignes de playlist d'une heure (et d'un ecran, par le code de sa liste).
fn on_air(store: &Arc<dyn LoaderPlaylist>, hour: DateTime, note: Option<&str>) -> Vec<PlaylistEntry> {
    let mut lines = snapshot(store);
    lines.retain(|e| e.log_hour_utc == Some(hour) && note.is_none_or(|n| e.note.as_deref() == Some(n)));
    lines
}

fn air_media(lines: &[PlaylistEntry]) -> Vec<Option<i64>> {
    lines.iter().map(|e| e.media_item_id).collect()
}

fn missing_screens(hour: &LogHourDto) -> Vec<&ScheduleConflictDto> {
    let missing = hour.conflicts.iter().filter(|c| c.kind == ScheduleConflictKind::ScreenMissing);
    missing.collect()
}

/// Les identifiants sans le rang `k`.
fn without(rows: &[LogEntryRow], k: usize) -> Vec<i64> {
    let mut left = row_ids(rows);
    left.remove(k);
    left
}

#[tokio::test(flavor = "multi_thread")]
async fn removing_a_spot_from_the_hour_removes_the_same_rank_in_the_screen_and_keeps_the_booking_and_the_loader_links() {
    const K: usize = 2;
    let s = Station::new().await;
    let campaign = s.campaign().await;
    s.st.generate(t0(), 3, &all_lists(5)).await;
    let hour = h1(); // le passage reserve
    // Le creneau de l'ecran tire dans la categorie : la ligne d'un passage reserve (libelle « PUB · campagne ») est posee ici, dans l'ecran et sa copie.
    let screen = s.st.rows_of(s.pub15, hour).await;
    let copies = s.copies(s.pub15, hour).await;
    assert!(copies.len() > K + 1, "le spot est au milieu de l'ecran");
    let mut db = s.st.context();
    let booked_lines = db
        .query::<LogEntryRow>()
        .filter("`Id` IN (?, ?)", params![copies[K].id, screen[K].id]);
    booked_lines.update("`SourceLabel` = 'PUB · Garage'", params![]).await.unwrap();
    let (booked, others) = (s.booked(campaign).await, s.other_hours(hour).await);
    let version = s.hour(hour).await.version;

    let done = s.take_out(hour, s.pub15, copies[K].id).await;

    assert_eq!(done.screen_name, H15);
    assert_eq!(done.campaign.as_deref(), Some("Garage"));
    let label = media_delete_rules::label(Some(&copies[K].artist), Some(&copies[K].title));
    assert_eq!(done.removed, label);
    assert!(!done.screen_emptied);
    let after = s.st.rows_of(s.pub15, hour).await;
    assert_eq!(
        row_ids(&after),
        without(&screen, K),
        "le meme rang est retire, les autres lignes gardent ordre et identifiants"
    );
    let left = of_screen(&done.hour, s.pub15);
    assert_eq!(
        media_ids(&left),
        row_media(&after),
        "les copies suivent l'ecran, dans le meme ordre"
    );
    assert_eq!(left[0].timing, 1, "l'heure fixe de l'ecran reste sur sa premiere copie");
    let own = s.st.hour_of(s.pub15, hour).await;
    assert!(own.is_manually_edited);
    assert_eq!(own.edited_by.as_deref(), Some("steven"));
    let noted = |h: &LogHourDto, text: &str| {
        let mut notes = h.conflicts.iter().filter(|c| c.kind == ScheduleConflictKind::ManualEdit);
        notes.any(|c| c.severity == ConflictSeverity::Info && c.message.contains(text))
    };
    assert!(noted(&own, "campagne « Garage »") && noted(&own, "la réservation de la campagne reste"));
    assert!(done.hour.version > version, "l'heure principale a change (une copie de moins)");
    assert_eq!(own.state, INTEGRATED_STATE);
    assert_eq!(s.booked(campaign).await, booked, "la reservation reste");
    assert_eq!(s.other_hours(hour).await, others, "les autres heures ne changent pas");

    // La note reste apres une autre retouche de l'ecran.
    s.move_line(after.last().unwrap().id, after.len() - 2).await;
    assert!(noted(&s.st.hour_of(s.pub15, hour).await, "« Garage »"));

    // Chargement : chaque ligne de l'ecran est reliee a la ligne de playlist du meme element ; le spot retire ne part pas.
    let store = s.st.store();
    s.load(&store, hour - minutes(10)).await;
    s.assert_links(&store, s.pub15, hour).await;
    let own = s.st.rows_of(s.pub15, hour).await;
    assert_eq!(air_media(&on_air(&store, hour, Some("PUB15"))), row_media(&own));
}

#[tokio::test(flavor = "multi_thread")]
async fn removing_a_spot_present_twice_removes_the_copy_of_the_requested_rank() {
    let s = Station::generated(2, 5).await;
    let hour = h1();
    let screen = s.st.rows_of(s.pub15, hour).await;
    // Le meme spot deux fois dans l'ecran : il est repris juste avant le raccord de sortie.
    let twice = screen[1].media_item_id;
    let end = screen.len() as i32 - 1;
    let inserted = s.svc.insert_entry(s.id, hour, end, twice.unwrap(), s.pub15, STEVEN, None);
    inserted.await.unwrap();
    let screen = s.st.rows_of(s.pub15, hour).await;
    let copies = s.copies(s.pub15, hour).await;
    assert_eq!(copies.iter().filter(|c| c.media_item_id == twice).count(), 2);
    let second = copies.iter().rposition(|c| c.media_item_id == twice).unwrap();

    s.take_out(hour, s.pub15, copies[second].id).await;
    let left = s.st.rows_of(s.pub15, hour).await;
    assert_eq!(
        row_ids(&left),
        without(&screen, second),
        "le rang demande, pas la premiere occurrence"
    );

    // Dernier rang, puis premier (porteur de l'heure fixe) : les bords marchent aussi.
    let copies = s.copies(s.pub15, hour).await;
    s.take_out(hour, s.pub15, copies.last().unwrap().id).await;
    assert_eq!(row_ids(&s.st.rows_of(s.pub15, hour).await), without(&left, left.len() - 1));
    let copies = s.copies(s.pub15, hour).await;
    let done = s.take_out(hour, s.pub15, copies[0].id).await;
    let first = &of_screen(&done.hour, s.pub15)[0];
    assert_eq!(
        (first.timing, first.fixed_time_utc),
        (1, Some(hour + minutes(15))),
        "l'heure fixe de l'ecran passe a la copie qui devient la premiere"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn removing_the_last_line_empties_the_screen_and_the_warning_becomes_an_information() {
    let s = Station::generated(2, 5).await;
    let hour = h1();
    let mut last = None;
    while let Some(copy) = s.copies(s.pub15, hour).await.first() {
        last = Some(s.take_out(hour, s.pub15, copy.id).await);
    }
    let last = last.unwrap();
    assert!(last.screen_emptied);
    assert_eq!(
        s.state_of(s.pub15, hour).await,
        0,
        "l'ecran vide n'est plus integre ; son evenement le trouvera vide"
    );
    assert_removed_by_hand(&last.hour, H15);

    // « Retirer l'écran de cette heure » : meme information.
    let done = s.svc.remove_screen_from_hour(s.id, hour, s.pub45, before(), STEVEN).await.unwrap();
    let missing = missing_screens(&done.hour);
    assert!(missing.len() == 2 && missing.iter().all(|c| c.severity == ConflictSeverity::Info));
}

/// Retrait voulu : une information, pas un avertissement.
fn assert_removed_by_hand(hour: &LogHourDto, screen: &str) {
    let missing = missing_screens(hour);
    assert_eq!(missing.len(), 1);
    assert_eq!(missing[0].severity, ConflictSeverity::Info);
    let expected = format!("Écran « {screen} » retiré de l'heure à la main par steven");
    assert!(missing[0].message.starts_with(&expected), "{}", missing[0].message);
}

#[tokio::test(flavor = "multi_thread")]
async fn removing_a_spot_is_refused_with_a_reason_and_nothing_changes() {
    let s = Station::generated(3, 5).await;
    let hour = h1();
    let copies = s.copies(s.pub15, hour).await;
    let other = s.copies(s.pub45, hour).await[0].id;
    let main = s.st.rows_of(MAIN, hour).await;
    let music = main.iter().find(|r| r.screen_list_id.is_none()).unwrap().id;
    let spot = copies[1].id;

    let text = invalid(core(s.remove_line(t0() + hours(10), s.pub15, spot, before()).await));
    assert!(text.contains("pas encore générée"), "{text}");
    let text = refused(core(s.remove_line(hour, s.pub15, spot, t0() + hours(3)).await));
    assert!(text.contains("passée"), "{text}");
    let text = not_found(s.remove_line(hour, s.pub15, other, before()).await);
    assert!(text.contains("relisez l'heure"), "{text}");
    not_found(s.remove_line(hour, s.pub15, music, before()).await);
    invalid(core(s.remove_line(hour, MAIN, spot, before()).await));

    // Copies en retard sur l'ecran (ecran retouche, recalcul pas encore fait) : refus, rien n'est retire au mauvais rang.
    let mut db = s.st.context();
    let late = db.query::<LogEntryRow>().filter("`Id` = ?", params![spot]);
    late.update("`Title` = 'autre chose'", params![]).await.unwrap();
    let text = refused(core(s.remove_line(hour, s.pub15, copies[2].id, before()).await));
    assert!(text.contains("a changé"), "{text}");
    assert_eq!(s.st.rows_of(s.pub15, hour).await.len(), copies.len(), "rien n'est retire");

    // Ecran deja insere par son evenement (etat 1) : refus.
    s.st.set_hour(s.pub45, hour, "`State` = 1").await;
    let text = refused(core(s.remove_line(hour, s.pub45, other, before()).await));
    assert!(text.contains("déjà passé"), "{text}");

    // Heure chargee : refus.
    let now = t0() - minutes(10);
    s.load(&s.st.store(), now).await;
    let loaded = s.copies(s.pub15, t0()).await[0].id;
    let text = refused(core(s.remove_line(t0(), s.pub15, loaded, now).await));
    assert!(text.contains("déjà chargée"), "{text}");
}

/// Le chargeur charge l'heure entre la lecture et l'ecriture d'un retrait : la prise conditionnelle sur l'etat refuse, rien n'est ecrit, et le rapprochement de l'ecran charge
/// reste juste (aucune copie perimee a l'antenne, aucun spot qui disparait sans rien dire).
#[tokio::test(flavor = "multi_thread")]
async fn an_hour_loaded_between_the_read_and_the_write_refuses_the_removal_and_the_loaded_screen_stays_consistent() {
    let s = Station::generated(2, 5).await;
    let screen = s.st.rows_of(s.pub15, t0()).await;
    let copy = s.copies(s.pub15, t0()).await[1].id;
    let store = s.st.store();
    let now = t0() - minutes(10);
    let svc = s.svc.clone().with_before_write(s.loading(&store, now));
    let done = svc.remove_screen_line_from_hour(s.id, t0(), s.pub15, copy, now, STEVEN).await;
    let text = refused(core(done));
    assert!(text.contains("vient d'être chargée"), "{text}");

    let kept = s.st.rows_of(s.pub15, t0()).await;
    assert_eq!(
        (row_ids(&kept), row_media(&kept)),
        (row_ids(&screen), row_media(&screen)),
        "rien n'est retire"
    );
    assert_eq!(s.state_of(s.pub15, t0()).await, 1);
    s.assert_links(&store, s.pub15, t0()).await;
    assert_eq!(
        on_air(&store, t0(), Some("PUB15")).len(),
        screen.len(),
        "l'ecran est a l'antenne une seule fois, en entier"
    );

    // Meme chose pour le deplacement d'un ecran.
    let before = row_ids(&s.st.rows_of(MAIN, h1()).await);
    let now = t0() + minutes(50);
    let svc = s.svc.clone().with_before_write(s.loading(&store, now));
    let moved = svc.move_screen_in_hour(s.id, h1(), s.pub15, 0, None, now, STEVEN, ScreenMoveTiming::Ask);
    let text = refused(core(moved.await));
    assert!(text.contains("vient d'être chargée"), "{text}");
    assert_eq!(row_ids(&s.st.rows_of(MAIN, h1()).await), before, "rien n'a bouge");
}

/// Un ecran retire de l'heure (deux heures ecrites) et une ligne ordinaire retiree refusent de meme, d'un seul tenant.
#[tokio::test(flavor = "multi_thread")]
async fn an_hour_loaded_between_the_read_and_the_write_refuses_the_edit_and_nothing_is_written() {
    let s = Station::generated(2, 5).await;
    let screen = row_ids(&s.st.rows_of(s.pub15, t0()).await);
    let store = s.st.store();
    let now = t0() - minutes(10);
    let svc = s.svc.clone().with_before_write(s.loading(&store, now));
    let text = refused(core(svc.remove_screen_from_hour(s.id, t0(), s.pub15, now, STEVEN).await));
    assert!(text.contains("vient d'être chargée"), "{text}");
    assert_eq!(row_ids(&s.st.rows_of(s.pub15, t0()).await), screen, "l'ecran n'est pas vide");
    s.assert_links(&store, s.pub15, t0()).await;

    let lines = s.st.rows_of(MAIN, h1()).await;
    let music = lines.iter().find(|r| r.screen_list_id.is_none() && r.timing == 0).unwrap().id;
    let svc = s.svc.clone().with_before_write(s.loading(&store, t0() + minutes(50)));
    let text = refused(core(svc.remove_entry(s.id, music, STEVEN, None).await));
    assert!(text.contains("vient d'être chargée"), "{text}");
    assert!(row_ids(&s.st.rows_of(MAIN, h1()).await).contains(&music));
}

/// L'autre ordre : le chargeur a lu l'heure AVANT un retrait de spot et l'ecrirait APRES. Il ne passe l'heure a l'etat 1 que si sa version est celle qu'il a lue : rien n'entre
/// dans la playlist ; au tour suivant, l'heure est chargee a jour, le spot retire absent, le rapprochement juste.
#[tokio::test(flavor = "multi_thread")]
async fn a_loader_that_read_the_hour_before_a_removal_loads_nothing_and_loads_the_fresh_hour_next_time() {
    let s = Station::generated(2, 5).await;
    let copy = s.copies(s.pub15, t0()).await.swap_remove(1);
    let store = s.st.store();
    let now = t0() - minutes(10);
    let (svc, id, list, line) = (s.svc.clone(), s.id, s.pub15, copy.id);
    let racing = s.st.loader().with_before_take(once(move || async move {
        let done = svc.remove_screen_line_from_hour(id, t0(), list, line, now, STEVEN).await;
        done.unwrap();
    }));
    assert_eq!(s.st.load_due(&racing, &store, now, minutes(20)).await, 0);
    assert!(on_air(&store, t0(), None).is_empty(), "rien n'est entre dans la playlist");
    assert_eq!(s.hour(t0()).await.state, 0);
    let removed = s.st.rows_of(s.pub15, t0()).await;
    assert_ne!(removed[1].media_item_id, copy.media_item_id, "le retrait a eu lieu");

    s.load(&store, now).await;
    assert_eq!(air_media(&on_air(&store, t0(), Some("PUB15"))), row_media(&removed));
    s.assert_links(&store, s.pub15, t0()).await;
}

/// Meme course pour un deplacement (sans la condition sur la version, l'antenne jouait l'ancien ordre alors que le poste avait annonce « déplacé ») : chargement automatique,
/// puis « Charger une heure » a la main, qui ne retire rien de la playlist avant d'avoir pris l'heure.
#[tokio::test(flavor = "multi_thread")]
async fn a_loader_that_read_the_hour_before_a_move_never_plays_the_old_order_automatic_or_by_hand() {
    let s = Station::generated(3, 5).await;
    let store = s.st.store();
    let now = t0() - minutes(10);
    let air_titles = |hour| -> Vec<String> { on_air(&store, hour, None).into_iter().map(|e| e.title).collect() };
    // Automatique : une ligne ordinaire remonte pendant le chargement.
    let lines = s.st.rows_of(MAIN, t0()).await;
    let from = lines.iter().rposition(|r| r.screen_list_id.is_none() && r.timing == 0).unwrap();
    let (svc, id, line) = (s.svc.clone(), s.id, lines[from].id);
    let racing = s.st.loader().with_before_take(once(move || async move {
        svc.move_entry(id, line, from as i32 - 2, STEVEN, None).await.unwrap();
    }));
    let loaded = s.st.load_due(&racing, &store, now, minutes(20)).await;
    assert_eq!(loaded, 0, "lue avant le deplacement : pas chargee");
    s.load(&store, now).await;
    assert_eq!(
        air_titles(t0()),
        titles(&s.st.rows_of(MAIN, t0()).await),
        "l'antenne joue l'ordre du LOG apres le deplacement"
    );

    // A la main : « Charger une heure » (13 h, en suivant) pendant qu'un ecran bouge ; la playlist n'est pas touchee.
    let hour = h1();
    let playlist = || -> Vec<i64> { snapshot(&store).iter().map(|e| e.id).collect() };
    let before = playlist();
    let to = position(&s.hour(hour).await.entries, s.pub15) as i32 + 2;
    let (svc, list) = (s.svc.clone(), s.pub15);
    let by_hand = s.st.loader().with_before_take(once(move || async move {
        let moved = svc.move_screen_in_hour(id, hour, list, to, None, now, STEVEN, ScreenMoveTiming::KeepFixed);
        moved.await.unwrap();
    }));
    let load = by_hand.load_hour(id, &store, hour, now, false).await.unwrap();
    assert!(!load.ok);
    assert!(load.refusal.unwrap().contains("vient d'être modifiée"));
    assert_eq!(playlist(), before, "rien n'est retire ni ajoute");
    assert_eq!(s.hour(hour).await.state, 0);
    assert!(s.st.loader().load_hour(id, &store, hour, now, false).await.unwrap().ok);
    assert_eq!(air_titles(hour), titles(&s.st.rows_of(MAIN, hour).await));
}

/// Edition d'un ecran depuis sa liste pendant que son heure principale est chargee (etat 1, l'heure d'ecran encore marquee integree : le chargeur n'a pas encore relie les
/// lignes) : refus, l'ecran ne change plus sous le rapprochement.
#[tokio::test(flavor = "multi_thread")]
async fn editing_an_integrated_screen_whose_main_hour_is_loaded_is_refused() {
    let s = Station::generated(2, 5).await;
    s.st.set_hour(MAIN, h1(), "`State` = 1").await;
    let line = s.st.rows_of(s.pub15, h1()).await[1].id;
    let text = refused(core(s.svc.remove_entry(s.id, line, STEVEN, None).await));
    let expected = "L'heure principale qui intègre cet écran vient d'être chargée";
    assert!(text.starts_with(expected), "{text}");
    assert!(row_ids(&s.st.rows_of(s.pub15, h1()).await).contains(&line));
}

#[tokio::test(flavor = "multi_thread")]
async fn moving_a_screen_moves_its_whole_block_and_its_fixed_time_stays_at_the_same_instant() {
    use ScreenMoveTiming::{Ask, KeepFixed};
    let s = Station::generated(2, 5).await;
    let hour = h1();
    let read = s.hour(hour).await;
    let lines = &read.entries;
    let (start, end) = block_of(lines, s.pub15);
    let (block, follower) = (ids(&lines[start..end]), &lines[end]);
    assert_eq!(follower.timing, 0);
    let screen_rows = s.st.rows_of(s.pub15, hour).await;

    // Trois lignes plus haut (indice dans l'heure sans l'ecran) : l'heure fixe heritee couperait la ligne d'avant. Sans choix, refus, rien n'est ecrit ; l'apercu dit la
    // coupure.
    let to = start - 3;
    let label = |e: &LogEntryDto| Some(media_delete_rules::label(Some(&e.artist), Some(&e.title)));
    let preview = s.svc.preview_screen_move(s.id, hour, s.pub15, to as i32, before()).await.unwrap();
    let expected = ScreenMovePreviewDto {
        position: to as i32,
        fixed_time_utc: Some(hour + minutes(15)),
        heir: label(follower),
        cut_title: label(&lines[start - 1]), // la ligne qui precede l'heritiere apres le deplacement
        cut_ms: preview.cut_ms,
    };
    assert_eq!(preview, expected);
    assert!(preview.cut_ms > 0);
    match s.move_screen(hour, s.pub15, to, Some(read.version), Ask).await {
        Err(SchedulingError::ScreenMoveCut(text)) => assert!(text.contains("couperait"), "{text}"),
        other => panic!("choix de l'operateur attendu, recu {other:?}"),
    }
    assert_eq!(s.hour(hour).await.version, read.version, "rien n'est ecrit");
    let moved = s.move_screen(hour, s.pub15, to, Some(read.version), KeepFixed).await.unwrap();
    let copies = of_screen(&moved, s.pub15);
    assert_eq!(
        ids(&copies),
        block,
        "le bloc entier, habillage compris, dans le meme ordre et avec les memes lignes"
    );
    assert_eq!(position(&moved.entries, s.pub15), to);
    assert!(contiguous(&moved.entries, s.pub15));
    assert_eq!(copies[0].timing, 0, "l'heure fixe ne suit pas l'ecran");
    let heir = &moved.entries[index_of(&moved.entries, follower.id)];
    let quarter = hour + minutes(15);
    assert_eq!(
        (heir.timing, heir.fixed_time_utc, heir.scheduled_at_utc),
        (1, Some(quarter), quarter),
        "la ligne qui prend la place de l'ecran herite de son heure fixe, au meme instant"
    );
    assert!(moved.is_manually_edited);
    let places = |rows: &[LogEntryRow]| -> Vec<_> { rows.iter().map(|r| (r.id, r.position)).collect() };
    assert_eq!(
        places(&s.st.rows_of(s.pub15, hour).await),
        places(&screen_rows),
        "l'heure de l'ecran ne change pas"
    );

    // Version perimee : refus.
    let text = refused(core(s.move_screen(hour, s.pub15, 0, Some(read.version), Ask).await));
    assert!(text.contains("modifiée entre-temps"), "{text}");

    // Jamais au milieu d'un autre ecran : ramene a son bord.
    let mut rest = s.hour(hour).await.entries;
    rest.retain(|e| e.screen_list_id != Some(s.pub15));
    let inside = position(&rest, s.pub45) + 1;
    let list = s.move_screen(hour, s.pub15, inside, None, KeepFixed).await.unwrap().entries;
    assert!(contiguous(&list, s.pub45), "l'autre ecran n'est pas coupe");
    assert!(contiguous(&list, s.pub15));
    let at = position(&list, s.pub15);
    assert_eq!(at, block_of(&list, s.pub45).1, "en descendant : apres l'autre ecran");

    // Retouche de l'ecran dans sa liste : la copie est refaite a la nouvelle place.
    let line = screen_rows[1].id;
    s.svc.remove_entry(s.id, line, STEVEN, None).await.unwrap();
    let retouched = s.hour(hour).await;
    assert_eq!(position(&retouched.entries, s.pub15), at, "le bloc reste a sa nouvelle place");
    assert_eq!(of_screen(&retouched, s.pub15).len(), screen_rows.len() - 1);

    // Chargement : rapprochement de l'ecran deplace juste, lignes groupees a leur nouvelle place.
    let store = s.st.store();
    s.load(&store, hour - minutes(10)).await;
    s.assert_links(&store, s.pub15, hour).await;
    s.assert_links(&store, s.pub45, hour).await;
    let loaded = on_air(&store, hour, None);
    assert_eq!(loaded.iter().position(|e| e.note.as_deref() == Some("PUB15")), Some(at));
    let text = refused(core(s.move_screen(hour, s.pub15, 0, None, Ask).await));
    assert!(text.contains("déjà chargée"), "{text}");
}

#[tokio::test(flavor = "multi_thread")]
async fn moving_a_screen_to_the_end_without_a_line_to_take_its_place_drops_its_fixed_time_and_a_missing_screen_is_not_found() {
    let s = Station::with_slots(false).await;
    s.st.generate(t0(), 2, &all_lists(5)).await;
    let hour = h1();
    // La ligne qui suit l'ecran a deja une heure : elle ne la perd pas, l'ecran perd la sienne (jamais un repere au mauvais endroit).
    let lines = s.hour(hour).await.entries;
    let (follower, soft) = (lines[block_of(&lines, s.pub15).1].id, hour + minutes(16));
    let mut db = s.st.context();
    let line = db.query::<LogEntryRow>().filter("`Id` = ?", params![follower]);
    line.update("`Timing` = 2, `FixedTimeUtc` = ?", params![soft]).await.unwrap();
    let end = i32::MAX as usize;
    let moved = s.move_screen(hour, s.pub15, end, None, ScreenMoveTiming::Ask).await.unwrap();
    let after = &moved.entries;
    assert_eq!(after.last().unwrap().screen_list_id, Some(s.pub15), "a la fin de l'heure");
    assert!(
        of_screen(&moved, s.pub15).iter().all(|e| e.timing == 0),
        "plus d'heure fixe sur l'ecran deplace"
    );
    let kept = &after[index_of(after, follower)];
    assert_eq!(kept.fixed_time_utc, Some(soft), "la ligne garde son heure");

    // PUB45 passe par son evenement : il n'est pas dans l'heure.
    not_found(s.move_screen(hour, s.pub45, 0, None, ScreenMoveTiming::Ask).await);
}

/// « Monter » la ligne qui suit un ecran la laissait sur place (le poste disait « Déplacé »).
#[tokio::test(flavor = "multi_thread")]
async fn moving_up_the_line_after_a_screen_puts_it_before_the_screen_and_moving_down_the_line_before_skips_it() {
    let s = Station::generated(2, 5).await;
    let lines = s.hour(h1()).await.entries;
    let (start, end) = block_of(&lines, s.pub15);
    let line = lines[end].id;
    let up = s.move_line(line, end - 1).await;
    assert_eq!(index_of(&up, line), start, "la ligne passe devant l'ecran entier");
    assert!(contiguous(&up, s.pub15));
    let down = s.move_line(line, start + 1).await;
    assert_eq!(index_of(&down, line), end, "en descendant, elle saute l'ecran entier");
}

#[tokio::test(flavor = "multi_thread")]
async fn removing_a_screen_from_its_hour_leaves_an_information_not_a_warning() {
    let s = Station::generated(2, 5).await;
    let done = s.svc.remove_screen_from_hour(s.id, h1(), s.pub45, before(), STEVEN).await.unwrap();
    assert_removed_by_hand(&done.hour, H45);
}

/// L'information « retiré de l'heure à la main » est reservee aux deux gestes de retrait (note dediee dans l'heure de l'ecran). Un ecran vide autrement (lignes retirees une a
/// une dans la liste de l'ecran, suppression de medias) garde l'avertissement.
#[tokio::test(flavor = "multi_thread")]
async fn a_screen_emptied_otherwise_than_by_a_removal_gesture_keeps_the_warning() {
    let s = Station::generated(2, 5).await;
    for row in s.st.rows_of(s.pub15, h1()).await {
        s.svc.remove_entry(s.id, row.id, STEVEN, None).await.unwrap();
    }
    let main = s.hour(h1()).await;
    assert!(of_screen(&main, s.pub15).is_empty());
    let missing = missing_screens(&main);
    assert_eq!(missing.len(), 1);
    assert_eq!(missing[0].severity, ConflictSeverity::Warning);
    assert!(
        !main.is_manually_edited,
        "retouche dans la liste de l'ecran : l'heure principale reste regenerable"
    );
    let screen = s.st.hour_of(s.pub15, h1()).await;
    let by_hand = |c: &ScheduleConflictDto| {
        c.detail
            .as_ref()
            .is_some_and(|d| d.starts_with("écran retiré de l'heure à la main"))
    };
    assert!(!screen.conflicts.iter().any(by_hand));
}

/// Les deux formes de la prise : heure planifiee, ou heure chargee a la version lue, liste principale, pas libre. (Une prise « chargee » sans version, refusee dans le C#, ne
/// s'ecrit pas ici.)
#[tokio::test(flavor = "multi_thread")]
async fn the_claim_takes_a_planned_hour_or_a_loaded_one_at_its_read_version_only() {
    use HourClaim::{Loaded, Planned};
    let s = Station::generated(2, 5).await;
    let mut db = s.st.context();
    let mut read = async |list| {
        let hour = db
            .query::<LogHourRow>()
            .filter("`LogListId` = ? AND `HourStartUtc` = ?", params![list, t0()]);
        hour.first().await.unwrap().unwrap()
    };
    let (main, screen) = (read(MAIN).await, read(s.pub15).await);
    db.begin_transaction().await.unwrap();
    assert!(claim_hour(&mut db, main.id, Planned(None)).await.unwrap());
    let integrated = claim_hour(&mut db, screen.id, Planned(None)).await.unwrap();
    assert!(integrated, "heure d'ecran integree (etat 2)");
    let planned = claim_hour(&mut db, main.id, Loaded(main.version + 1)).await.unwrap();
    assert!(!planned, "pas chargee");
    db.rollback().await;

    s.st.set_hour(MAIN, t0(), "`State` = 1").await;
    let mut claim = async |id, claim| claim_hour(&mut db, id, claim).await.unwrap();
    assert!(
        !claim(main.id, Planned(None)).await,
        "une heure chargee n'est jamais prise comme planifiee"
    );
    assert!(!claim(main.id, Loaded(main.version + 1)).await, "version lue perimee");
    assert!(!claim(screen.id, Loaded(screen.version)).await, "liste principale seulement");
    s.st.set_hour(MAIN, t0(), "`IsFree` = 1").await;
    assert!(!claim(main.id, Loaded(main.version)).await, "jamais une heure libre");
    s.st.set_hour(MAIN, t0(), "`IsFree` = 0").await;
    assert!(claim(main.id, Loaded(main.version)).await);
}

/// Seuls les gestes faits depuis l'heure (retirer un spot, retirer l'ecran, deplacer l'ecran) marquent l'heure principale « modifiée à la main ». Un spot remplace dans la liste
/// de l'ecran (trafic) met la copie a jour sans la figer.
#[tokio::test(flavor = "multi_thread")]
async fn replacing_a_spot_in_the_screen_list_does_not_freeze_the_main_hour_but_a_gesture_from_the_hour_does() {
    let s = Station::generated(2, 5).await;
    let rows = s.st.rows_of(s.pub15, h1()).await;
    let spot = rows.iter().find(|r| r.kind == ItemKind::Ad).unwrap().id;
    let traffic = Author::new("trafic", None);
    s.svc.replace_entry(s.id, spot, None, None, traffic, None).await.unwrap();
    let main = s.hour(h1()).await;
    assert!(!main.is_manually_edited, "la principale reste regenerable");
    let copies = of_screen(&main, s.pub15);
    assert_eq!(media_ids(&copies), row_media(&s.st.rows_of(s.pub15, h1()).await), "la copie suit");

    let done = s.take_out(h1(), s.pub15, copies[1].id).await;
    assert!(done.hour.is_manually_edited, "geste fait depuis l'heure");
    assert_eq!(done.hour.edited_by.as_deref(), Some("steven"));
}

/// La prise de l'heure et l'ecriture de ses lignes sont d'un seul tenant. Si l'ecriture des lignes echoue (declencheur de la base), l'heure reste planifiee (etat 0, jamais
/// « chargée » sans rien dans la playlist) et se charge au tour suivant ; « Charger une heure » laisse alors la playlist intacte.
#[tokio::test(flavor = "multi_thread")]
async fn a_failed_write_of_the_lines_leaves_the_hour_planned_and_the_playlist_intact_automatic_or_by_hand() {
    const BREAK: &str =
        "CREATE TRIGGER Panne BEFORE UPDATE ON LogEntries BEGIN SELECT RAISE(ABORT, 'panne simulée à l''écriture des lignes'); END";
    const REPAIR: &str = "DROP TRIGGER Panne";
    let s = Station::generated(3, 5).await;
    let (store, loader, db) = (s.st.store(), s.st.loader(), s.st.db());
    let now = t0() - minutes(10);
    sql(db, BREAK).await;
    let failed = loader.load_due_hours(s.id, &store, now, minutes(20)).await;
    assert!(matches!(failed, Err(CoreError::Db(_))), "{failed:?}");
    sql(db, REPAIR).await;
    assert_eq!(
        s.hour(t0()).await.state,
        0,
        "rien n'est ecrit : la prise est annulee avec les lignes"
    );
    assert!(on_air(&store, t0(), None).is_empty());
    assert!(s.load(&store, now).await > 0, "chargee au tour suivant");
    assert_eq!(s.hour(t0()).await.state, 1);

    let playlist = || -> Vec<_> { snapshot(&store).iter().map(|e| (e.id, e.status)).collect() };
    let before = playlist();
    // Heure en cours : « Charger une heure » remplacerait tout ce qui reste a venir ; l'ecriture echoue, rien n'est retire.
    let (hour, now) = (h1(), h1() + minutes(1));
    sql(db, BREAK).await;
    let failed = loader.load_hour(s.id, &store, hour, now, false).await;
    assert!(matches!(failed, Err(CoreError::Db(_))), "{failed:?}");
    sql(db, REPAIR).await;
    assert_eq!(playlist(), before, "la playlist reste intacte");
    assert_eq!(s.hour(hour).await.state, 0);
    assert!(loader.load_hour(s.id, &store, hour, now, false).await.unwrap().ok);
}
