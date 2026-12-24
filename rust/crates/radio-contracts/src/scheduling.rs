//! Porté de `Scheduling.cs`.

use chrono::NaiveDate;

use crate::media::{CuePointsDto, ItemKind};
use crate::time::DateTime;
use crate::voice_tracking::{VoiceDuckDto, VoiceOverlayDto};
use crate::{record, wire_enum};

wire_enum! {
    /// Nature d'un creneau d'horloge.
    pub enum ClockSlotKind {
        /// Un element choisi dans une source (categorie / dossier virtuel + filtres) selon les regles de rotation.
        Pick = 0,
        /// Un element fixe de la mediatheque (jingle, indicatif, habillage).
        Item = 1,
        /// Les creneaux d'un modele musical, dans l'ordre.
        Template = 2,
        /// Repere horaire : l'element suivant recoit une heure fixe (hard) ou souple (soft) a OffsetMs.
        Marker = 3,
        /// Remplissage : elements choisis dans la source (ou le modele, en boucle) jusqu'au prochain repere ou a la fin de l'heure.
        Fill = 4,
        /// Écran publicitaire : les spots reserves par les campagnes pour cette liste, ce jour et cette heure, par priorite decroissante (MaxItems = plafond de spots).
        AdBreak = 5,
        /// « Extraits à venir » (ADR-0029) : montage des hooks des MaxItems prochains titres (3 par defaut), rendu par l'automation au prechargement ; duree nominale 8 s par titre.
        AutoHook = 6,
        /// « Écran (liste séparée) » (complement ADR-0011 du 2026-09-30, ecrans dans l'heure) : les lignes de l'heure de la liste LogListId (ecran
        /// pub H15, H45…), generee juste avant, recopiees a cette place dans l'heure principale, comme le conteneur AllFromSubPlaylist de mAirList.
        /// OffsetMs / Timing comme les autres creneaux (heure fixe : l'ecran part a son heure ; enchaine : il suit le bloc precedent). L'heure de
        /// l'ecran est alors marquee integree : son evenement InsertList ne l'insere pas une seconde fois.
        ListInsert = 7,
        /// « Voice track » (contrat 1.13, complement ADR-0014 du 2026-11-02) : emplacement d'une voix a enregistrer a l'avance. La generation pose une
        /// ligne Voicetrack sans media (LogEntryDto.VoiceSlotMs = duree nominale, ClockSlotDto.DurationMs, 20 s par defaut) comptee dans le minutage
        /// de l'heure ; l'animateur la remplit depuis le poste. Un emplacement encore vide au chargement de l'heure est retire, jamais diffuse.
        /// Liste principale seulement.
        VoiceTrack = 8,
        /// « Condition » (contrat 1.30, complement ADR-0011 du 2026-11-11) : le contenu du creneau depend du jour et de l'heure, a la
        /// minute. Le creneau porte une liste ordonnee de cas (`ClockSlotDto::branches`) : le premier qui correspond gagne, le dernier est
        /// toujours « Sinon ». Un cas donne un element fixe, un titre tire dans une source, ou rien. OffsetMs / Timing / Label comme les autres creneaux ;
        /// les autres champs du creneau sont ignores. Regle du jugement : `clock_conditions`.
        Condition = 9,
    }
}

wire_enum! {
    pub enum ScheduleConflictKind {
        /// Aucune horloge dans la grille pour cette heure.
        NoClock = 0,
        /// La source d'un creneau ne contient aucun element utilisable.
        EmptySource = 1,
        /// Aucun candidat meme sans regle (dayparts, dates, duree maximale).
        NoCandidate = 2,
        /// Une regle de rotation a ete assouplie pour trouver un candidat.
        RuleRelaxed = 3,
        /// L'heure depasse 60 minutes.
        HourOverrun = 4,
        /// L'heure est trop courte.
        HourUnderrun = 5,
        /// L'element precedent deborde sur une heure fixe / souple.
        MarkerOverrun = 6,
        /// Trou avant une heure fixe / souple.
        MarkerGap = 7,
        /// Element fixe manquant ou fichier absent.
        MissingFile = 8,
        /// Element fixe desactive, hors dates ou introuvable.
        ItemUnavailable = 9,
        /// Heure deja chargee dans la playlist : non regeneree.
        HourLocked = 10,
        /// Note d'audit : l'heure a ete retouchee a la main (ligne remplacee, ajoutee, deplacee, voice track). Jamais une erreur.
        ManualEdit = 11,
        /// Écran pub plein : des passages reserves n'ont pas ete places (plafond de spots du creneau).
        ScreenFull = 12,
        /// Écran (liste separee) planifie a cette heure qu'aucun evenement InsertList n'insere a l'antenne : sa place n'est pas reservee
        /// dans l'heure principale (complement ADR-0020 du 2026-09-30).
        ScreenNotInserted = 13,
        /// Creneau Ecran de l'horloge sans rien a integrer : la liste de l'ecran n'a pas d'heure generee (avertissement) ou une heure vide (info)
        /// a cette heure (complement ADR-0011 du 2026-09-30, ecrans dans l'heure).
        ScreenMissing = 14,
    }
}

wire_enum! {
    pub enum ConflictSeverity {
        Info = 0,
        Warning = 1,
        Error = 2,
    }
}

record! {
    /// Conflit de programmation, toujours explicite, rattache a une heure et si possible a une position. Trois morceaux lisibles par un
    /// operateur : le libelle vient du catalogue (`schedule_conflict_text::label`), `message` est une phrase en
    /// heure locale de la station (jamais d'UTC), `advice` dit quoi faire (le catalogue fournit un conseil par defaut si
    /// null), `detail` garde les chiffres techniques (fenetres, penalites, paliers) pour l'infobulle et le support.
    /// Champs ajoutes le 2026-09-23 : optionnels, un client ou un serveur plus ancien les ignore.
    pub struct ScheduleConflictDto {
        pub kind: ScheduleConflictKind,
        pub severity: ConflictSeverity,
        pub hour_start_utc: DateTime,
        pub position: Option<i32>,
        pub message: String,
        pub advice: Option<String>,
        pub detail: Option<String>,
    }
}

record! {
    /// Une entree du vocabulaire des conflits : nature, gravite representative, libelle court, ce que cela veut dire, quoi faire.
    pub struct ScheduleConflictHelp {
        pub kind: ScheduleConflictKind,
        pub severity: ConflictSeverity,
        pub label: String,
        pub explanation: String,
        pub advice: String,
    }
}

/// Vocabulaire unique des conflits de programmation, en francais, partage par le client, la CLI et le serveur : un libelle court
/// qui nomme le probleme, une explication d'une phrase, un conseil. Les variantes par gravite (rotation assouplie / regles ignorees /
/// ecart accepte…) sont des entrees distinctes ; toute nature a au moins une entree (test de couverture).
pub mod schedule_conflict_text {
    use std::sync::LazyLock;

    use crate::scheduling::{ConflictSeverity, GenerationReportDto, ScheduleConflictHelp, ScheduleConflictKind};
    use crate::text;

    fn help(kind: ScheduleConflictKind, severity: ConflictSeverity, label: &str, explanation: &str, advice: &str) -> ScheduleConflictHelp {
        ScheduleConflictHelp {
            kind,
            severity,
            label: label.to_owned(),
            explanation: explanation.to_owned(),
            advice: advice.to_owned(),
        }
    }

    static CATALOGUE: LazyLock<Vec<ScheduleConflictHelp>> = LazyLock::new(|| {
        vec![
            help(
                ScheduleConflictKind::NoClock,
                ConflictSeverity::Error,
                "Aucune horloge",
                "La grille n'a pas d'horloge pour cette heure : rien ne peut être programmé.",
                "Affectez une horloge à cette case dans l'onglet GRILLE (ou posez une exception de date).",
            ),
            help(
                ScheduleConflictKind::EmptySource,
                ConflictSeverity::Error,
                "Catégorie vide",
                "Le créneau tire dans une catégorie ou un dossier qui ne contient aucun titre actif.",
                "Ajoutez des titres dans cette catégorie, ou changez la source du créneau dans l'onglet HORLOGES.",
            ),
            help(
                ScheduleConflictKind::EmptySource,
                ConflictSeverity::Info,
                "Écran sans campagne",
                "Aucune campagne n'a réservé cet écran publicitaire à cette heure : il reste vide.",
                "Rien à faire si c'est voulu ; sinon réservez ce passage dans l'onglet CAMPAGNES.",
            ),
            help(
                ScheduleConflictKind::NoCandidate,
                ConflictSeverity::Error,
                "Aucun titre possible",
                "Tous les titres de la source sont exclus à cette heure (masque de diffusion, dates de validité, durée maximale, fichier manquant).",
                "Élargissez le masque de diffusion ou les dates de validité des titres, ou ajoutez des titres à la source.",
            ),
            help(
                ScheduleConflictKind::RuleRelaxed,
                ConflictSeverity::Warning,
                "Rotation assouplie",
                "Pour trouver un titre, la séparation demandée (artiste, titre, album ou énergie) a été réduite ; le message dit laquelle et de combien.",
                "Ajoutez des titres à la catégorie ou réduisez les séparations dans l'onglet RÈGLES ; sinon, acceptable tel quel.",
            ),
            help(
                ScheduleConflictKind::RuleRelaxed,
                ConflictSeverity::Error,
                "Règles ignorées",
                "Aucun titre ne respectait les règles, même assouplies : le titre choisi repasse trop tôt.",
                "La catégorie est trop petite pour cette rotation : ajoutez des titres ou allégez les règles dans l'onglet RÈGLES.",
            ),
            help(
                ScheduleConflictKind::RuleRelaxed,
                ConflictSeverity::Info,
                "Écart accepté",
                "Une règle est légèrement enfreinte, dans le budget de pénalité autorisé par les règles de la station.",
                "Rien à faire.",
            ),
            help(
                ScheduleConflictKind::HourOverrun,
                ConflictSeverity::Warning,
                "Heure trop longue",
                "L'heure planifiée dépasse 60:00 : le dernier titre sera coupé par le repère de l'heure suivante ou la décalera.",
                "Retirez un titre ou raccourcissez un remplissage ; sinon l'antenne coupera en fondu au top de l'heure suivante.",
            ),
            help(
                ScheduleConflictKind::HourUnderrun,
                ConflictSeverity::Error,
                "Heure trop courte",
                "Il manque du temps pour arriver à 60:00 : l'heure suivante partira en avance, ou un silence apparaîtra si un repère attend son heure.",
                "Ajoutez un titre, ou un remplissage automatique en fin d'horloge.",
            ),
            help(
                ScheduleConflictKind::HourUnderrun,
                ConflictSeverity::Warning,
                "Écran incomplet",
                "L'écran publicitaire n'atteint pas sa durée cible.",
                "Réservez plus de spots pour cet écran, ou ajoutez un remplissage dans son horloge.",
            ),
            help(
                ScheduleConflictKind::MarkerOverrun,
                ConflictSeverity::Warning,
                "Débordement sur un repère",
                "Le titre placé avant un repère déborde dessus : devant un repère fixe il sera coupé en fondu, devant un repère souple le repère est décalé d'autant.",
                "Réduisez le remplissage avant ce repère, ou déplacez le repère dans l'onglet HORLOGES.",
            ),
            help(
                ScheduleConflictKind::MarkerGap,
                ConflictSeverity::Error,
                "Trou avant un repère",
                "Rien n'est prévu pendant un moment avant un repère : silence à l'antenne si le repère attend son heure.",
                "Ajoutez un titre ou un remplissage avant le repère, ou retirez l'heure du repère (simple enchaînement).",
            ),
            help(
                ScheduleConflictKind::MissingFile,
                ConflictSeverity::Error,
                "Fichier manquant",
                "Un élément est programmé mais son fichier est introuvable sur le serveur : l'antenne le sautera.",
                "Rescannez la médiathèque ou remplacez l'élément.",
            ),
            help(
                ScheduleConflictKind::ItemUnavailable,
                ConflictSeverity::Error,
                "Élément indisponible",
                "L'élément fixe du créneau (ou sa séquence musicale) est désactivé, hors dates, hors masque ou supprimé.",
                "Choisissez un autre élément dans l'horloge, ou réactivez-le dans la médiathèque.",
            ),
            help(
                ScheduleConflictKind::ItemUnavailable,
                ConflictSeverity::Warning,
                "Hors masque de diffusion",
                "Un élément placé à la main passe à une heure que son masque de diffusion ou ses dates de validité excluent ; il passera quand même.",
                "Déplacez-le à une heure autorisée, ou élargissez son masque dans la médiathèque.",
            ),
            help(
                ScheduleConflictKind::HourLocked,
                ConflictSeverity::Warning,
                "Heure déjà à l'antenne",
                "Cette heure est déjà chargée dans la playlist : elle n'a pas été regénérée.",
                "Modifiez-la directement dans la playlist d'antenne.",
            ),
            help(
                ScheduleConflictKind::HourLocked,
                ConflictSeverity::Info,
                "Heure conservée",
                "Cette heure modifiée à la main a été conservée telle quelle (option « conserver les heures modifiées à la main »).",
                "Rien à faire ; décochez l'option pour la regénérer.",
            ),
            help(
                ScheduleConflictKind::ManualEdit,
                ConflictSeverity::Info,
                "Modifiée à la main",
                "L'heure a été retouchée par un opérateur (ligne remplacée, ajoutée, déplacée ou voice track) : le générateur ne l'écrase plus sans confirmation.",
                "Rien à faire.",
            ),
            help(
                ScheduleConflictKind::ScreenFull,
                ConflictSeverity::Warning,
                "Écran plein",
                "L'écran publicitaire a atteint son nombre maximal de spots : des passages réservés n'ont pas été placés.",
                "Augmentez le plafond de spots de l'écran dans l'onglet HORLOGES, ou déplacez la réservation dans l'onglet CAMPAGNES.",
            ),
            help(
                ScheduleConflictKind::ScreenNotInserted,
                ConflictSeverity::Warning,
                "Écran non inséré",
                "Un écran est planifié à cette heure mais aucun événement ne l'insère à l'antenne : il ne passera pas et sa place n'est pas réservée dans l'heure.",
                "Créez l'événement d'insertion de l'écran (action InsertList) dans les événements, ou supprimez la liste si elle ne sert plus.",
            ),
            help(
                ScheduleConflictKind::ScreenMissing,
                ConflictSeverity::Warning,
                "Écran non généré",
                "L'horloge place un écran dans l'heure, mais la liste de cet écran n'a pas d'heure générée à cette heure : rien n'a été intégré.",
                "Générez toutes les listes (écrans puis principale) ; un écran généré plus tard est inséré par son événement, ou intégré en régénérant l'heure principale.",
            ),
            help(
                ScheduleConflictKind::ScreenMissing,
                ConflictSeverity::Info,
                "Écran vide",
                "L'heure de l'écran existe mais ne contient aucune ligne : rien n'a été intégré dans l'heure principale.",
                "Rien à faire si c'est voulu ; sinon vérifiez l'horloge de l'écran (onglet HORLOGES, liste de l'écran).",
            ),
        ]
    });

