//! Horloges et sequences musicales : enregistrement, suppression, verrous.

use std::collections::{HashMap, HashSet};

use radio_contracts::{
    ClockDto, ClockSlotDto, ClockSlotKind, DateTime, LogListDto, MusicTemplateDto, clock_conditions, sequence_deletion, text,
    voice_slot_rules,
};
use radio_server_data::{
    Clock, ClockSlot, DbError, GridAssignment, GridException, LogList, MusicTemplate, RadioDbContext, list, params, transaction,
};
use radio_server_encoders::BoxFuture;

use super::SchedulingService;
use crate::error::CoreError;
use crate::migration::ScreenClocks;
use crate::scheduling::error::Result;
use crate::scheduling::log_generator::HOUR_MS;
use crate::scheduling::scheduling_mapping as mapping;
use crate::support::{count32, distinct};

impl SchedulingService {
    /// Cree ou remplace une horloge et tous ses creneaux (les cas d'un creneau Condition compris). Une sequence citee par un creneau doit exister dans la station
    /// (relecture : un poste qui gardait a l'ecran une sequence supprimee depuis l'enregistrait, et l'heure generee sortait vide) ; les sequences citees sont
    /// verrouillees jusqu'a l'ecriture ([`lock_templates`]), une suppression simultanee attend ou fait refuser l'enregistrement.
    ///
    /// `caller_contract` : le contrat annonce par le poste qui enregistre (en-tete X-Radio-Contract) ; `None` quand le serveur ecrit lui-meme (import, ligne de
    /// commande). Un appelant qui annonce moins de 1.30 ne connait pas les creneaux Condition (complement ADR-0011 du 2026-11-11) : il renverrait le creneau sans
    /// ses cas, ou l'horloge sans le creneau. Des que l'horloge en base ou l'horloge envoyee en contient un, tout l'enregistrement est refuse
    /// ([`clock_conditions::TOO_OLD_POSTE`]) avant toute ecriture. Il enregistre les autres horloges comme avant. Cette garde lit l'horloge en base dans la
    /// transaction de l'ecriture, sous le verrou de sa ligne ([`stored_condition`]).
    ///
    /// Ordre des verrous (MariaDB) : sequences citees, puis la ligne de l'horloge existante, pour **tout** appelant, avant toute lecture de l'horloge et avant le
    /// lot qui efface ses creneaux et met a jour sa ligne. Deux enregistrements de la meme horloge (deux postes) se suivent donc sur la ligne de l'horloge : le
    /// second attend, puis lit l'etat valide ; jamais d'interblocage. L'horloge est reperee par son numero avant la transaction ([`existing_clock_id`]) : la ligne
    /// est prise par sa cle, sans verrou d'intervalle, et aucune lecture ordinaire ne fige la transaction avant le verrou ; une horloge nouvelle n'a rien a
    /// verrouiller.
    pub async fn save_clock(&self, dto: &ClockDto, caller_contract: Option<&str>) -> Result<ClockDto> {
        save_clock(&mut self.db.context(), dto, caller_contract).await
    }

    pub async fn clocks(&self, station_id: i32) -> Result<Vec<ClockDto>> {
        let mut db = self.db.context();
        let clocks = db
            .query::<Clock>()
            .filter("`StationId` = ?", params![station_id])
            .order_by("`Code`")
            .include()
            .to_list()
            .await?;
        Ok(clocks.iter().map(mapping::clock_dto).collect())
    }

    pub async fn delete_clock(&self, station_id: i32, clock_id: i32) -> Result<bool> {
        let mut db = self.db.context();
        let clock = db
            .query::<Clock>()
            .filter("`Id` = ? AND `StationId` = ?", params![clock_id, station_id])
            .first()
            .await?;
        let Some(clock) = clock else { return Ok(false) };
        db.remove(&clock).await?;
        Ok(true)
    }