    /// Le catalogue complet, dans l'ordre d'affichage de l'aide.
    pub fn catalogue() -> &'static [ScheduleConflictHelp] {
        &CATALOGUE
    }

    /// Entree du catalogue pour cette nature et cette gravite ; a defaut, la premiere entree de la nature (toujours presente).
    pub fn entry(kind: ScheduleConflictKind, severity: ConflictSeverity) -> ScheduleConflictHelp {
        let mut entries = CATALOGUE.iter().filter(|e| e.kind == kind);
        let exact = entries.clone().find(|e| e.severity == severity);
        exact.or_else(|| entries.next()).cloned().unwrap_or_else(|| {
            help(
                kind,
                severity,
                &kind.to_string(),
                "Conflit de programmation.",
                "Vérifiez l'heure dans la fenêtre Programmation.",
            )
        })
    }

    /// Libelle court qui nomme le probleme : « Rotation assouplie », « Trou avant un repère »…
    pub fn label(kind: ScheduleConflictKind, severity: ConflictSeverity) -> String {
        entry(kind, severity).label
    }

    /// Ce que le conflit veut dire, en une phrase (variante de la gravite si elle existe).
    pub fn explanation(kind: ScheduleConflictKind, severity: Option<ConflictSeverity>) -> String {
        entry(kind, severity.unwrap_or_else(|| representative_severity(kind))).explanation
    }

    /// Quoi faire, quand le serveur n'a pas ecrit de conseil plus precis.
    pub fn default_advice(kind: ScheduleConflictKind, severity: Option<ConflictSeverity>) -> String {
        entry(kind, severity.unwrap_or_else(|| representative_severity(kind))).advice
    }

    /// Gravite de la premiere entree du catalogue pour la nature (la plus courante).
    pub fn representative_severity(kind: ScheduleConflictKind) -> ConflictSeverity {
        CATALOGUE
            .iter()
            .find(|e| e.kind == kind)
            .map_or(ConflictSeverity::Error, |e| e.severity)
    }

    /// Gravite en mots d'operateur : « À CORRIGER » (erreur), « À VÉRIFIER » (avertissement), « INFO ».
    pub fn severity_label(severity: ConflictSeverity) -> &'static str {
        match severity {
            ConflictSeverity::Error => "À CORRIGER",
            ConflictSeverity::Warning => "À VÉRIFIER",
            _ => "INFO",
        }
    }

    /// Compteurs courts pour une ligne d'heure : « 2 à corriger · 1 à vérifier », « 1 à vérifier », vide quand tout est propre.
    pub fn counts(errors: i32, warnings: i32) -> String {
        let mut parts = Vec::new();
        if errors > 0 {
            parts.push(format!("{errors} à corriger"));
        }
        if warnings > 0 {
            parts.push(format!("{warnings} à vérifier"));
        }
        parts.join(" · ")
    }

    /// Compteurs en phrase pour un resume : « 2 problèmes à corriger · 5 points à vérifier », « rien à corriger » quand tout est propre.
    pub fn summary(errors: i32, warnings: i32) -> String {
        let mut parts = Vec::new();
        match errors {
            ..=0 => {}
            1 => parts.push("1 problème à corriger".to_owned()),
            n => parts.push(format!("{n} problèmes à corriger")),
        }
        match warnings {
            ..=0 => {}
            1 => parts.push("1 point à vérifier".to_owned()),
            n => parts.push(format!("{n} points à vérifier")),
        }
        if parts.is_empty() {
            "rien à corriger".to_owned()
        } else {
            parts.join(" · ")
        }
    }

    /// Resume d'une generation : « 24 heures générées, 933 éléments · 2 problèmes à corriger · 5 points à vérifier · 1 heure ignorée · 1,2 s » ;
    /// toutes les listes : « 72 heures générées (Liste principale 24 · Écran pub H15 24 · Écran pub H45 24), 1 080 éléments · … ».
    pub fn describe(r: &GenerationReportDto) -> String {
        let mut hours = match r.hours_generated {
            0 => "Aucune heure générée".to_owned(),
            1 => "1 heure générée".to_owned(),
            n => format!("{n} heures générées"),
        };
        if let Some(lists) = r.lists.as_ref().filter(|l| l.len() > 1) {
            let named: Vec<String> = lists.iter().map(|l| format!("{} {}", l.name, l.hours_generated)).collect();
            hours += &format!(" ({})", named.join(" · "));
        }
        let entries = if r.entries == 1 {
            "1 élément".to_owned()
        } else {
            format!("{} éléments", r.entries)
        };
        let skipped = match r.hours_skipped {
            0 => String::new(),
            1 => " · 1 heure ignorée".to_owned(),
            n => format!(" · {n} heures ignorées"),
        };
        let elapsed = text::fixed(r.elapsed_seconds, 1).replace('.', ",");
        format!("{hours}, {entries} · {}{skipped} · {elapsed} s", summary(r.errors(), r.warnings()))
    }
}

/// En-tete d'un groupe de lignes d'ecran (complement ADR-0011 du 2026-09-30, ecrans dans l'heure), partage par le poste (onglet LOG, playlist
/// d'antenne) et la CLI : « ÉCRAN PUB H15 · 1:35 » (nom de l'ecran en capitales, temps d'antenne total du groupe en m:ss).
pub mod screen_group_text {
    use crate::text;

    /// « ÉCRAN PUB H15 · 1:35 ».
    pub fn header(name: &str, air_ms: i64) -> String {
        let seconds = (air_ms.max(0) as f64 / 1000.0).round() as i64;
        // Comme en C#, les heures repartent de zéro au bout d'un jour.
        let length = if seconds >= 3600 {
            format!("{}:{:02}:{:02}", seconds / 3600 % 24, seconds / 60 % 60, seconds % 60)
        } else {
            format!("{}:{:02}", seconds / 60, seconds % 60)
        };
        let name = if text::is_blank(Some(name)) { "Écran" } else { name.trim() };
        // La culture française met aussi une majuscule au « ı » sans point, que `ToUpperInvariant` laisse.
        format!("{} · {length}", text::upper(name).replace('ı', "I"))
    }
}

record! {
    /// Source d'un choix : categorie (avec ses sous-categories) et/ou dossier virtuel (avec son sous-arbre), filtres optionnels.
    pub struct PickSourceDto {
        pub category_id: Option<i32>,
        pub virtual_folder_id: Option<i32>,
        pub year_from: Option<i32>,
        pub year_to: Option<i32>,
        pub energy_min: Option<i32>,
        pub energy_max: Option<i32>,
        pub genre: Option<String>,
        pub mood: Option<String>,
    }
}

record! {
    /// Creneau d'horloge. Timing : 0 Normal, 1 Hard, 2 Soft (applique au premier element produit, ou a l'element suivant pour un Marker).
    /// LogListId (contrat 1.5) : liste inseree par un creneau Ecran (`ClockSlotKind::ListInsert`) ; null pour les autres natures.
    /// DurationMs (contrat 1.13) : duree nominale d'un emplacement voice track (`ClockSlotKind::VoiceTrack`), null = 20 s ; ignoree
    /// pour les autres natures.
    /// Branches (contrat 1.30) : les cas d'un creneau Condition (`ClockSlotKind::Condition`), dans l'ordre ; null pour les autres natures
    /// et avec un serveur ou un poste de moins de 1.30.
    pub struct ClockSlotDto {
        pub id: i32,
        pub position: i32,
        pub kind: ClockSlotKind,
        pub label: Option<String>,
        pub offset_ms: i32,
        pub timing: i32,
        pub media_item_id: Option<i64>,
        pub music_template_id: Option<i32>,
        pub source: PickSourceDto,
        pub fill_until_ms: Option<i32>,
        pub max_items: Option<i32>,
        pub block: i32 = 1,
        pub log_list_id: Option<i32>,
        pub duration_ms: Option<i32>,
        pub branches: Option<Vec<ClockSlotBranchDto>>,
    }
}

record! {
    /// Un cas d'un creneau Condition (contrat 1.30, complement ADR-0011 du 2026-11-11). `days_mask` : jours ou le cas vaut, bit n =
    /// System.DayOfWeek n (bit 0 dimanche … bit 6 samedi), de 1 a 127. `from_minute` (0 a 1439, incluse) et `to_minute`
    /// (1 a 1440, exclue ; 1440 = minuit en fin de journee) : plage en minutes du jour, heure locale de la station ; une fin avant le debut : la plage
    /// passe minuit et appartient au jour ou elle commence. `kind` : contenu du cas, `ClockSlotKind::Item` (element fixe
    /// `media_item_id`), `ClockSlotKind::Pick` (titre tire dans `source`) ou null (rien).
    /// `label` : libelle des lignes que le cas produit (null : celui du creneau). « Sinon » n'a pas de drapeau : c'est le cas toujours
    /// vrai (127, 0, 1440), toujours le dernier ; le serveur l'ajoute (contenu : rien) s'il manque.
    pub struct ClockSlotBranchDto {
        pub days_mask: i32,
        pub from_minute: i32,
        pub to_minute: i32,
        pub kind: Option<ClockSlotKind>,
        pub media_item_id: Option<i64>,
        pub source: Option<PickSourceDto>,
        pub label: Option<String>,
    }
}

/// Jugement d'un creneau Condition pour une heure (`clock_conditions::resolve`) : `branch`, index du cas retenu dans
/// `ClockSlotDto::branches` (-1 : aucun cas ne correspond, donnee abimee) ; `offset_ms`, position jugee depuis le debut de
/// l'heure ; `local`, l'instant juge en heure locale de la station.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct JudgedCondition {
    pub branch: i32,
    pub offset_ms: i32,
    pub local: DateTime,
}

/// Regle unique des creneaux Condition (contrat 1.30, complement ADR-0011 du 2026-11-11), partagee par le serveur (generation,
/// validation) et le poste (editeur d'horloges, apercu) : quel instant est juge, quel cas gagne, ce qui est refuse, comment un cas se dit.
/// - **Instant juge** : la position prevue du creneau dans l'horloge, sans compter la duree des elements (`judged_offsets_ms`),
///   ajoutee au debut de l'heure en UTC puis convertie en heure locale de la station (`local_at`) : jamais « heure locale + position ».
/// - **Cas retenu** : le premier, dans l'ordre, dont les jours et la plage couvrent cet instant (`match_branch`) ; le dernier cas est
///   toujours « Sinon » (`is_always`).
pub mod clock_conditions {
    use crate::media::contract_version;
    use crate::scheduling::{ClockSlotBranchDto, ClockSlotDto, ClockSlotKind, JudgedCondition, LogListDto, PickSourceDto};
    use crate::text;
    use crate::time::{DateTime, TICKS_PER_MINUTE, TimeZone};

    /// Premier contrat mineur qui connait les creneaux Condition : en dessous, le poste ne propose pas la nature et le serveur refuse l'ecrasement.
    pub const FIRST_CONTRACT_MINOR: i32 = 30;
    /// Nombre maximal de cas d'un creneau, « Sinon » compris.
    pub const MAX_BRANCHES: i32 = 12;
    /// Tous les jours (bits 0 a 6).
    pub const ALL_DAYS: i32 = 127;
    /// Minutes d'une journee : la fin exclue d'une plage qui va jusqu'a minuit.
    pub const DAY_MINUTES: i32 = 1440;
    /// Longueur maximale du libelle d'un cas.
    pub const MAX_LABEL_LENGTH: i32 = 64;
    pub const HOUR_MS: i32 = 3_600_000;
    /// Poste 1.30 face a un serveur plus ancien : la nature est grisee, avec cette phrase.
    pub const TOO_OLD_SERVER: &str = "Ce serveur est trop ancien pour les créneaux « Condition » (contrat 1.30 requis) : mettez-le à jour.";
    /// Refus (409) de l'enregistrement d'une horloge qui contient un creneau Condition par un appelant qui annonce moins de 1.30.
    pub const TOO_OLD_POSTE: &str = "Cette horloge contient un créneau « Condition » que ce poste ne sait pas enregistrer (contrat 1.30 requis) : rien n'a été enregistré. Mettez ce poste à jour, ou modifiez l'horloge depuis un poste à jour.";
    /// Refus d'un creneau Condition hors de la liste principale : l'heure d'un ecran passe a la minute d'insertion de sa
    /// liste, pas a son debut, et la condition y serait jugee au mauvais moment. Le serveur le dit a l'enregistrement (400, `list_problem`)
    /// et a la generation (conflit en erreur, rien n'est joue pour ce creneau) ; le poste reprend la meme phrase.
    pub const MAIN_LIST_ONLY: &str = "Une condition se pose dans l'horloge de la liste principale, pas dans celle d'un écran : l'écran passe à sa minute d'insertion, et la condition y serait jugée au début de l'heure.";

    /// Une horloge de la liste `log_list_id` peut-elle porter ces creneaux ? `MAIN_LIST_ONLY` si elle contient une condition
    /// sans etre de la liste principale, null sinon.
    pub fn list_problem(log_list_id: i32, slots: &[ClockSlotDto]) -> Option<&'static str> {
        (log_list_id != LogListDto::MAIN_ID && has_condition(slots)).then_some(MAIN_LIST_ONLY)
    }

    /// Le cas « Sinon » : tous les jours, toute la journee, avec le contenu donne (rien par defaut).
    pub fn otherwise(
        kind: Option<ClockSlotKind>,
        media_item_id: Option<i64>,
        source: Option<PickSourceDto>,
        label: Option<String>,
    ) -> ClockSlotBranchDto {
        ClockSlotBranchDto {
            days_mask: ALL_DAYS,
            from_minute: 0,
            to_minute: DAY_MINUTES,
            kind,
            media_item_id,
            source,
            label,
        }
    }

    /// Cas toujours vrai (« Sinon ») : tous les jours, de 00:00 a minuit.
    pub fn is_always(branch: &ClockSlotBranchDto) -> bool {
        branch.days_mask == ALL_DAYS && branch.from_minute == 0 && branch.to_minute == DAY_MINUTES
    }

    /// L'horloge (ses creneaux) contient-elle au moins un creneau Condition ?
    pub fn has_condition(slots: &[ClockSlotDto]) -> bool {
        slots.iter().any(|s| s.kind == ClockSlotKind::Condition)
    }

    /// L'appelant qui annonce ce contrat (« 1.30 ») connait-il les creneaux Condition ? Absent ou illisible : non.
    pub fn understands(announced_contract: Option<&str>) -> bool {
        let number = |t: &str| {
            if t.bytes().all(|b| b.is_ascii_digit()) {
                t.parse::<i32>().ok()
            } else {
                None
            }
        };
        let mut parts = announced_contract.unwrap_or("").trim().split('.');
        let (Some(major), Some(minor)) = (parts.next().and_then(number), parts.next().and_then(number)) else {
            return false;
        };
        major > contract_version::MAJOR || (major == contract_version::MAJOR && minor >= FIRST_CONTRACT_MINOR)
    }

    // ------------------------------------------------------------------ instant juge

    // ------------------------------------------------------------------ instant juge
    /// Position jugee de chaque creneau de l'horloge (ms depuis le debut de l'heure), `slots` dans l'ordre de l'horloge : la position
    /// prevue par la structure, sans compter la duree des elements. Le dernier point de repere rencontre avant le creneau compte :
    /// son heure fixe ou souple (son OffsetMs) ; sinon celle du repere ou du creneau a heure dite qui le precede ; sinon la fin du remplissage
    /// qui le precede (son « jusqu'à », a defaut le prochain repere ou creneau a heure dite, a defaut `target_ms`, moins 1 ms : le
    /// creneau appartient encore a ce qui finit la) ; sinon 0, le top. Un creneau a heure dite reste un point de repere meme quand il ne place rien
    /// (ecran sans campagne, cas « rien »). `target_ms` : duree cible de la liste (l'heure ; la cible d'un ecran).
    pub fn judged_offsets_ms(slots: &[ClockSlotDto], target_ms: i32) -> Vec<i32> {
        let timed = |s: &ClockSlotDto| s.kind == ClockSlotKind::Marker || s.timing != 0;
        let mut anchor = 0;
        let mut judged = Vec::with_capacity(slots.len());
        for (i, s) in slots.iter().enumerate() {
            if timed(s) {
                anchor = s.offset_ms;
            }
            judged.push(anchor);
            if s.kind == ClockSlotKind::Fill {
                // Sans « jusqu'à » : le prochain repere ou creneau a heure fixe / souple.
                let next = slots[i + 1..].iter().find(|s| timed(s)).map(|s| s.offset_ms);
                anchor = s.fill_until_ms.unwrap_or_else(|| next.unwrap_or(target_ms).wrapping_sub(1).max(0));
            }
        }
        judged
    }

    /// Instant local de la station a `offset_ms` du debut de l'heure `hour_start_utc` : l'addition se fait en UTC, la
    /// conversion ensuite. Les nuits de changement d'heure ne demandent rien de plus : l'heure doublee est jugee deux fois sur la meme heure locale,
    /// l'heure absente n'est portee par aucun instant.
    pub fn local_at(hour_start_utc: DateTime, offset_ms: i32, time_zone: TimeZone) -> DateTime {
        hour_start_utc.add_ms(i64::from(offset_ms)).in_zone(time_zone)
    }

    // ------------------------------------------------------------------ cas retenu

    // ------------------------------------------------------------------ cas retenu
    /// Le cas couvre-t-il l'instant local `local` ? Jour coche et heure dans la plage, debut inclus, fin exclue. Une plage qui passe
    /// minuit (fin avant le debut) appartient au jour ou elle commence : jour coche et heure a partir du debut, ou veille cochee et heure avant la fin.
    /// Une plage vide (fin egale au debut) ne couvre rien.
    pub fn covers(branch: &ClockSlotBranchDto, local: DateTime) -> bool {
        if branch.from_minute == branch.to_minute {
            return false;
        }
        let at = local.time_of_day_ticks();
        let from = i64::from(branch.from_minute) * TICKS_PER_MINUTE;
        let to = i64::from(branch.to_minute) * TICKS_PER_MINUTE;
        let day = local.day_of_week();
        let today = branch.days_mask & (1 << day) != 0;
        if branch.from_minute < branch.to_minute {
            return today && at >= from && at < to;
        }
        let yesterday = branch.days_mask & (1 << ((day + 6) % 7)) != 0;
        (today && at >= from) || (yesterday && at < to)
    }

    /// Index du premier cas qui couvre l'instant local ; -1 si aucun (liste vide, ou sans « Sinon » : donnee abimee).
    pub fn match_branch(branches: Option<&[ClockSlotBranchDto]>, local: DateTime) -> i32 {
        branches
            .and_then(|b| b.iter().position(|b| covers(b, local)))
            .map_or(-1, |i| i as i32)
    }

    /// Juge tous les creneaux Condition de l'horloge pour l'heure `hour_start_utc` (UTC) dans le fuseau de la station : pour chacun, le
    /// cas retenu, la position jugee et l'instant local ; null pour les creneaux d'une autre nature. `slots` dans l'ordre de l'horloge.
    /// C'est ce que la generation fait avant de derouler l'heure, et ce que l'apercu du poste montre.
    pub fn resolve(slots: &[ClockSlotDto], hour_start_utc: DateTime, time_zone: TimeZone, target_ms: i32) -> Vec<Option<JudgedCondition>> {
        let judged = judged_offsets_ms(slots, target_ms);
        let judge = |(s, offset_ms): (&ClockSlotDto, i32)| {
            (s.kind == ClockSlotKind::Condition).then(|| {
                let local = local_at(hour_start_utc, offset_ms, time_zone);
                JudgedCondition {
                    branch: match_branch(s.branches.as_deref(), local),
                    offset_ms,
                    local,
                }
            })
        };
        slots.iter().zip(judged).map(judge).collect()
    }

    /// Le creneau tel que l'heure le deroule quand le cas `branch` est retenu : un creneau Element fixe ou Titre tire, meme place,
    /// meme heure fixe ou souple, libelle du cas (a defaut celui du creneau). Cas « rien », index hors liste ou autre nature : le creneau lui-meme.
    pub fn effective(slot: &ClockSlotDto, branch: i32) -> ClockSlotDto {
        let chosen = usize::try_from(branch).ok().and_then(|i| slot.branches.as_ref()?.get(i));
        let Some(b) = chosen.filter(|_| slot.kind == ClockSlotKind::Condition) else {
            return slot.clone();
        };
        let label = if text::is_blank(b.label.as_deref()) {
            slot.label.clone()
        } else {
            b.label.clone()
        };
        let (kind, media_item_id, source) = match (b.kind, &b.source) {
            (Some(ClockSlotKind::Item), _) => (ClockSlotKind::Item, b.media_item_id, PickSourceDto::default()),
            (Some(ClockSlotKind::Pick), Some(source)) => (ClockSlotKind::Pick, None, source.clone()),
            _ => return slot.clone(),
        };
        ClockSlotDto {
            kind,
            label,
            media_item_id,
            music_template_id: None,
            source,
            fill_until_ms: None,
            max_items: None,
            branches: None,
            ..slot.clone()
        }
    }

    /// Pour chaque cas du creneau `index`, le nombre d'heures de la semaine (sur 168 : jour × heure) ou il est retenu, la position
    /// du creneau jugee a chaque heure pleine. Zero : le cas n'est jamais atteint a cette position (heures prises par les cas au-dessus, ou plage qui
    /// ne contient jamais cette minute). Estimation d'editeur, sans date ni fuseau : la generation juge l'instant reel (`resolve`).
    pub fn hits(slots: &[ClockSlotDto], index: usize, target_ms: i32) -> Vec<i32> {
        let branches = slots[index].branches.as_deref().unwrap_or_default();
        let mut hits = vec![0; branches.len()];
        let offset = judged_offsets_ms(slots, target_ms)[index];
        let sunday = DateTime::local(2024, 1, 7, 0, 0, 0); // un dimanche
        for hour in 0..7 * 24 {
            let k = match_branch(Some(branches), sunday.add_ms(hour * i64::from(HOUR_MS) + i64::from(offset)));
            if let Some(n) = usize::try_from(k).ok().and_then(|k| hits.get_mut(k)) {
                *n += 1;
            }
        }
        hits
    }

    // ------------------------------------------------------------------ ecriture : forme enregistree, refus

    // ------------------------------------------------------------------ ecriture : forme enregistree, refus
    /// Les cas tels qu'ils s'enregistrent : une fin saisie « 00:00 » vaut minuit en fin de journee (1440) ; le contenu ne garde que ce que sa nature
    /// utilise ; un libelle vide est null ; le cas « Sinon » (contenu : rien) est ajoute en dernier s'il manque. Une liste vide reste vide : un creneau
    /// Condition sans aucun cas est refuse (`problem`), jamais complete (c'est ce qu'un poste de moins de 1.30 renverrait).
    pub fn normalize(branches: Option<&[ClockSlotBranchDto]>) -> Vec<ClockSlotBranchDto> {
        let mut list: Vec<ClockSlotBranchDto> = branches
            .unwrap_or_default()
            .iter()
            .map(|b| ClockSlotBranchDto {
                to_minute: if b.to_minute == 0 { DAY_MINUTES } else { b.to_minute },
                media_item_id: b.media_item_id.filter(|_| b.kind == Some(ClockSlotKind::Item)),
                source: b.source.clone().filter(|_| b.kind == Some(ClockSlotKind::Pick)),
                label: b.label.as_deref().map(str::trim).filter(|l| !l.is_empty()).map(str::to_owned),
                ..b.clone()
            })
            .collect();
        if list.last().is_some_and(|b| !is_always(b)) {
            list.push(otherwise(None, None, None, None));
        }
        list
    }

    /// Ce qui empeche d'enregistrer le creneau Condition, en une phrase pour l'operateur (« cas 2 : la fin doit différer du début »), ou null s'il
    /// est bon (ou d'une autre nature). Les cas sont lus sous leur forme enregistree (`normalize`). Le serveur en fait un refus (400), le
    /// poste le dit avant d'envoyer.
    pub fn problem(slot: &ClockSlotDto) -> Option<String> {
        if slot.kind != ClockSlotKind::Condition {
            return None;
        }
        let list = normalize(slot.branches.as_deref());
        if list.is_empty() {
            return Some(
            "aucun cas (un créneau « Condition » a au moins le cas « Sinon » ; un poste antérieur au contrat 1.30 ne sait pas enregistrer ce créneau : mettez-le à jour)".to_owned(),
        );
        }
        if list.len() > MAX_BRANCHES as usize {
            return Some(format!("{MAX_BRANCHES} cas au plus, « Sinon » compris ({} envoyés)", list.len()));
        }
        let last = list.len() - 1;
        list.iter().enumerate().find_map(|(i, b)| {
            let name = if i == last {
                "cas « Sinon »".to_owned()
            } else {
                format!("cas {}", i + 1)
            };
            branch_problem(b, i == last).map(|p| format!("{name} : {p}"))
        })
    }

    fn branch_problem(b: &ClockSlotBranchDto, last: bool) -> Option<String> {
        let fixed = |t: &str| Some(t.to_owned());
        if b.days_mask == 0 {
            return fixed("cochez au moins un jour");
        }
        if !(0..=ALL_DAYS).contains(&b.days_mask) {
            return Some(format!("jours invalides ({})", b.days_mask));
        }
        if !(0..DAY_MINUTES).contains(&b.from_minute) || !(1..=DAY_MINUTES).contains(&b.to_minute) {
            return fixed("les heures vont de 00:00 à minuit");
        }
        if b.from_minute == b.to_minute {
            return fixed("la fin doit différer du début");
        }
        if !last && is_always(b) {
            return fixed("un cas valable tous les jours, toute la journée, ne peut être que le dernier (« Sinon »)");
        }
        if b.label.as_deref().is_some_and(|l| text::len(l) > MAX_LABEL_LENGTH as usize) {
            return Some(format!("libellé de {MAX_LABEL_LENGTH} caractères au plus"));
        }
        match b.kind {
            None => None,
            Some(ClockSlotKind::Item) if b.media_item_id.is_none_or(|id| id <= 0) => fixed("choisissez un élément"),
            Some(ClockSlotKind::Pick) if is_empty(b.source.as_ref()) => fixed("choisissez une catégorie"),
            Some(ClockSlotKind::Item | ClockSlotKind::Pick) => None,
            Some(_) => fixed("contenu non pris en charge (élément fixe, titre tiré dans une catégorie, ou rien)"),
        }
    }

    /// Source absente ou sans aucun critere : un tirage y prendrait n'importe quoi dans la mediatheque.
    pub fn is_empty(s: Option<&PickSourceDto>) -> bool {
        s.is_none_or(|s| {
            s.category_id.is_none()
                && s.virtual_folder_id.is_none()
                && s.year_from.is_none()
                && s.year_to.is_none()
                && s.energy_min.is_none()
                && s.energy_max.is_none()
                && text::is_blank(s.genre.as_deref())
                && text::is_blank(s.mood.as_deref())
        })
    }

    // ------------------------------------------------------------------ en mots

    const DAY_NAMES: [&str; 7] = ["dim", "lun", "mar", "mer", "jeu", "ven", "sam"];
    const WEEK_ORDER: [usize; 7] = [1, 2, 3, 4, 5, 6, 0]; // la semaine commence le lundi

    /// « lun–ven », « sam, dim », « lun, mer, ven », « tous les jours » : trois jours qui se suivent ou plus font une plage.
    pub fn days(days_mask: i32) -> String {
        let mask = days_mask & ALL_DAYS;
        if mask == ALL_DAYS {
            return "tous les jours".to_owned();
        }
        if mask == 0 {
            return "aucun jour".to_owned();
        }
        let on = |i: usize| WEEK_ORDER.get(i).is_some_and(|d| mask & (1 << d) != 0);
        let name = |i: usize| DAY_NAMES[WEEK_ORDER[i]];
        let mut parts = Vec::new();
        let mut i = 0;
        while i < 7 {
            if !on(i) {
                i += 1;
                continue;
            }
            let mut j = i;
            while on(j + 1) {
                j += 1;
            }
            if j - i >= 2 {
                parts.push(format!("{}–{}", name(i), name(j)));
            } else {
                parts.extend((i..=j).map(|k| name(k).to_owned()));
            }
            i = j + 1;
        }
        parts.join(", ")
    }

    /// « 06:30 » ; minuit en fin de journee (1440) se dit « 00:00 », comme il se saisit.
    pub fn time(minute: i32) -> String {
        let m = minute.rem_euclid(DAY_MINUTES);
        format!("{:02}:{:02}", m / 60, m % 60)
    }

    /// « 06:30–09:15 », « 23:00–02:00 » (jusqu'au lendemain), « toute la journée ».
    pub fn hours(from_minute: i32, to_minute: i32) -> String {
        if from_minute == 0 && to_minute == DAY_MINUTES {
            "toute la journée".to_owned()
        } else {
            format!("{}–{}", time(from_minute), time(to_minute))
        }
    }

    /// « lun–ven 06:30–09:15 », « sam, dim toute la journée ».
    pub fn describe(days_mask: i32, from_minute: i32, to_minute: i32) -> String {
        format!("{} {}", days(days_mask), hours(from_minute, to_minute))
    }

    /// Quand le cas vaut : « lun–ven 06:30–09:15 » ; « sinon » pour le cas toujours vrai.
    pub fn describe_branch(branch: &ClockSlotBranchDto) -> String {
        if is_always(branch) {
            "sinon".to_owned()
        } else {
            describe(branch.days_mask, branch.from_minute, branch.to_minute)
        }
    }

    /// Position jugee en mots : « +30:00 », « +59:59 ».
    pub fn offset(offset_ms: i32) -> String {
        let seconds = offset_ms.max(0) / 1000;
        format!("+{:02}:{:02}", seconds / 60, seconds % 60)
    }
}