    /// Cree (Id 0, ou code nouveau) ou remplace une sequence. Le numero d'une sequence qui n'existe plus est refuse ([`CoreError::InvalidOperation`]) au lieu de la
    /// recreer sous un autre numero : un poste qui l'avait encore a l'ecran apprend qu'elle a ete supprimee.
    pub async fn save_template(&self, dto: &MusicTemplateDto) -> Result<MusicTemplateDto> {
        let mut db = self.db.context();
        let query = db
            .query::<MusicTemplate>()
            .filter("`StationId` = ?", params![dto.station_id])
            .include();
        let existing = if dto.id > 0 {
            Some(
                query
                    .filter("`Id` = ?", params![dto.id])
                    .tracked_first()
                    .await?
                    .ok_or_else(|| sequence_gone(dto))?,
            )
        } else {
            query.filter("`Code` = ?", params![&dto.code]).tracked_first().await?
        };
        let slots = mapping::music_template_slots(dto);
        if slots.is_empty() {
            return Err(CoreError::argument("Une séquence musicale doit avoir au moins un créneau."));
        }
        if slots.iter().any(|s| s.source.is_empty()) {
            return Err(CoreError::argument(
                "Chaque créneau d'une séquence musicale doit avoir une source (catégorie ou dossier).",
            ));
        }
        let apply = |t: &mut MusicTemplate| {
            t.code.clone_from(&dto.code);
            t.name.clone_from(&dto.name);
            t.notes.clone_from(&dto.notes);
            t.updated_at_utc = DateTime::utc_now();
        };
        let saved = match existing {
            Some(mut template) => {
                let old = std::mem::take(&mut template.slots);
                let mut slots = slots;
                slots.iter_mut().for_each(|s| s.music_template_id = template.id);
                apply(&mut template);
                let mut save = db.save();
                save.remove_range(&old).update(&mut template).add_range(&mut slots);
                // Supprimee entre la lecture et l'ecriture : meme refus qu'au-dessus, jamais une erreur interne.
                match save.commit().await {
                    Err(DbError::Concurrency) => return Err(sequence_gone(dto)),
                    result => result?,
                };
                MusicTemplate {
                    slots,
                    ..template.into_inner()
                }
            }
            None => {
                let mut template = MusicTemplate {
                    station_id: dto.station_id,
                    slots,
                    ..MusicTemplate::default()
                };
                apply(&mut template);
                db.add(&mut template).await?;
                template
            }
        };
        let blockers = template_delete_blockers(&mut db, saved.station_id, std::slice::from_ref(&saved)).await?;
        Ok(with_blockers(&saved, &blockers))
    }

    /// Sequences de la station, chacune avec ce qui empeche aujourd'hui de la supprimer (contrat 1.28 : [`MusicTemplateDto::delete_blockers`]).
    pub async fn templates(&self, station_id: i32) -> Result<Vec<MusicTemplateDto>> {
        let mut db = self.db.context();
        let rows = db
            .query::<MusicTemplate>()
            .filter("`StationId` = ?", params![station_id])
            .order_by("`Code`")
            .include()
            .to_list()
            .await?;
        let blockers = template_delete_blockers(&mut db, station_id, &rows).await?;
        Ok(rows.iter().map(|t| with_blockers(t, &blockers)).collect())
    }

    /// Supprime une sequence musicale qui ne sert plus (complement ADR-0025 du 2026-11-01 ; route de l'API et poste : complement du 2026-11-11) : refusee
    /// ([`CoreError::InvalidOperation`], avec ce qu'il faut changer d'abord) tant qu'un creneau d'horloge, une case de grille ou une exception de date la cite. La
    /// regle tient en un seul endroit ([`Self::template_delete_blockers`]) : le refus est la premiere des raisons affichees par le poste. Les heures deja generees
    /// gardent son nom (copie figee). Faux si elle est inconnue, ou deja supprimee par une demande simultanee. Verification et suppression se font sous le verrou
    /// de la sequence ([`lock_templates`]) : une ecriture de grille, d'exception ou d'horloge qui la cite attend la fin de la suppression (et la refuse alors), ou
    /// la suppression attend la sienne (et voit la nouvelle reference). Deux suppressions de la meme sequence se suivent : la seconde la trouve partie.
    pub async fn delete_template(&self, station_id: i32, template_id: i32) -> Result<bool> {
        let mut db = self.db.context();
        transaction!(db, {
            if lock_templates(&mut db, station_id, [template_id]).await?.is_empty() {
                return Ok(false);
            }
            let query = db
                .query::<MusicTemplate>()
                .filter("`Id` = ? AND `StationId` = ?", params![template_id, station_id]);
            let Some(template) = query.first().await? else { return Ok(false) };
            // Ce qui la cite, lu dans l'etat valide le plus recent : jamais dans l'instantane d'une transaction partagee qui a lu avant le verrou. Memes phrases
            // que la liste (sequence_deletion::blockers).
            let (clocks, cells, exceptions) = current_uses(&mut db, station_id, template_id).await?;
            if let Some(reason) = sequence_deletion::blockers(&template.code, &clocks, cells, exceptions)
                .into_iter()
                .next()
            {
                return Err(CoreError::InvalidOperation(reason));
            }
            match db.remove(&template).await {
                // Partie entre-temps (base sans verrou de ligne) : deja supprimee.
                Err(DbError::Concurrency) => Ok(false),
                result => Ok(result.map(|()| true)?),
            }
        })
    }