record! {
    pub struct ClockDto {
        pub id: i32,
        pub station_id: i32,
        pub code: String,
        pub name: String,
        pub color: Option<String>,
        pub notes: Option<String>,
        pub slots: Vec<ClockSlotDto>,
        pub log_list_id: i32,
    }
}

record! {
    /// Creneau d'une sequence musicale. Block : numero de bloc de l'heure (1, 2, 3…) que ce creneau alimente, comme les modeles musicaux de mAirList.
    pub struct MusicTemplateSlotDto {
        pub id: i32,
        pub position: i32,
        pub label: Option<String>,
        pub source: PickSourceDto,
        pub block: i32 = 1,
    }
}

record! {
    /// Une sequence musicale. DeleteBlockers (contrat 1.28) : ce qui empeche aujourd'hui de la supprimer (horloges qui la citent dans un creneau,
    /// cases de grille et exceptions de date qui l'affectent), dans les mots du refus de DELETE S/templates/{id} ; vide : elle peut partir ; null :
    /// serveur de moins de 1.28, qui ne sait pas supprimer une sequence par l'API. Ignore a l'ecriture (PUT S/templates).
    pub struct MusicTemplateDto {
        pub id: i32,
        pub station_id: i32,
        pub code: String,
        pub name: String,
        pub notes: Option<String>,
        pub slots: Vec<MusicTemplateSlotDto>,
        pub delete_blockers: Option<Vec<String>>,
    }
}

/// Regle et phrases communes de la suppression d'une sequence musicale (contrat 1.28 ; serveur, demonstration du poste, poste) :
/// une sequence part seulement quand plus rien ne la cite. Le serveur en tire le refus de DELETE S/templates/{id} et
/// `MusicTemplateDto::delete_blockers` ; la demonstration du poste repond avec les memes mots.
pub mod sequence_deletion {

    /// Premier contrat mineur qui connait DELETE S/templates/{id} et DeleteBlockers : en dessous, le poste grise le geste et n'appelle pas la route.
    pub const FIRST_CONTRACT_MINOR: i32 = 28;
    pub const TOO_OLD: &str = "Ce serveur est trop ancien pour supprimer une séquence (contrat 1.28 requis) : mettez-le à jour.";

    /// Ce qui empeche de supprimer la sequence `code`, dans l'ordre ou le refus le dit (la premiere raison est celle du refus) :
    /// les horloges qui la citent dans un creneau (`clock_codes`, deja triees), le nombre de cases de grille qui l'affectent
    /// (toutes listes et toutes rotations), le nombre d'exceptions de date. Vide : elle peut partir.
    pub fn blockers(code: &str, clock_codes: &[impl AsRef<str>], grid_cells: i32, date_exceptions: i32) -> Vec<String> {
        let mut reasons = Vec::new();
        if !clock_codes.is_empty() {
            let codes: Vec<&str> = clock_codes.iter().map(AsRef::as_ref).collect();
            reasons.push(format!(
                "La séquence {code} sert dans les horloges {} : changez ces créneaux d'abord.",
                codes.join(", ")
            ));
        }
        if grid_cells > 0 {
            reasons.push(format!(
                "La séquence {code} est affectée à {grid_cells} case(s) de grille : affectez-leur une autre séquence (ou aucune) d'abord."
            ));
        }
        if date_exceptions > 0 {
            reasons.push(format!(
                "La séquence {code} sert dans {date_exceptions} exception(s) de date : supprimez-les ou changez-les d'abord."
            ));
        }
        reasons
    }
}

record! {
    /// Case de la grille hebdomadaire. DayOfWeek : System.DayOfWeek (0 dimanche .. 6 samedi), heure locale de la station.
    /// MusicTemplateId : sequence musicale de la case (null = celle des creneaux de l'horloge, sinon aucune) ; l'horloge donne la structure, la sequence la couleur.
    pub struct GridAssignmentDto {
        pub day_of_week: i32,
        pub hour: i32,
        pub clock_id: i32,
        pub rotation: String = grid_rotation::DEFAULT.to_owned(),
        pub log_list_id: i32,
        pub music_template_id: Option<i32>,
    }
}

record! {
    /// Exception de date : une journee entiere (Hour null) ou une heure precise, en heure locale de la station.
    pub struct GridExceptionDto {
        pub id: i32,
        pub date: NaiveDate,
        pub hour: Option<i32>,
        pub clock_id: i32,
        pub note: Option<String>,
        pub log_list_id: i32,
        pub music_template_id: Option<i32>,
    }
}

record! {
    /// Regles de rotation d'une station (separations en minutes).
    pub struct RotationRulesDto {
        pub artist_separation_min: i32,
        pub title_separation_min: i32,
        pub album_separation_min: i32,
        pub no_consecutive_slow: bool,
        pub slow_energy_max: i32,
        pub random_window_percent: i32,
        pub hour_tolerance_sec: i32,
        pub track_separation_min: i32 = 180,
        /// Budget de penalite accepte sans assouplissement (0 = regles dures). ADR-0027.
        pub max_penalty: i32,
        pub track_penalty: i32 = 100,
        pub title_penalty: i32 = 80,
        pub artist_penalty: i32 = 50,
        pub album_penalty: i32 = 20,
        pub energy_penalty: i32 = 10,
    }
}

record! {
    /// Regle par categorie (surcharge des separations, plafond par heure).
    pub struct CategoryRuleDto {
        pub category_id: i32,
        pub title_separation_min: Option<i32>,
        pub artist_separation_min: Option<i32>,
        pub max_per_hour: Option<i32>,
        pub track_separation_min: Option<i32>,
        pub album_separation_min: Option<i32>,
        pub max_penalty: Option<i32>,
    }
    computed { is_empty: bool }
}

impl CategoryRuleDto {
    /// Aucune surcharge : la règle peut disparaître.
    pub fn is_empty(&self) -> bool {
        self.title_separation_min.is_none()
            && self.artist_separation_min.is_none()
            && self.max_per_hour.is_none()
            && self.track_separation_min.is_none()
            && self.album_separation_min.is_none()
            && self.max_penalty.is_none()
    }
}

record! {
    /// Ligne d'un log genere. State : 0 planifie, 1 charge dans la playlist. ScreenListId / ScreenName (contrat 1.5, ecrans dans l'heure) : la
    /// ligne appartient a l'ecran de cette liste, integre a cette place par un creneau Ecran (libelle de groupe « Écran pub H15 ») ; null sinon.
    /// Contrat 1.6 (complement ADR-0014 du 2026-10-01) : Overlay, voix posee pendant la ligne (n'entre pas dans AirLengthMs) ; Duck, baisse de
    /// ce qui joue sous la voix d'une ligne voice track.
    /// Contrat 1.13 (complement ADR-0014 du 2026-11-02) : VoiceSlotMs, la ligne est un emplacement voice track prevu par l'horloge (valeur = duree
    /// nominale) ; vide (« à enregistrer ») tant que MediaItemId est null (Kind Voicetrack, FilePath vide, duree nominale), rempli sinon (le voice
    /// track enregistre). Libelle de l'emplacement : SourceLabel. Null = ligne ordinaire (une voix libre posee avant / apres une ligne en est une).
    pub struct LogEntryDto {
        pub id: i64,
        pub hour_start_utc: DateTime,
        pub position: i32,
        pub media_item_id: Option<i64>,
        pub kind: ItemKind,
        pub title: String,
        pub artist: String,
        pub file_path: String,
        pub duration_ms: i32,
        pub cues: CuePointsDto,
        pub timing: i32,
        pub fixed_time_utc: Option<DateTime>,
        pub scheduled_at_utc: DateTime,
        pub air_length_ms: i32,
        pub source_label: Option<String>,
        pub note: Option<String>,
        pub state: i32,
        pub screen_list_id: Option<i32>,
        pub screen_name: Option<String>,
        pub overlay: Option<VoiceOverlayDto>,
        pub duck: Option<VoiceDuckDto>,
        pub voice_slot_ms: Option<i32>,
    }
    computed { is_voice_slot: bool, is_empty_voice_slot: bool }
}

impl LogEntryDto {
    /// Emplacement voice track prevu par l'horloge (vide ou rempli).
    pub fn is_voice_slot(&self) -> bool {
        self.voice_slot_ms.is_some()
    }

    /// Emplacement encore « à enregistrer » : jamais diffuse, retire au chargement de l'heure.
    pub fn is_empty_voice_slot(&self) -> bool {
        self.voice_slot_ms.is_some() && self.media_item_id.is_none()
    }
}

record! {
    /// Une heure de log : entete, lignes, conflits. State : 0 planifie, 1 charge dans la playlist, 2 (heure d'un ecran, contrat 1.5) integree a
    /// l'heure principale par un creneau Ecran : ses lignes y sont recopiees et son evenement InsertList ne l'insere pas une seconde fois.
    pub struct LogHourDto {
        pub station_id: i32,
        pub hour_start_utc: DateTime,
        pub clock_id: Option<i32>,
        pub clock_name: Option<String>,
        pub generated_at_utc: Option<DateTime>,
        pub planned_ms: i32,
        pub delta_ms: i32,
        pub state: i32,
        pub entries: Vec<LogEntryDto>,
        pub conflicts: Vec<ScheduleConflictDto>,
        pub log_list_id: i32,
        pub is_manually_edited: bool,
        pub music_template_name: Option<String>,
        /// Audit (ADR-0031) : version de l'heure, dernier editeur, poste et date.
        pub version: i32 = 1,
        pub edited_by: Option<String>,
        pub edited_from: Option<String>,
        pub edited_at_utc: Option<DateTime>,
        /// Liste principale : temps d'antenne reserve aux ecrans inseres dans l'heure, compris dans PlannedMs et DeltaMs (complement
        /// ADR-0011 du 2026-09-30) ; 0 pour un ecran ou avec un serveur plus ancien.
        pub screens_ms: i32,
        /// Heure libre (contrat 1.29, `free_hour_rules`) : elle passe en entier, rien n'y est coupe ni saute, meme au-dela
        /// de 60:00, et l'heure suivante reprend calee sur l'heure a sa fin. Liste principale seulement ; faux avec un serveur plus ancien.
        pub is_free: bool,
        /// Version du log que la playlist d'antenne joue (contrat 1.35, `loaded_hour_reload`) : celle de l'heure a son chargement, a
        /// « Régénérer la suite » et a « Recharger l'heure » ; null pour une heure non chargee (ou chargee avant ce suivi), et avec un serveur plus ancien.
        /// `Version > LoadedVersion` : le log a ete modifie depuis, la playlist passe telle qu'elle etait chargee (`loaded_hour_reload::changed_since_load`).
        pub loaded_version: Option<i32>,
    }
}