    /// Pour chaque sequence de la station qui ne peut pas etre supprimee aujourd'hui, ce qui l'en empeche, dans l'ordre ou [`Self::delete_template`] le verifie
    /// (memes phrases) : horloges qui la citent dans un creneau (leurs codes), cases de grille et exceptions de date qui l'affectent (leur nombre, toutes listes
    /// et toutes rotations confondues, dates passees comprises). Une sequence absente peut partir. Trois requetes, quel que soit le nombre de sequences.
    pub async fn template_delete_blockers(&self, station_id: i32) -> Result<HashMap<i32, Vec<String>>> {
        let mut db = self.db.context();
        let rows = db
            .query::<MusicTemplate>()
            .filter("`StationId` = ?", params![station_id])
            .to_list()
            .await?;
        Ok(template_delete_blockers(&mut db, station_id, &rows).await?)
    }
}

/// Le serveur ecrit lui-meme (ligne de commande) : aucun contrat de poste a verifier.
impl ScreenClocks for SchedulingService {
    fn lists(&self, station_id: i32) -> BoxFuture<'_, crate::Result<Vec<LogListDto>>> {
        Box::pin(SchedulingService::lists(self, station_id))
    }

    fn clocks(&self, station_id: i32) -> BoxFuture<'_, crate::Result<Vec<ClockDto>>> {
        Box::pin(SchedulingService::clocks(self, station_id))
    }

    fn save_clock<'a>(&'a self, clock: &'a ClockDto) -> BoxFuture<'a, crate::Result<()>> {
        Box::pin(async move { SchedulingService::save_clock(self, clock, None).await.map(|_| ()) })
    }
}

/// Refus d'un creneau d'horloge qui cite une sequence inconnue de la station (supprimee depuis, le plus souvent).
pub fn unknown_sequence_in_slot(slot: i32, sequence_id: i32) -> String {
    format!(
        "Créneau {slot} : la séquence musicale n° {sequence_id} n'existe pas (ou plus) dans cette station, elle a peut-être été supprimée. Choisissez une autre séquence pour ce créneau."
    )
}

/// [`SchedulingService::save_clock`] sur un contexte donne : se joint a la transaction ouverte, s'il y en a une.
pub async fn save_clock(db: &mut RadioDbContext, dto: &ClockDto, caller_contract: Option<&str>) -> Result<ClockDto> {
    let existing = existing_clock_id(db, dto).await?;
    let too_old = || CoreError::invalid(clock_conditions::TOO_OLD_POSTE);
    transaction!(db, {
        // Le verrou d'abord, avant toute lecture (MariaDB : la lecture suivante voit ce qu'une suppression concurrente a valide).
        let known = lock_templates(db, dto.station_id, dto.slots.iter().filter_map(|s| s.music_template_id)).await?;
        // Puis la ligne de l'horloge, avant de la lire : un enregistrement simultane de la meme horloge attend celui-ci, ou celui-ci attend le sien et le voit.
        let locked = match existing {
            Some(id) => lock_clock_row(db, dto.station_id, id).await?.then_some(id),
            None => None,
        };
        let old_poste = caller_contract.is_some() && !clock_conditions::understands(caller_contract);
        if old_poste && (clock_conditions::has_condition(&dto.slots) || stored_condition(db, dto, locked).await?) {
            return Err(too_old());
        }
        let clock = find_clock(db, dto).include().tracked_first().await?;
        // Horloge apparue entre le reperage et la transaction (creee par son code au meme moment) : la garde la lit ici, chargee apres les verrous.
        if old_poste
            && locked.is_none()
            && clock
                .as_ref()
                .is_some_and(|c| c.slots.iter().any(|s| s.kind == ClockSlotKind::Condition))
        {
            return Err(too_old());
        }
        let mut next = Clock {
            code: dto.code.clone(),
            name: dto.name.clone(),
            color: dto.color.clone(),
            notes: dto.notes.clone(),
            log_list_id: dto.log_list_id,
            updated_at_utc: DateTime::utc_now(),
            slots: mapping::clock_slots(dto),
            ..clock.as_deref().map_or_else(
                || Clock {
                    station_id: dto.station_id,
                    ..Clock::default()
                },
                |c| Clock {
                    slots: Vec::new(),
                    ..c.clone()
                },
            )
        };
        validate(&next)?;
        let orphan = next
            .slots
            .iter()
            .find_map(|s| Some((s.position, s.music_template_id.filter(|t| !known.contains(t))?)));
        if let Some((position, template)) = orphan {
            return Err(CoreError::Argument(unknown_sequence_in_slot(position + 1, template)));
        }
        validate_screen_slots(db, &next).await?;
        let Some(clock) = clock else {
            db.add(&mut next).await?;
            return Ok(mapping::clock_dto(&next));
        };
        let old = clock.slots.clone();
        let mut slots = std::mem::take(&mut next.slots);
        slots.iter_mut().for_each(|s| s.clock_id = next.id);
        let mut row = clock;
        *row = next;
        let mut save = db.save();
        save.remove_range(&old).update(&mut row).add_range(&mut slots);
        save.commit().await?;
        Ok(mapping::clock_dto(&Clock { slots, ..row.into_inner() }))
    })
}

/// L'horloge visee par `dto` : par son numero, sinon par son code.
fn find_clock<'c>(db: &'c mut RadioDbContext, dto: &ClockDto) -> radio_server_data::Query<'c, Clock> {
    let query = db.query::<Clock>().filter("`StationId` = ?", params![dto.station_id]);
    if dto.id > 0 {
        query.filter("`Id` = ?", params![dto.id])
    } else {
        query.filter("`Code` = ?", params![&dto.code])
    }
}

/// Numero de l'horloge existante visee par `dto` (son numero, sinon son code) sur MariaDB, lu hors de la transaction de l'ecriture (ou dans la transaction
/// partagee de l'appelant) ; `None` sur SQLite, ou pour une horloge nouvelle. Sert seulement a prendre la ligne par sa cle.
async fn existing_clock_id(db: &mut RadioDbContext, dto: &ClockDto) -> std::result::Result<Option<i32>, DbError> {
    if !db.is_mysql() {
        return Ok(None);
    }
    if dto.id > 0 {
        return Ok(Some(dto.id));
    }
    find_clock(db, dto).column("`Id`").await
}

/// Verrou exclusif de la ligne de l'horloge (MariaDB, par sa cle) jusqu'a la fin de la transaction. Faux si elle n'existe plus.
async fn lock_clock_row(db: &mut RadioDbContext, station_id: i32, clock_id: i32) -> std::result::Result<bool, DbError> {
    let sql = "SELECT `Id` FROM `Clocks` WHERE `Id` = ? AND `StationId` = ? FOR UPDATE";
    Ok(db.scalar::<i32>(sql, &params![clock_id, station_id]).await?.is_some())
}

/// L'horloge en base visee par `dto` contient-elle un creneau Condition ? Lu dans l'etat valide le plus recent, jusqu'a la fin de la transaction de l'ecriture.
/// MariaDB : la ligne de l'horloge est deja prise (`locked`, [`lock_clock_row`]) ; ses creneaux sont lus LOCK IN SHARE MODE (jamais l'instantane d'une transaction
/// partagee) ; aucun autre enregistrement de l'horloge ne peut les changer sans cette ligne. Sans ligne prise (horloge nouvelle), rien en base. SQLite : une
/// ecriture neutre sur la ligne prend le verrou d'ecriture de la base, les lectures suivantes sont a jour.
async fn stored_condition(db: &mut RadioDbContext, dto: &ClockDto, locked: Option<i32>) -> std::result::Result<bool, DbError> {
    if db.is_mysql() {
        let Some(locked) = locked else { return Ok(false) };
        let sql = "SELECT COUNT(*) FROM `ClockSlots` WHERE `ClockId` = ? AND `Kind` = ? LOCK IN SHARE MODE";
        return Ok(db
            .scalar::<i64>(sql, &params![locked, ClockSlotKind::Condition])
            .await?
            .unwrap_or(0)
            > 0);
    }
    find_clock(db, dto).update("`Code` = `Code`", params![]).await?;
    find_clock(db, dto)
        .filter(
            "EXISTS (SELECT 1 FROM `ClockSlots` AS `s` WHERE `s`.`ClockId` = `Clocks`.`Id` AND `s`.`Kind` = ?)",
            params![ClockSlotKind::Condition],
        )
        .any()
        .await
}