record! {
    /// Marquer ou demarquer une heure libre (PUT S/log/hours/{hour}/free, contrat 1.29).
    pub struct FreeHourRequest {
        pub is_free: bool,
    }
}

/// Heure libre (contrat 1.29, complement ADR-0011 du 2026-11-11) : une heure de la liste principale marquee par l'operateur passe
/// EN ENTIER (rien n'y est coupe ni saute, meme au-dela de 60:00) ; ses heures fixes et souples internes (lignes d'indice 1 et plus) sont retirees,
/// elle part a son top. L'heure suivante reprend CALEE SUR L'HEURE a l'instant ou l'heure libre finit : la ligne prevue a cet instant part a la
/// suite, sans attendre ; ce qui etait prevu avant (top compris) ne passe pas ; les heures fixes et souples plus loin restent. Regles et phrases
/// communes au serveur (chargeur d'antenne, conflits), au poste (bandeau de l'editeur) et a sa demonstration.
pub mod free_hour_rules {
    use chrono::TimeDelta;

    use crate::time::{DateTime, TICKS_PER_SECOND, span_ticks};

    /// Premier contrat mineur qui connait l'heure libre (PUT S/log/hours/{hour}/free, DELETE S/log/hours/{hour}/screens/{listId}) : en dessous, le poste masque les gestes.
    pub const FIRST_CONTRACT_MINOR: i32 = 29;
    /// Nom du geste et de l'etat dans l'interface.
    pub const LABEL: &str = "Heure libre";
    pub const TOO_OLD: &str =
        "ce serveur est trop ancien pour les heures libres et le retrait d'un écran d'une heure (contrat 1.29 requis) : mettez-le à jour.";
    pub const OVERRUN_ADVICE: &str = "Rien à faire : l'heure suivante reprendra à la fin réelle de l'heure libre, même si elle change (titre ajouté ou retiré, pause), sur ce qu'elle prévoit à cet instant ; ce qu'elle prévoyait avant, top compris, ne passera pas. Un événement à heure fixe ne la coupe pas non plus : un écran pub inséré à heure fixe passe après la ligne à l'antenne (retirez-le de l'heure s'il ne doit pas passer).";

    /// Nombre de lignes de l'heure qui suit l'heure libre qui ne passeront pas quand elle reprend a `resume_utc` : celles dont la
    /// suivante aurait deja du commencer (la derniere : dont la fin est passee), dans l'ordre de l'heure. `lines` : depart prevu et
    /// temps d'antenne de chaque ligne (duree du fichier quand le temps d'antenne est inconnu). La ligne d'indice rendu (s'il y en a une) est celle
    /// prevue a cet instant : elle part a la suite de l'heure libre. Meme regle que la reprise d'une heure entamee au demarrage du serveur.
    pub fn expired_count(lines: &[(DateTime, i32)], resume_utc: DateTime) -> usize {
        let end = |n: usize| {
            lines
                .get(n + 1)
                .map_or_else(|| lines[n].0.add_ms(i64::from(lines[n].1.max(0))), |next| next.0)
        };
        (0..lines.len()).take_while(|n| end(*n) <= resume_utc).count()
    }

    /// `lines` : départ prévu, temps d'antenne, `screen_list_id`.
    pub fn resume_index(lines: &[(DateTime, i32, Option<i32>)], resume_utc: DateTime) -> usize {
        let plain: Vec<(DateTime, i32)> = lines.iter().map(|l| (l.0, l.1)).collect();
        let mut n = expired_count(&plain, resume_utc);
        while n > 0 && n < lines.len() && lines[n].2.is_some() && lines[n - 1].2 == lines[n].2 {
            n -= 1;
        }
        n
    }

    /// Duree d'une heure libre en minutes et secondes (« 63:20 », « 58:05 »).
    pub fn length(duration: TimeDelta) -> String {
        let seconds = (span_ticks(duration) as f64 / TICKS_PER_SECOND as f64).max(0.0).round_ties_even() as i64;
        format!("{}:{:02}", seconds / 60, seconds % 60)
    }

    /// Information de duree d'une heure libre qui deborde (conflit HourOverrun, gravite Info) : `resume_local` en heure locale (« 21:03:20 »).
    pub fn overrun(length_of_hour: TimeDelta, resume_local: &str) -> String {
        format!(
            "Heure libre : elle dure {} et passera en entier. L'heure suivante reprendra à {resume_local}, sur ce qui est prévu à cet instant.",
            length(length_of_hour)
        )
    }

    /// Bandeau de l'editeur sur une heure libre : sa duree, et ce que fera l'heure suivante (`next_hour` : « 21 h »).
    /// `resume_local` : reprise (« 21:03:20 ») quand l'heure libre deborde, null sinon (l'heure suivante part a son heure) ;
    /// `resume_title` : la ligne prevue a cet instant (null : heure suivante pas encore generee, ou entierement couverte) ;
    /// `skipped` : les lignes de l'heure suivante qui ne passeront pas, dans l'ordre ; `next_lines` : son nombre de lignes ;
    /// `next_free` : l'heure suivante est libre elle aussi (elle part a la suite, en entier).
    pub fn banner(
        length_of_hour: TimeDelta,
        next_hour: &str,
        resume_local: Option<&str>,
        resume_title: Option<&str>,
        skipped: &[impl AsRef<str>],
        next_lines: i32,
        next_free: bool,
    ) -> String {
        const SHOWN: usize = 4;
        let head = format!("Heure libre : elle dure {} et passera en entier.", length(length_of_hour));
        let Some(resume_local) = resume_local else {
            return format!("{head} L'heure de {next_hour} partira à son heure.");
        };
        if next_free {
            return format!("{head} L'heure de {next_hour}, libre elle aussi, partira à la suite, à {resume_local}, en entier.");
        }
        if next_lines > 0 && skipped.len() >= next_lines as usize {
            let none = if next_lines == 1 {
                "sa ligne ne passera pas".to_owned()
            } else {
                format!("aucune de ses {next_lines} lignes ne passera")
            };
            return format!("{head} Elle couvre toute l'heure de {next_hour} : {none}.");
        }
        let on = resume_title.map_or(String::new(), |t| format!(" sur « {t} »"));
        let mut text = format!("{head} L'heure de {next_hour} reprendra à {resume_local}{on}");
        if !skipped.is_empty() {
            let mut names: Vec<String> = skipped.iter().take(SHOWN).map(|t| format!("« {} »", t.as_ref())).collect();
            names.extend(others(skipped.len(), SHOWN));
            text += &if skipped.len() == 1 {
                format!(" ; 1 ligne de {next_hour} ne passera pas ({})", names[0])
            } else {
                format!(" ; {} lignes de {next_hour} ne passeront pas ({})", skipped.len(), names.join(", "))
            };
        }
        text + "."
    }

    /// « 1 autre », « 3 autres » : ce qui dépasse une énumération.
    pub(super) fn others(count: usize, shown: usize) -> Option<String> {
        match count.saturating_sub(shown) {
            0 => None,
            1 => Some("1 autre".to_owned()),
            n => Some(format!("{n} autres")),
        }
    }
}

record! {
    /// Deplacer un ecran entier dans son heure (POST S/log/hours/{hour}/screens/{listId}/move, contrat 1.34) : `position` = indice
    /// voulu dans les lignes de l'heure sans celles de l'ecran ; `expected_version` = version de l'heure lue par le poste (409 si elle a change) ;
    /// `timing` = que faire de l'heure fixe de l'ecran si la ligne qui en herite couperait celle qui la precede (`ScreenMoveTiming`).
    pub struct ScreenMoveRequest {
        pub position: i32,
        pub expected_version: Option<i32>,
        pub timing: ScreenMoveTiming = ScreenMoveTiming::Ask,
    }
}

wire_enum! {
    /// Heure fixe d'un ecran deplace : elle reste au meme instant, la ligne qui prend la place en herite. Si ce repere
    /// couperait la ligne d'avant : `Ask` refuse (409, code `api_error_codes::SCREEN_MOVE_CUT`, rien n'est ecrit), `KeepFixed`
    /// garde l'heure fixe (la ligne d'avant est coupee), `MakeSoft` la rend souple (elle attend la fin de la ligne d'avant : pas de coupure).
    /// Sans coupure, les trois font la meme chose.
    pub enum ScreenMoveTiming {
        Ask = 0,
        KeepFixed = 1,
        MakeSoft = 2,
    }
}

record! {
    /// Apercu d'un deplacement d'ecran (POST S/log/hours/{hour}/screens/{listId}/move/preview, rien n'est ecrit) : `position` = place
    /// finale de l'ecran dans l'heure ; `fixed_time_utc` = son heure fixe (null sans heure fixe) ; `heir` = la ligne qui en
    /// heriterait (« Artiste - Titre », null si aucune : l'ecran la perd) ; `cut_title` / `cut_ms` = la ligne que le repere
    /// couperait et de combien (null / 0 : aucune coupure).
    pub struct ScreenMovePreviewDto {
        pub position: i32,
        pub fixed_time_utc: Option<DateTime>,
        pub heir: Option<String>,
        pub cut_title: Option<String>,
        pub cut_ms: i32,
    }
}

/// Ecrans dans une heure du LOG (contrat 1.34, complement ADR-0026 du 2026-11-17) : retirer un spot de l'ecran depuis l'heure
/// (DELETE S/log/hours/{hour}/screens/{listId}/entries/{entryId}) et deplacer l'ecran entier (POST S/log/hours/{hour}/screens/{listId}/move).
pub mod screen_in_hour_rules {

    /// Premier contrat mineur qui connait les deux routes : en dessous, le poste grise les gestes avec `TOO_OLD`.
    pub const FIRST_CONTRACT_MINOR: i32 = 34;
    pub const TOO_OLD: &str = "Ce serveur ne sait pas retirer un spot d'un écran ni déplacer un écran entier depuis l'heure (contrat 1.34 requis) : mettez-le à jour.";
    /// Phrase commune : un ecran est un bloc, rien ne se glisse au milieu (meme regle que l'edition en direct de la playlist).
    pub const NOT_CUT: &str = "un écran ne se coupe pas";
}

/// Bloc d'un ecran dans les lignes d'une heure (complement ADR-0026 du 2026-11-17) : les lignes consecutives du meme ecran (`ScreenListId`),
/// habillage d'entree et de sortie compris. Regle partagee par le serveur (insertion, deplacement) et le poste (glisser-deposer, Monter / Descendre),
/// generique sur le type de ligne : `screen` rend l'ecran d'une ligne, null hors ecran.
pub mod screen_blocks {

    /// Bornes [Start, End[ du bloc qui contient la ligne `index` ; une ligne hors ecran est son propre bloc.
    pub fn range<T>(list: &[T], index: usize, screen: impl Fn(&T) -> Option<i32>) -> (usize, usize) {
        let Some(id) = list.get(index).and_then(&screen) else {
            return (index, index + 1);
        };
        let same = |l: &&T| screen(l) == Some(id);
        let before = list[..index].iter().rev().take_while(same).count();
        let after = list[index + 1..].iter().take_while(same).count();
        (index - before, index + 1 + after)
    }

    /// Indice d'insertion dans `list` ramene au bord d'un ecran quand il tombe au milieu de ses lignes : son debut si
    /// `before`, sa fin sinon. Hors d'un ecran (ou a son bord), l'indice ne bouge pas (borne a [0, Count]).
    pub fn snap<T>(list: &[T], position: usize, screen: impl Fn(&T) -> Option<i32>, before: bool) -> usize {
        let position = position.min(list.len());
        if position == 0 || position == list.len() {
            return position;
        }
        let id = screen(&list[position - 1]);
        if id.is_none() || screen(&list[position]) != id {
            return position;
        }
        let (start, end) = range(list, position, screen);
        if before { start } else { end }
    }

    /// Indices des lignes de l'ecran `list_id`, dans l'ordre.
    pub fn lines<T>(list: &[T], list_id: i32, screen: impl Fn(&T) -> Option<i32>) -> Vec<usize> {
        list.iter()
            .enumerate()
            .filter(|(_, l)| screen(l) == Some(list_id))
            .map(|(i, _)| i)
            .collect()
    }

    /// Vrai si les lignes de l'ecran sont d'un seul tenant (au moins une).
    pub fn is_contiguous<T>(list: &[T], list_id: i32, screen: impl Fn(&T) -> Option<i32>) -> bool {
        let at = lines(list, list_id, screen);
        at.first().zip(at.last()).is_some_and(|(first, last)| last - first + 1 == at.len())
    }
}

/// Heure libre, suite (contrat 1.31, complement ADR-0011 du 2026-11-17) : une heure deja chargee dans la playlist d'antenne se marque (ou se
/// demarque) tant qu'elle n'a pas commence. Le serveur applique la regle a ses lignes en attente (heures fixes et souples internes retirees, son top garde), sans
/// toucher a ce qui joue ni a ce qui part dans moins de `IMMINENT_GUARD`, et refuse avec la raison sinon. Meme route que l'heure planifiee
/// (PUT S/log/hours/{hour}/free).
pub mod free_hour_on_air_rules {
    use chrono::TimeDelta;

    use crate::scheduling::loaded_hour_regeneration;
    use crate::time::DateTime;

    /// Premier contrat mineur qui marque une heure deja chargee : en dessous, le poste grise le geste sur une heure chargee, comme avant.
    pub const FIRST_CONTRACT_MINOR: i32 = 31;
    pub const TOO_OLD: &str = "ce serveur est trop ancien pour passer en heure libre une heure déjà chargée dans la playlist d'antenne (contrat 1.31 requis) : mettez-le à jour.";