/// Horloges de la station, dans l'ordre des numeros ; MariaDB : leurs lignes sont prises FOR UPDATE par leur cle, dans cet ordre, jusqu'a la fin de la
/// transaction. Pour les ecritures qui touchent les creneaux ou les lignes de plusieurs horloges (suppression d'une liste d'ecran, d'une station) : elles prennent
/// les lignes avant les creneaux, comme [`save_clock`]. Les numeros sont lus d'abord, puis verrouilles par la cle primaire : une horloge creee pendant ce temps
/// n'est pas couverte. Deux cas residuels (creation d'une horloge pendant la suppression d'une liste, plan de station contre suppression) peuvent encore
/// s'interbloquer : MariaDB le detecte et la transaction est rejouee, sans ecrasement (ADR-0011, complement du 2026-11-12). SQLite : simple lecture, la transaction
/// tient le verrou de la base des sa premiere ecriture.
pub(super) async fn lock_station_clocks(db: &mut RadioDbContext, station_id: i32) -> std::result::Result<Vec<i32>, DbError> {
    let ids = db
        .query::<Clock>()
        .filter("`StationId` = ?", params![station_id])
        .order_by("`Id`")
        .columns::<i32>("`Id`")
        .await?;
    if !db.is_mysql() || ids.is_empty() {
        return Ok(ids);
    }
    db.rows(
        "SELECT `Id` FROM `Clocks` WHERE `Id` IN ? ORDER BY `Id` FOR UPDATE",
        &params![list(ids)],
    )
    .await
}

/// Verrou des sequences citees ou supprimees, jusqu'a la fin de la transaction : une suppression et une ecriture qui cite la meme sequence se suivent, jamais en
/// meme temps. Aucune cle etrangere n'est ajoutee : des references pendantes anciennes ne doivent pas faire echouer une migration. Rend les sequences citees qui
/// existent dans la station, dans l'etat valide le plus recent :
/// - MariaDB : SELECT … FOR UPDATE, verrou exclusif des lignes et lecture verrouillante, qui ignore l'instantane REPEATABLE READ d'une transaction deja commencee
///   (elle a souvent lu avant) ; lignes prises dans l'ordre de la cle, pas d'interblocage entre deux ecritures ;
/// - SQLite : une ecriture sur les lignes prend le verrou d'ecriture de la base (toutes les ecritures se suivent), puis une lecture.
pub(super) async fn lock_templates(
    db: &mut RadioDbContext,
    station_id: i32,
    ids: impl IntoIterator<Item = i32>,
) -> std::result::Result<HashSet<i32>, DbError> {
    let ids: std::collections::BTreeSet<i32> = ids.into_iter().collect();
    if ids.is_empty() {
        return Ok(HashSet::new());
    }
    let args = params![station_id, list(ids)];
    let filter = "`StationId` = ? AND `Id` IN ?";
    let found: Vec<i32> = if db.is_mysql() {
        db.rows(
            &format!("SELECT `Id` FROM `MusicTemplates` WHERE {filter} ORDER BY `Id` FOR UPDATE"),
            &args,
        )
        .await?
    } else {
        db.query::<MusicTemplate>()
            .filter(filter, args.clone())
            .update("`UpdatedAtUtc` = `UpdatedAtUtc`", params![])
            .await?;
        db.query::<MusicTemplate>().filter(filter, args).columns("`Id`").await?
    };
    Ok(found.into_iter().collect())
}

/// Ce qui cite une sequence (codes des horloges, cases de grille, exceptions de date), dans l'etat valide le plus recent. MariaDB : lectures verrouillantes (LOCK IN
/// SHARE MODE), qui ignorent l'instantane REPEATABLE READ d'une transaction deja commencee et voient ce qu'une autre transaction a valide avant que le verrou de la
/// sequence ne soit pris. SQLite : la transaction tient deja le verrou d'ecriture, ses lectures sont a jour.
async fn current_uses(db: &mut RadioDbContext, station_id: i32, template_id: i32) -> std::result::Result<(Vec<String>, i32, i32), DbError> {
    let lock = if db.is_mysql() { " LOCK IN SHARE MODE" } else { "" };
    let args = params![station_id, template_id];
    let sql =
        "SELECT c.`Code` FROM `ClockSlots` s JOIN `Clocks` c ON c.`Id` = s.`ClockId` WHERE c.`StationId` = ? AND s.`MusicTemplateId` = ?";
    let codes = db.rows::<String>(&format!("{sql}{lock}"), &args).await?;
    let mut counts = [0; 2];
    for (count, table) in counts.iter_mut().zip(["GridAssignments", "GridExceptions"]) {
        let sql = format!("SELECT COUNT(*) FROM `{table}` WHERE `StationId` = ? AND `MusicTemplateId` = ?{lock}");
        *count = count32(db.scalar::<i64>(&sql, &args).await?.unwrap_or(0));
    }
    Ok((ordered_codes(codes), counts[0], counts[1]))
}