    pub const IMMINENT_GUARD: TimeDelta = loaded_hour_regeneration::IMMINENT_GUARD;

    /// Une heure dont la premiere ligne part dans moins de ce delai a commence pour le marquage (meme garde que les gestes du direct).
    pub fn before_its_start(hour_start_utc: DateTime, now_utc: DateTime) -> bool {
        hour_start_utc - now_utc >= IMMINENT_GUARD
    }
}

record! {
    /// Rapport d'une generation : ce qui a ete produit et tous les conflits, jamais masques. Generation de toutes les listes (ecrans puis
    /// principale, complement ADR-0020 du 2026-09-30) : les compteurs sont les totaux et Lists detaille chaque liste.
    pub struct GenerationReportDto {
        pub station_id: i32,
        pub from_utc: DateTime,
        pub to_utc: DateTime,
        pub hours_generated: i32,
        pub hours_skipped: i32,
        pub entries: i32,
        pub conflicts: Vec<ScheduleConflictDto>,
        pub elapsed_seconds: f64,
        pub lists: Option<Vec<GenerationListReportDto>>,
    }
    computed { errors: i32, warnings: i32 }
}

impl GenerationReportDto {
    pub fn errors(&self) -> i32 {
        count(&self.conflicts, ConflictSeverity::Error)
    }

    pub fn warnings(&self) -> i32 {
        count(&self.conflicts, ConflictSeverity::Warning)
    }
}

/// Rotation d'une case de grille : « default » vaut toutes les semaines ; « w2of3 » = 2e semaine d'un cycle de 3 ;
/// « month-first » / « month-last » = premier / dernier jour de ce nom dans le mois (1er lundi, dernier vendredi).
/// Le cycle de semaines est compte depuis le lundi 1er janvier 2024 (semaine ISO 1) : aucune rupture au changement d'annee.
pub mod grid_rotation {
    use std::sync::LazyLock;

    use chrono::{Datelike, NaiveDate};

    use crate::text;

    pub const DEFAULT: &str = "default";
    pub const MONTH_FIRST: &str = "month-first";
    pub const MONTH_LAST: &str = "month-last";

    const EPOCH: NaiveDate = NaiveDate::from_ymd_opt(2024, 1, 1).unwrap(); // lundi

    /// Toutes les rotations proposees, la plus generale d'abord.
    pub fn all() -> &'static [String] {
        static ALL: LazyLock<Vec<String>> = LazyLock::new(|| {
            let mut list = vec![DEFAULT.to_owned()];
            list.extend((2..=4).flat_map(|n| (1..=n).map(move |k| format!("w{k}of{n}"))));
            list.extend([MONTH_FIRST.to_owned(), MONTH_LAST.to_owned()]);
            list
        });
        &ALL
    }

    pub fn is_valid(key: Option<&str>) -> bool {
        key.is_some_and(|k| all().iter().any(|a| a.eq_ignore_ascii_case(k)))
    }

    /// Numero de semaine dans le cycle (1..n) pour la date, ou null si la cle n'est pas une rotation de semaines.
    pub fn week_cycle(key: &str) -> Option<(i32, i32)> {
        let rest = key.strip_prefix('w').filter(|_| text::len(key) >= 5)?;
        let of = rest
            .as_bytes()
            .windows(2)
            .position(|w| w.eq_ignore_ascii_case(b"of"))
            .filter(|at| *at >= 1)?;
        let (k, n) = (text::parse_int(&rest[..of])?, text::parse_int(&rest[of + 2..])?);
        (n >= 2 && k >= 1 && k <= n).then_some((k, n))
    }

    /// La case s'applique-t-elle a cette date locale ?
    pub fn matches(key: &str, date: NaiveDate) -> bool {
        if key.eq_ignore_ascii_case(DEFAULT) {
            return true;
        }
        if key.eq_ignore_ascii_case(MONTH_FIRST) {
            return date.day() <= 7;
        }
        if key.eq_ignore_ascii_case(MONTH_LAST) {
            return date.day() + 7 > u32::from(date.num_days_in_month());
        }
        week_cycle(key).is_some_and(|(week, of)| week_index(date) % of + 1 == week)
    }

    /// Semaines ecoulees depuis le lundi 1er janvier 2024 (les semaines commencent le lundi).
    pub fn week_index(date: NaiveDate) -> i32 {
        ((date - EPOCH).num_days().max(0) / 7) as i32
    }

    /// Priorite de resolution : une rotation mensuelle bat une rotation de semaines, qui bat la valeur par defaut.
    pub fn specificity(key: &str) -> i32 {
        if key.eq_ignore_ascii_case(DEFAULT) {
            0
        } else if week_cycle(key).is_some() {
            1
        } else {
            2
        }
    }

    /// Rotation en mots : « Toutes les semaines », « Semaine 2 sur 3 »… ; une clé inconnue reste telle quelle.
    pub fn label(key: &str) -> String {
        if key.eq_ignore_ascii_case(DEFAULT) {
            "Toutes les semaines".to_owned()
        } else if key.eq_ignore_ascii_case(MONTH_FIRST) {
            "1er du mois".to_owned()
        } else if key.eq_ignore_ascii_case(MONTH_LAST) {
            "Dernier du mois".to_owned()
        } else if let Some((week, of)) = week_cycle(key) {
            format!("Semaine {week} sur {of}")
        } else {
            key.to_owned()
        }
    }
}

record! {
    /// Liste de log separee : la liste principale a l'identifiant 0 et n'est pas stockee ; les autres (ecrans pub…) sont des lignes.
    pub struct LogListDto {
        pub id: i32,
        pub station_id: i32,
        pub code: String,
        pub name: String,
        pub insert_offset_min: Option<i32>,
        pub sort_order: i32,
        pub target_ms: Option<i32>,
    }
    computed { is_main: bool }
}

impl LogListDto {
    pub const MAIN_ID: i32 = 0;

    /// La liste principale d'une station.
    pub fn main(station_id: i32) -> Self {
        Self {
            id: Self::MAIN_ID,
            station_id,
            code: "MAIN".to_owned(),
            name: "Liste principale".to_owned(),
            insert_offset_min: None,
            sort_order: -1,
            target_ms: None,
        }
    }

    pub fn is_main(&self) -> bool {
        self.id == Self::MAIN_ID
    }
}

record! {
    /// Une heure de l'apercu de generation : ce qui existe et ce que la grille donnerait.
    pub struct GenerationPreviewHourDto {
        pub hour_start_utc: DateTime,
        pub clock_id: Option<i32>,
        pub clock_name: Option<String>,
        pub exists: bool,
        pub state: i32,
        pub is_manually_edited: bool,
        pub exception_note: Option<String>,
        pub music_template_id: Option<i32>,
        pub music_template_name: Option<String>,
    }
}

record! {
    pub struct GenerationPreviewDto {
        pub station_id: i32,
        pub log_list_id: i32,
        pub from_utc: DateTime,
        pub to_utc: DateTime,
        pub hours: Vec<GenerationPreviewHourDto>,
    }
}

record! {
    /// Une liste dans le rapport d'une generation de toutes les listes : heures generees, ignorees, elements.
    pub struct GenerationListReportDto {
        pub log_list_id: i32,
        pub code: String,
        pub name: String,
        pub hours_generated: i32,
        pub hours_skipped: i32,
        pub entries: i32,
    }
}

// ------------------------------------------------------------------ regenerer la suite d'une heure chargee (contrat 1.26)

record! {
    /// « Régénérer la suite » d'une heure deja chargee dans la playlist d'antenne (contrat 1.26, complement ADR-0011 du 2026-11-08). Confirmed faux :
    /// apercu, rien n'est ecrit ni retire ; vrai : la suite de l'heure est tiree a nouveau et remplace, dans la playlist, les lignes a venir de l'heure
    /// venues du log que personne n'a retouchees, jusqu'a la premiere ligne gardee. PreviewToken : celui de l'apercu confirme ; la playlist a change
    /// depuis (autre suite, ligne partie, retouche) : refus, rien ne bouge. Absent : pas de comparaison (appel direct a l'API).
    pub struct LoadedHourRegenerationRequest {
        pub confirmed: bool,
        pub preview_token: Option<String>,
    }
}

record! {
    /// Une ligne de l'apercu ou du resultat : ligne de playlist (null si elle n'y est pas), nature, titre, artiste, depart prevu, temps d'antenne et,
    /// pour une ligne gardee, pourquoi (`loaded_hour_regeneration`).
    pub struct LoadedHourLineDto {
        pub playlist_entry_id: Option<i64>,
        pub kind: ItemKind,
        pub title: String,
        pub artist: String,
        pub start_utc: Option<DateTime>,
        pub air_length_ms: i32,
        pub reason: Option<String>,
    }
}

record! {
    /// Apercu ou resultat de « Régénérer la suite » (contrat 1.26). `refusal` : pourquoi rien ne peut se faire (rien n'a bouge).
    /// Sinon `from_utc` est l'instant ou la suite regeneree commence (fin de ce qui joue et de ce qui est garde devant),
    /// `until_utc` celui ou elle s'arrete, au depart de la premiere ligne gardee qui suit (null : jusqu'a la fin de l'heure),
    /// `untouched` le nombre de lignes de l'heure qui suivent cet arret et ne changent pas, `replaced` les lignes a
    /// venir remplacees (ou qui le seront), `kept` les lignes a venir de l'heure gardees avec leur raison, `done` le
    /// nombre de lignes de l'heure deja passees ou a l'antenne (jamais touchees), `added` les lignes tirees (resultat seulement).
    /// Horloge et sequence : celles que la grille donne maintenant a l'heure. ConfirmQuestion / ConfirmDetail : les phrases de la confirmation, ecrites
    /// par le serveur dans l'apercu ; `preview_token` : a renvoyer avec la confirmation.
    pub struct LoadedHourRegenerationDto {
        pub hour_start_utc: DateTime,
        pub applied: bool,
        pub refusal: Option<String>,
        pub from_utc: Option<DateTime>,
        pub clock_name: Option<String>,
        pub sequence_name: Option<String>,
        pub done: i32,
        pub replaced: Vec<LoadedHourLineDto>,
        pub kept: Vec<LoadedHourLineDto>,
        pub added: Vec<LoadedHourLineDto>,
        pub conflicts: Vec<ScheduleConflictDto>,
        pub message: Option<String>,
        pub confirm_question: Option<String>,
        pub confirm_detail: Option<String>,
        pub until_utc: Option<DateTime>,
        pub untouched: i32,
        pub preview_token: Option<String>,
    }
    computed { errors: i32, warnings: i32 }
}

impl LoadedHourRegenerationDto {
    pub fn errors(&self) -> i32 {
        count(&self.conflicts, ConflictSeverity::Error)
    }

    pub fn warnings(&self) -> i32 {
        count(&self.conflicts, ConflictSeverity::Warning)
    }

    /// Refus sans rien d'autre (heure inconnue, pas chargee, studio local…).
    pub fn refused(hour_start_utc: DateTime, refusal: &str) -> Self {
        Self {
            hour_start_utc,
            refusal: Some(refusal.to_owned()),
            ..Default::default()
        }
    }
}

/// Regles et phrases communes de « Régénérer la suite » (serveur, demonstration du poste, poste).
pub mod loaded_hour_regeneration {
    use chrono::TimeDelta;

    use crate::media::media_delete_rules;
    use crate::permissions::perm;
    use crate::scheduling::{LoadedHourLineDto, free_hour_rules};

    /// Premier contrat mineur qui connait POST S/log/hours/{hour}/regenerate-loaded : en dessous, le poste grise le geste.
    pub const FIRST_CONTRACT_MINOR: i32 = 26;
    /// Droits du geste : generer (la suite est un tirage) et charger les heures (elle entre dans la playlist d'antenne).
    pub const PERMISSIONS: &[&str] = &[perm::PROGRAMMATION_GENERER, perm::ANTENNE_HEURES];
    pub const TOO_OLD: &str = "ce serveur est trop ancien pour régénérer une heure chargée (contrat 1.26 requis) : mettez-le à jour.";
    pub const PREVIEW_CHANGED: &str =
        "la playlist a changé depuis l'aperçu (une ligne est partie, a été retouchée ou ajoutée) : rien n'a été remplacé, relisez l'aperçu";
    // Raisons d'une ligne a venir gardee telle quelle.
    pub const KEPT_MANUAL: &str = "ajouté à la main";
    pub const KEPT_MOVED: &str = "déplacé à la main";
    pub const KEPT_CUES: &str = "marqueurs retouchés à la main";
    pub const KEPT_VOICE: &str = "voix enregistrée";
    pub const KEPT_NEXT_TO_VOICE: &str = "enchaîné avec une voix enregistrée";
    pub const KEPT_IMMINENT: &str = "part dans quelques secondes";
    pub const KEPT_PRELOADED: &str = "déjà préchargé à l'antenne";
    pub const KEPT_SCREEN_STARTED: &str = "écran pub déjà commencé";
    pub const KEPT_SCREEN_SPLIT: &str = "écran pub à cheval sur une ligne gardée";
    pub const KEPT_SCREEN_INSERTED: &str = "écran pub inséré par son événement";
    pub const KEPT_UNKNOWN: &str = "inconnu du log de l'heure";
    pub const KEPT_FILLER: &str = "bouche-trou de l'automation";
    pub const KEPT_AFTER_STOP: &str = "après une ligne gardée";
    pub const KEPT_ANNOUNCED: &str = "annoncé par les extraits à venir";
    pub const KEPT_AFTER_PASSED: &str = "après une ligne déjà passée au milieu de l'heure";
    pub const KEPT_OTHER: &str = "hors de cette heure";