/// Codes sans doublon, dans l'ordre alphabetique sans la casse.
fn ordered_codes(codes: Vec<String>) -> Vec<String> {
    let mut seen = HashSet::new();
    let mut codes: Vec<String> = codes.into_iter().filter(|c| seen.insert(c.clone())).collect();
    codes.sort_by(|a, b| text::cmp_ordinal(&text::upper(a), &text::upper(b)));
    codes
}

async fn template_delete_blockers(
    db: &mut RadioDbContext,
    station_id: i32,
    templates: &[MusicTemplate],
) -> std::result::Result<HashMap<i32, Vec<String>>, DbError> {
    if templates.is_empty() {
        return Ok(HashMap::new());
    }
    let sql = "SELECT DISTINCT c.`Code`, s.`MusicTemplateId` FROM `ClockSlots` s JOIN `Clocks` c ON c.`Id` = s.`ClockId` WHERE c.`StationId` = ? AND s.`MusicTemplateId` IS NOT NULL";
    let mut clocks: HashMap<i32, Vec<String>> = HashMap::new();
    for (code, template) in db.rows::<(String, i32)>(sql, &params![station_id]).await? {
        clocks.entry(template).or_default().push(code);
    }
    let cited = "`StationId` = ? AND `MusicTemplateId` IS NOT NULL";
    let cells = db
        .query::<GridAssignment>()
        .filter(cited, params![station_id])
        .columns::<i32>("`MusicTemplateId`")
        .await?;
    let exceptions = db
        .query::<GridException>()
        .filter(cited, params![station_id])
        .columns::<i32>("`MusicTemplateId`")
        .await?;
    let count = |ids: &[i32], id: i32| ids.iter().filter(|i| **i == id).count() as i32;
    // Les phrases sont celles du contrat (sequence_deletion) : la demonstration du poste repond avec les memes mots.
    let blockers = |t: &MusicTemplate| {
        let codes = ordered_codes(clocks.get(&t.id).cloned().unwrap_or_default());
        sequence_deletion::blockers(&t.code, &codes, count(&cells, t.id), count(&exceptions, t.id))
    };
    Ok(templates
        .iter()
        .map(|t| (t.id, blockers(t)))
        .filter(|(_, reasons)| !reasons.is_empty())
        .collect())
}

fn with_blockers(template: &MusicTemplate, blockers: &HashMap<i32, Vec<String>>) -> MusicTemplateDto {
    MusicTemplateDto {
        delete_blockers: Some(blockers.get(&template.id).cloned().unwrap_or_default()),
        ..mapping::music_template_dto(template)
    }
}

fn sequence_gone(dto: &MusicTemplateDto) -> CoreError {
    CoreError::InvalidOperation(format!(
        "La séquence {} (n° {}) n'existe plus dans cette station : elle a été supprimée. Pour la garder, enregistrez-la comme une nouvelle séquence (Dupliquer).",
        dto.code, dto.id
    ))
}

fn validate(clock: &Clock) -> Result<()> {
    if text::is_blank(Some(&clock.code)) {
        return Err(CoreError::argument("Code d'horloge obligatoire."));
    }
    clock
        .slots
        .iter()
        .try_for_each(|s| slot_problem(clock, s).map_or(Ok(()), |problem| Err(CoreError::Argument(problem))))
}

fn slot_problem(clock: &Clock, s: &ClockSlot) -> Option<String> {
    let slot = format!("Créneau {}", s.position + 1);
    let main = clock.log_list_id == LogListDto::MAIN_ID;
    if !(0..=HOUR_MS).contains(&s.offset_ms) {
        return Some(format!("{slot} : décalage hors de l'heure ({} ms).", s.offset_ms));
    }
    if !(0..=2).contains(&s.timing) {
        return Some(format!("{slot} : timing invalide ({}).", s.timing));
    }
    let nominal = voice_slot_rules::MIN_NOMINAL_MS..=voice_slot_rules::MAX_NOMINAL_MS;
    match s.kind {
        ClockSlotKind::Item if s.media_item_id.is_none() => Some(format!("{slot} : élément fixe sans MediaItemId.")),
        ClockSlotKind::AutoHook if s.max_items.is_some_and(|n| !(1..=10).contains(&n)) => {
            Some(format!("{slot} : extraits à venir, entre 1 et 10 titres."))
        }
        ClockSlotKind::Fill if s.fill_until_ms.is_some_and(|f| !(1..=HOUR_MS).contains(&f)) => {
            Some(format!("{slot} : cible de remplissage hors de l'heure."))
        }
        // Un poste plus ancien (contrat < 1.5) renvoie le creneau sans sa liste : refuse plutot que perdu en silence.
        ClockSlotKind::ListInsert if s.log_list_id.is_none_or(|l| l <= 0) => Some(format!(
            "{slot} : écran sans liste (choisissez ECRAN15, ECRAN45… ; un poste antérieur à 0.2.12 ne sait pas enregistrer ce créneau, mettez-le à jour)."
        )),
        ClockSlotKind::VoiceTrack if s.duration_ms.is_some_and(|d| !nominal.contains(&d)) => Some(format!(
            "{slot} : durée prévue d'un voice track entre {} s et {} min ({} ms).",
            voice_slot_rules::MIN_NOMINAL_MS / 1000,
            voice_slot_rules::MAX_NOMINAL_MS / 60_000,
            s.duration_ms.unwrap_or_default()
        )),
        ClockSlotKind::VoiceTrack if !main => Some(format!(
            "{slot} : un emplacement voice track ne se place que dans une horloge de la liste principale."
        )),
        // Horloge d'un ecran : la condition y serait jugee au debut de l'heure, pas a la minute ou l'ecran passe.
        ClockSlotKind::Condition if !main => Some(format!("{} (créneau {})", clock_conditions::MAIN_LIST_ONLY, s.position + 1)),
        // Un creneau Condition sans cas (ce qu'un poste de moins de 1.30 renvoie) ou invalide : refuse plutot que muet a l'antenne. La regle et ses phrases sont
        // celles du contrat (clock_conditions::problem) : le poste dit la meme chose avant d'envoyer.
        ClockSlotKind::Condition => {
            let slot_dto: ClockSlotDto = mapping::clock_slot_dto(s);
            clock_conditions::problem(&slot_dto).map(|problem| format!("{slot} (condition), {problem}."))
        }
        _ => None,
    }
}

/// Creneaux Ecran (complement ADR-0011 du 2026-09-30) : seulement dans une horloge de la liste principale, vers une liste separee de la station, chacune une
/// seule fois.
async fn validate_screen_slots(db: &mut RadioDbContext, clock: &Clock) -> Result<()> {
    let screens: Vec<(i32, i32)> = clock
        .slots
        .iter()
        .filter(|s| s.kind == ClockSlotKind::ListInsert)
        .filter_map(|s| Some((s.position, s.log_list_id?)))
        .collect();
    if screens.is_empty() {
        return Ok(());
    }
    if clock.log_list_id != LogListDto::MAIN_ID {
        return Err(CoreError::argument(
            "Un créneau Écran (liste séparée) ne se place que dans une horloge de la liste principale.",
        ));
    }
    let ids: Vec<i32> = screens.iter().map(|s| s.1).collect();
    let known: Vec<i32> = db
        .query::<LogList>()
        .filter("`StationId` = ? AND `Id` IN ?", params![clock.station_id, list(&ids)])
        .columns("`Id`")
        .await?;
    if let Some((position, id)) = screens.iter().find(|s| !known.contains(&s.1)) {
        return Err(CoreError::Argument(format!(
            "Créneau {} : liste d'écran #{id} inconnue pour cette station.",
            position + 1
        )));
    }
    if let Some(twice) = distinct(&ids).into_iter().find(|id| ids.iter().filter(|i| *i == id).count() > 1) {
        return Err(CoreError::Argument(format!(
            "L'écran #{twice} est placé deux fois dans l'horloge : un seul créneau Écran par liste."
        )));
    }
    Ok(())
}