    pub const IMMINENT_GUARD: TimeDelta = TimeDelta::seconds(20);

    /// Une ligne qui doit partir dans moins de ce delai n'est jamais remplacee (son enchainement va s'armer).
    pub fn question(hour_label: &str) -> String {
        format!("Régénérer la suite de l'heure {hour_label} ?")
    }

    /// Ce que l'operateur doit savoir avant de confirmer : a partir de quand, combien de lignes tirees a nouveau et avec quoi, ou la suite s'arrete
    /// (`until_local`, avant la ligne gardee `stop`, les `untouched` lignes suivantes ne changent pas),
    /// ce qui ne bouge pas (ce qui joue, le deja passe, les lignes gardees et pourquoi, les heures suivantes). Heures locales de la station (« 14:23:40 »).
    #[allow(clippy::too_many_arguments)]
    pub fn detail(
        from_local: &str,
        replaced: i32,
        clock_name: Option<&str>,
        done: i32,
        kept: &[LoadedHourLineDto],
        until_local: Option<&str>,
        stop: Option<&LoadedHourLineDto>,
        untouched: i32,
    ) -> String {
        const SHOWN: usize = 4;
        let named = |k: &LoadedHourLineDto| {
            let label = media_delete_rules::label(Some(&k.artist), Some(&k.title));
            format!("« {label} » ({})", k.reason.as_deref().unwrap_or(KEPT_OTHER))
        };
        let what = if replaced == 1 {
            "l'élément à venir de l'heure est tiré à nouveau".to_owned()
        } else {
            format!("les {replaced} éléments à venir de l'heure sont tirés à nouveau")
        };
        let clock = match clock_name.map(str::trim) {
            Some(name) if !name.is_empty() => format!("avec l'horloge « {name} »"),
            _ => "avec la grille".to_owned(),
        };
        let mut parts = vec![format!(
            "À partir de {from_local}, {what} {clock} et les règles actuelles, puis remplacés dans la playlist d'antenne."
        )];
        if let (Some(until), Some(stop)) = (until_local, stop) {
            let after = match untouched {
                0 => String::new(),
                1 => " : l'élément de l'heure qui suit ne change pas".to_owned(),
                n => format!(" : les {n} éléments de l'heure qui suivent ne changent pas"),
            };
            parts.push(format!("La suite s'arrête à {until}, avant {}{after}.", named(stop)));
        }
        let past = match done {
            0 => String::new(),
            1 => " ; l'élément déjà passé de l'heure non plus".to_owned(),
            n => format!(" ; les {n} éléments déjà passés de l'heure non plus"),
        };
        parts.push(format!("Ce qui est à l'antenne va au bout et n'est pas touché{past}."));
        let others: Vec<&LoadedHourLineDto> = kept
            .iter()
            .filter(|k| k.reason.as_deref() != Some(KEPT_AFTER_STOP) && stop.is_none_or(|s| k.playlist_entry_id != s.playlist_entry_id))
            .collect();
        if !others.is_empty() {
            let mut list: Vec<String> = others.iter().take(SHOWN).map(|k| named(k)).collect();
            list.extend(free_hour_rules::others(others.len(), SHOWN));
            parts.push(format!("Restent aussi en place : {}.", list.join(", ")));
        }
        parts.push("Les heures suivantes ne bougent pas.".to_owned());
        parts.join(" ")
    }
}

// ------------------------------------------------------------------ log modifiable apres chargement et « Recharger l'heure » (contrat 1.35)

record! {
    /// « Recharger l'heure » (POST S/log/hours/{hour}/reload, contrat 1.35, complement ADR-0011 du 2026-11-17) : la playlist d'antenne d'une heure chargee
    /// est rapprochee de son log modifie depuis le chargement. Confirmed faux : apercu, rien n'est ecrit ni retire (avec un PreviewToken) ; vrai : le
    /// rapprochement est fait, a condition que l'apercu confirme (PreviewToken) decrive encore les memes changements. KeepManual : les lignes ajoutees a la
    /// main dans la playlist restent (vrai par defaut ; faux les retire avec le reste).
    pub struct LoadedHourReloadRequest {
        pub confirmed: bool,
        pub preview_token: Option<String>,
        pub keep_manual: bool = true,
    }
}

record! {
    /// Apercu ou resultat de « Recharger l'heure » (contrat 1.35). `refusal` : pourquoi rien ne peut se faire (rien n'a bouge). Sinon :
    /// `added` les lignes du log qui entrent dans la playlist, `removed` les lignes de playlist qui en sortent (ligne retiree
    /// ou remplacee dans le log, ajout a la main sans KeepManual), `moved` celles qui changent de place, `retimed` celles dont
    /// l'heure imposee change, `kept` les lignes ajoutees a la main gardees (avec leur raison), `too_late` les lignes ajoutees
    /// au log apres leur place (elles ne passent pas, le log le note), `frozen` le nombre de lignes de l'heure qui ne bougent pas (deja
    /// passees, a l'antenne, prechargees ou sur le point de partir), `from_utc` le depart prevu de la premiere ligne qui peut changer.
    /// `warnings` : ce que l'operateur doit savoir (voix calee sur une voisine qui change). ConfirmQuestion / ConfirmDetail : les phrases de la
    /// confirmation, ecrites par le serveur dans l'apercu ; `preview_token` : a renvoyer avec la confirmation.
    pub struct LoadedHourReloadDto {
        pub hour_start_utc: DateTime,
        pub applied: bool,
        pub refusal: Option<String>,
        pub from_utc: Option<DateTime>,
        pub frozen: i32,
        pub added: Vec<LoadedHourLineDto>,
        pub removed: Vec<LoadedHourLineDto>,
        pub moved: Vec<LoadedHourLineDto>,
        pub retimed: Vec<LoadedHourLineDto>,
        pub kept: Vec<LoadedHourLineDto>,
        pub too_late: Vec<LoadedHourLineDto>,
        pub warnings: Vec<String>,
        pub message: Option<String>,
        pub confirm_question: Option<String>,
        pub confirm_detail: Option<String>,
        pub preview_token: Option<String>,
    }
    computed { removes_spot: bool, changes_playlist: bool }
}

impl LoadedHourReloadDto {
    /// Un spot sort de la playlist : la confirmation est destructive et le nomme.
    pub fn removes_spot(&self) -> bool {
        self.removed.iter().any(|r| r.kind == ItemKind::Ad)
    }

    /// Le rechargement change la playlist d'antenne (sinon il ne fait que mettre le log a jour : lignes trop tardives, suivi).
    pub fn changes_playlist(&self) -> bool {
        [&self.added, &self.removed, &self.moved, &self.retimed]
            .iter()
            .any(|l| !l.is_empty())
    }

    /// Refus sans rien d'autre (heure inconnue, pas chargee, studio local…).
    pub fn refused(hour_start_utc: DateTime, refusal: &str) -> Self {
        Self {
            hour_start_utc,
            refusal: Some(refusal.to_owned()),
            ..Default::default()
        }
    }
}

/// Log modifiable sur une heure deja chargee et « Recharger l'heure » (contrat 1.35, complement ADR-0011 du 2026-11-17) : regles et phrases
/// communes au serveur et au poste. Le log d'une heure chargee de la liste principale se modifie comme celui d'une heure planifiee (remplacer, retirer,
/// deplacer, inserer) ; la playlist d'antenne ne change pas tant que l'operateur ne recharge pas l'heure : rien ne bouge a l'antenne sans son geste.
pub mod loaded_hour_reload {
    use crate::media::{ItemKind, media_delete_rules};
    use crate::permissions::perm;
    use crate::scheduling::{LoadedHourLineDto, LogHourDto, LogListDto, free_hour_rules};

    /// Premier contrat mineur qui connait le log modifiable d'une heure chargee et POST S/log/hours/{hour}/reload : en dessous, le log d'une heure chargee reste en lecture seule.
    pub const FIRST_CONTRACT_MINOR: i32 = 35;
    /// Droit du geste : la playlist d'antenne change, comme « Charger une heure ».
    pub const PERMISSIONS: &[&str] = &[perm::ANTENNE_HEURES];
    /// Libelles de l'interface.
    pub const LABEL: &str = "Recharger l'heure";
    pub const CHANGED_CHIP: &str = "LOG MODIFIÉ";
    pub const TOO_OLD: &str = "ce serveur est trop ancien pour modifier le log d'une heure déjà chargée et la recharger (contrat 1.35 requis) : mettez-le à jour.";
    pub const PREVIEW_CHANGED: &str = "la playlist ou le log ont changé depuis l'aperçu (une ligne est partie, a été retouchée, ajoutée ou retirée) : rien n'a été rechargé, relisez l'aperçu";
    /// Note d'une ligne ajoutee au log apres sa place : elle ne passe pas.
    /// Refus de « Régénérer la suite » sur une heure dont le LOG a ete modifie depuis son chargement.
    pub const REGENERATE_AFTER_EDIT: &str = "le LOG de cette heure a été modifié depuis son chargement : rechargez d'abord l'heure (« Recharger l'heure »), ou annulez vos retouches. Rien n'a été régénéré";
    pub const TOO_LATE_NOTE: &str = "non diffusé : ajouté au LOG après son passage";
    /// Note d'une ligne ajoutee au log dont l'element n'est plus jouable (supprime de la mediatheque, fichier manquant, hors diffusion) : elle n'entre pas.
    pub const MISSING_NOTE: &str = "non diffusé : élément absent de la médiathèque";
    /// Raison d'une ligne de `LoadedHourReloadDto::too_late` dont l'element n'est plus jouable.
    pub const MISSING_REASON: &str = "élément absent de la médiathèque";
    /// Note d'information ecrite a chaque modification du log d'une heure chargee.
    pub const EDITED_WHILE_LOADED: &str = "Heure déjà chargée : la playlist d'antenne passe telle qu'elle était chargée. « Recharger l'heure » y applique les modifications du LOG.";
    // Raisons d'une ligne gardee.
    pub const KEPT_MANUAL: &str = "ajouté à la main dans la playlist";
    pub const KEPT_FILLER: &str = "bouche-trou de l'automation";
    pub const KEPT_UNKNOWN: &str = "inconnu du LOG de l'heure";
    pub const KEPT_OTHER: &str = "hors de cette heure";

    /// Le log de l'heure a ete modifie depuis son chargement : la playlist ne le suit pas encore.
    pub fn changed_since_load(hour: &LogHourDto) -> bool {
        hour.state == 1 && hour.log_list_id == LogListDto::MAIN_ID && hour.loaded_version.is_some_and(|loaded| hour.version > loaded)
    }

    /// « Recharger l'heure 14:00 ? ».
    pub fn question(hour_label: &str) -> String {
        format!("Recharger l'heure {hour_label} ?")
    }

    /// Ce que l'operateur doit savoir avant de confirmer : a partir de quand la playlist change, ce qui entre, sort (spots nommes), change de place ou
    /// d'heure imposee, ce qui ne passera pas, ce qui reste, et ce qui ne bouge jamais. Heures locales de la station (« 14:23:40 »).
    #[allow(clippy::too_many_arguments)]
    pub fn detail(
        from_local: Option<&str>,
        frozen: i32,
        added: &[LoadedHourLineDto],
        removed: &[LoadedHourLineDto],
        moved: &[LoadedHourLineDto],
        retimed: &[LoadedHourLineDto],
        kept: &[LoadedHourLineDto],
        too_late: &[LoadedHourLineDto],
    ) -> String {
        fn names<'a>(lines: impl IntoIterator<Item = &'a LoadedHourLineDto>) -> String {
            const SHOWN: usize = 4;
            let lines: Vec<&LoadedHourLineDto> = lines.into_iter().collect();
            let name = |l: &&LoadedHourLineDto| {
                let spot = if l.kind == ItemKind::Ad { "spot " } else { "" };
                format!("{spot}« {} »", media_delete_rules::label(Some(&l.artist), Some(&l.title)))
            };
            let mut list: Vec<String> = lines.iter().take(SHOWN).map(name).collect();
            list.extend(free_hour_rules::others(lines.len(), SHOWN));
            list.join(", ")
        }
        let nt = |n: usize| if n > 1 { "nt" } else { "" };
        let mut parts = vec![match from_local {
            None => "La playlist d'antenne de l'heure suit le LOG.".to_owned(),
            Some(from) => format!("À partir de {from}, la playlist d'antenne de l'heure suit le LOG."),
        }];
        if !added.is_empty() {
            parts.push(format!("Entre{} : {}.", nt(added.len()), names(added)));
        }
        if !removed.is_empty() {
            parts.push(format!("Sor{} : {}.", if removed.len() > 1 { "tent" } else { "t" }, names(removed)));
        }
        if !moved.is_empty() {
            parts.push(format!("Change{} de place : {}.", nt(moved.len()), names(moved)));
        }
        if !retimed.is_empty() {
            parts.push(format!("Heure imposée changée : {}.", names(retimed)));
        }
        let (late, absent): (Vec<_>, Vec<_>) = too_late.iter().partition(|l| l.reason.is_none());
        if !late.is_empty() {
            let s = if late.len() > 1 { "s" } else { "" };
            parts.push(format!(
                "Ne passe{} pas (ajouté{s} au LOG avant ce qui est déjà parti) : {}.",
                nt(late.len()),
                names(late)
            ));
        }
        if !absent.is_empty() {
            parts.push(format!("N'entre{} pas ({MISSING_REASON}) : {}.", nt(absent.len()), names(absent)));
        }
        if let Some(first) = kept.first() {
            parts.push(format!(
                "Reste{} à leur place : {} ({}).",
                nt(kept.len()),
                names(kept),
                first.reason.as_deref().unwrap_or(KEPT_MANUAL)
            ));
        }
        let past = match frozen {
            0 => String::new(),
            1 => " ; l'élément de l'heure déjà passé, à l'antenne ou préchargé non plus".to_owned(),
            n => format!(" ; les {n} éléments de l'heure déjà passés, à l'antenne, préchargés ou sur le point de partir non plus"),
        };
        parts.push(format!(
            "Ce qui est à l'antenne va au bout et n'est pas touché{past}. Les autres heures ne bougent pas."
        ));
        parts.join(" ")
    }
}

record! {
    /// Demande de generation (API et client). KeepManual : ne pas ecraser les heures modifiees a la main. AllLists (complement ADR-0020 du
    /// 2026-09-30) : toutes les listes de la station, ecrans d'abord puis la principale ; absent (poste plus ancien), la liste principale
    /// (LogListId 0) vaut toutes les listes et un ecran se genere seul. JobToken (contrat 1.27) : jeton choisi par le poste au lancement d'une
    /// generation suivie (POST S/log/generate/jobs) ; la meme demande renvoyee avec le meme jeton (reponse perdue, rejeu) rend la meme generation au
    /// lieu d'en lancer une seconde (une autre demande avec le meme jeton n'est jamais prise pour elle). HourFrom / HourTo (contrat 1.27) : plage
    /// d'heures locales de la station appliquee a chaque jour de la periode (HourTo incluse, 0 a 23) ; absentes, toute la journee. Une seule
    /// generation couvre ainsi « de 06:00 à 10:00 pendant 7 jours ». Le poste ne les envoie qu'a un serveur 1.27 : un serveur plus ancien les
    /// ignorerait et genererait les journees entieres.
    pub struct GenerationRequestDto {
        pub from_utc: DateTime,
        pub to_utc: DateTime,
        pub overwrite: bool = true,
        pub keep_manual: bool,
        pub seed: Option<i32>,
        pub log_list_id: i32,
        pub all_lists: Option<bool>,
        pub job_token: Option<String>,
        pub hour_from: Option<i32>,
        pub hour_to: Option<i32>,
    }
    computed { generates_all_lists: bool }
}

impl GenerationRequestDto {
    /// Toutes les listes : demande explicite, sinon quand la liste demandee est la principale.
    pub fn generates_all_lists(&self) -> bool {
        self.all_lists.unwrap_or(self.log_list_id == LogListDto::MAIN_ID)
    }
}

// ------------------------------------------------------------------ generation suivie en tache de fond (contrat 1.27)

wire_enum! {
    /// Etat d'une generation suivie (contrat 1.27) : en cours, terminee (rapport), interrompue (erreur, avec ce qui est deja ecrit).
    pub enum GenerationJobState {
        Running = 0,
        Succeeded = 1,
        Failed = 2,
    }
}

wire_enum! {
    /// Etape d'une generation suivie : lecture de la grille, de la mediatheque et de l'historique d'une liste, tirage heure par heure, ecriture des heures
    /// de la liste en base, recalcul de la duree des heures principales gardees (ecrans generes), terminee.
    pub enum GenerationStep {
        Preparing = 0,
        Generating = 1,
        Saving = 2,
        Finishing = 3,
        Done = 4,
    }
}

record! {
    /// Generation suivie en tache de fond (contrat 1.27, complement ADR-0011 du 2026-11-09) : POST S/log/generate/jobs la lance et rend 202 avec cet
    /// etat sans attendre la fin ; GET S/log/generate/jobs/{id} et GET S/log/generate/jobs/current le relisent. La generation ne depend jamais de la
    /// requete qui l'a lancee : un poste qui coupe, se ferme ou perd le reseau la retrouve ici. `hours_total` : heures a parcourir,
    /// toutes listes comprises (heures de la periode × listes) ; `hours_done` : celles deja parcourues (tirees ou laissees telles
    /// quelles) ; `list_name`, `list_index` (a partir de 1) et `list_count` : la liste en cours ;
    /// `hour_utc` : la derniere heure tiree. `report` : le rapport final (Succeeded), null sinon ; `error`
    /// (Failed) : pourquoi elle s'est arretee et ce qui est deja ecrit (les listes terminees le restent, la liste en cours n'est pas modifiee).
    /// `request` : la demande telle que le serveur l'a recue (periode, liste, options, jeton du poste).
    pub struct GenerationJobDto {
        pub id: String,
        pub station_id: i32,
        pub state: GenerationJobState,
        pub requested_by: String,
        pub requested_from: Option<String>,
        pub started_utc: DateTime,
        pub finished_utc: Option<DateTime>,
        pub request: GenerationRequestDto,
        pub step: GenerationStep,
        pub hours_total: i32,
        pub hours_done: i32,
        pub list_name: Option<String>,
        pub list_index: i32,
        pub list_count: i32,
        pub hour_utc: Option<DateTime>,
        pub report: Option<GenerationReportDto>,
        pub error: Option<String>,
    }
}

/// Regles et phrases communes de la generation suivie (serveur, poste, demonstration du poste).
pub mod tracked_generation {
    use crate::error::ArgumentError;
    use crate::scheduling::{GenerationJobDto, GenerationJobState, GenerationRequestDto, GenerationStep};
    use crate::time::{DateTime, TimeZone};

    /// Premier contrat mineur qui connait POST S/log/generate/jobs : en dessous, le poste garde l'ancienne route avec un delai long.
    pub const FIRST_CONTRACT_MINOR: i32 = 27;
    /// Periode la plus longue d'une generation lancee par un poste (POST S/log/generate/jobs et POST S/log/generate) : au-dela, 400.
    pub const MAX_DAYS: i32 = 62;
    /// Refus d'une periode trop longue (serveur, 400) et rappel du dialogue.
    pub const TOO_LONG: &str = "62 jours au plus par génération : découpez la période.";
    /// Pas de reponse dans le delai (ancienne route), liaison coupee, ou rien de lisible : jamais « refusée », le serveur continue peut-être.
    pub const UNKNOWN: &str = "Le serveur n'a pas répondu à temps : il continue peut-être la génération de son côté. Les heures sont relues ; vérifiez-les dans un instant avant de relancer.";
    /// Le serveur ne connait plus la generation suivie (il a redemarre entre-temps) : une partie a pu etre ecrite.
    pub const LOST: &str = "Le serveur ne connaît plus cette génération (il a sans doute redémarré) : une partie a pu être écrite. Les heures sont relues ; vérifiez-les avant de relancer.";
    /// Session du poste expiree pendant le suivi : la generation, elle, continue sur le serveur.
    pub const SESSION_LOST: &str = "Session expirée pendant le suivi : la génération continue sur le serveur. Reconnectez-vous, puis rouvrez Générer pour la retrouver.";
    /// Liaison perdue pendant le suivi, le poste reessaie : rien n'est arrete sur le serveur.
    pub const RECONNECTING: &str = "Liaison perdue avec le serveur : la génération continue de son côté, nouvel essai…";

    /// [`ArgumentError`] en Rust pour l'`ArgumentException` du C#.
    pub fn window(request: &GenerationRequestDto) -> Result<Option<(i32, i32)>, ArgumentError> {
        match (request.hour_from, request.hour_to) {
            (None, None) => Ok(None),
            (Some(from), Some(to)) if (0..=23).contains(&from) && (0..=23).contains(&to) && to >= from => {
                Ok((from != 0 || to != 23).then_some((from, to)))
            }
            _ => Err(ArgumentError(
                "Plage d'heures invalide : de 0 à 23, la fin (incluse) après le début.".to_owned(),
            )),
        }
    }

    /// L'heure (UTC) tombe dans la plage d'heures locales (fin incluse) dans le fuseau de la station ; toujours vrai sans plage.
    pub fn in_window(hour_utc: DateTime, tz: TimeZone, window: Option<(i32, i32)>) -> bool {
        window.is_none_or(|(from, to)| (from..=to).contains(&(hour_utc.in_zone(tz).hour() as i32)))
    }

    /// Part faite, de 0 a 1 (heures parcourues sur heures a parcourir ; 1 une fois terminee).
    pub fn fraction(job: &GenerationJobDto) -> f64 {
        if job.state != GenerationJobState::Running {
            1.0
        } else if job.hours_total <= 0 {
            0.0
        } else {
            (f64::from(job.hours_done) / f64::from(job.hours_total)).clamp(0.0, 1.0)
        }
    }

    /// « jeu. 19/11 14:00 » dans le fuseau de la station.
    pub fn hour(utc: DateTime, tz: TimeZone) -> String {
        const DAYS: [&str; 7] = ["dim.", "lun.", "mar.", "mer.", "jeu.", "ven.", "sam."];
        let local = utc.in_zone(tz);
        format!("{} {}", DAYS[local.day_of_week() as usize], local.naive().format("%d/%m %H:%M"))
    }

    /// « à 12:28:03 » le jour même, « le 09/11 à 12:28:03 » sinon, dans le fuseau de la station.
    pub fn when(utc: DateTime, tz: TimeZone, now_utc: DateTime) -> String {
        let local = utc.in_zone(tz);
        let time = local.naive().format("%H:%M:%S");
        if local.date() == now_utc.in_zone(tz).date() {
            format!("à {time}")
        } else {
            format!("le {} à {time}", local.naive().format("%d/%m"))
        }
    }

    /// « admin (10.1.2.3) ».
    pub fn who(job: &GenerationJobDto) -> String {
        match job.requested_from.as_deref() {
            Some(from) if !from.is_empty() => format!("{} ({from})", job.requested_by),
            _ => job.requested_by.clone(),
        }
    }

    fn done(job: &GenerationJobDto) -> String {
        format!(
            "{} heure{} sur {}",
            job.hours_done,
            if job.hours_done > 1 { "s" } else { "" },
            job.hours_total
        )
    }

    /// Ou en est la generation, pour la barre d'avancement : « Liste principale (3/3) : 412 heures sur 1545 · jeu. 19/11 14:00 », « Écran pub H15 (1/3) :
    /// préparation (grille, médiathèque, historique)… », « Liste principale (3/3) : écriture des 515 heures en base… », « Durée des heures gardées
    /// recalculée avec les écrans… ».
    pub fn progress(job: &GenerationJobDto, tz: TimeZone) -> String {
        let done = done(job);
        let list = match job.list_name.as_deref() {
            Some(name) if !name.is_empty() && job.list_count > 1 => format!("{name} ({}/{})", job.list_index, job.list_count),
            Some(name) if !name.is_empty() => name.to_owned(),
            _ => "Génération".to_owned(),
        };
        match job.step {
            GenerationStep::Preparing => format!("{list} : préparation (grille, médiathèque, historique)… · {done}"),
            GenerationStep::Saving => format!("{list} : écriture des heures en base… · {done}"),
            GenerationStep::Finishing => "Durée des heures gardées recalculée avec les écrans…".to_owned(),
            GenerationStep::Done => format!("Génération terminée · {done}"),
            _ => format!(
                "{list} : {done}{}",
                job.hour_utc.map_or(String::new(), |h| format!(" · {}", hour(h, tz)))
            ),
        }
    }

    /// Refus d'une seconde generation (409 `api_error_codes::GENERATION_BUSY`) : « Une génération est déjà en cours pour cette station : lancée par
    /// admin (10.1.2.3) à 12:28:03, 412 heures sur 1545 (Liste principale). Attendez qu'elle se termine : elle se suit dans Programmation › Générer. »
    pub fn busy(job: &GenerationJobDto, tz: TimeZone, now_utc: DateTime) -> String {
        let list = job
            .list_name
            .as_deref()
            .filter(|l| !l.is_empty())
            .map_or(String::new(), |l| format!(" ({l})"));
        format!(
            "Une génération est déjà en cours pour cette station : lancée par {} {}, {}{list}. Attendez qu'elle se termine : elle se suit dans Programmation › Générer.",
            who(job),
            when(job.started_utc, tz, now_utc),
            done(job)
        )
    }
}

// ------------------------------------------------------------------ campagnes publicitaires

record! {
    /// Un passage reserve : jour de semaine (System.DayOfWeek, 0 dimanche), heure locale, ecran (liste de log, 0 = principale), nombre de passages dans l'ecran.
    pub struct AdCampaignSlotDto {
        pub day_of_week: i32,
        pub hour: i32,
        pub log_list_id: i32,
        pub count: i32 = 1,
    }
}

record! {
    /// Campagne : un spot, une periode (bornes incluses, dates locales de la station), une priorite (plus grand = place en premier dans l'ecran), la grille des passages reserves.
    pub struct AdCampaignDto {
        pub id: i32,
        pub station_id: i32,
        pub name: String,
        pub advertiser: Option<String>,
        pub media_item_id: i64,
        pub start_date: NaiveDate,
        pub end_date: NaiveDate,
        pub priority: i32,
        pub is_active: bool,
        pub notes: Option<String>,
        pub slots: Vec<AdCampaignSlotDto>,
        pub media_title: Option<String>,
        pub media_duration_ms: Option<i32>,
    }
    computed { weekly_bookings: i32 }
}

impl AdCampaignDto {
    /// Passages réservés par semaine.
    pub fn weekly_bookings(&self) -> i32 {
        self.slots.iter().map(|s| s.count).sum()
    }
}

record! {
    pub struct AdCampaignPlayDto {
        pub started_at_utc: DateTime,
        pub played_ms: i32,
        pub source: String,
        pub note: Option<String>,
    }
}

record! {
    /// Preuve de passage : reservations de la periode (grille × jours de la campagne) et passages reels du spot (as-run).
    pub struct AdCampaignReportDto {
        pub campaign_id: i32,
        pub name: String,
        pub media_item_id: i64,
        pub media_title: String,
        pub from_utc: DateTime,
        pub to_utc: DateTime,
        pub booked: i32,
        pub played: i32,
        pub plays: Vec<AdCampaignPlayDto>,
    }
}

/// Conflits de cette gravité.
fn count(conflicts: &[ScheduleConflictDto], severity: ConflictSeverity) -> i32 {
    conflicts.iter().filter(|c| c.severity == severity).count() as i32
}
