//! Porté de `Media.cs`.

use crate::time::DateTime;
use crate::{record, wire_enum};

/// Version du contrat d'API. Un client d'une version majeure differente est refuse a la connexion.
pub mod contract_version {

    pub const MAJOR: i32 = 1;
    /// 1.1 : marqueurs etendus (Intro 2/3, Hook, Loop, Ancre) et champ isPaused ; ajouts compatibles.
    /// 1.2 : codec Flac et champ metadataMount sur les profils d'encodeurs (ADR-0040) ; ajouts compatibles (le poste ne lit pas les profils).
    /// 1.3 : POST /api/auth/refresh (renouvellement glissant du jeton, ADR-0016) ; ajout compatible (un poste 1.3 tolere un serveur sans l'endpoint).
    /// 1.4 : origin et logHourUtc sur les lignes de playlist (heures fixes, complement ADR-0011 du 2026-09-27) ; ajouts compatibles.
    /// 1.5 : ecrans dans l'heure (complement ADR-0011 du 2026-09-30) : creneau d'horloge ListInsert (7) et logListId, screenListId / screenName
    /// sur les lignes de log, etat 2 (integree) d'une heure d'ecran, screen sur les lignes de playlist, conflit ScreenMissing (14) ; ajouts
    /// compatibles (un ancien poste affiche les lignes sans groupe).
    /// 1.6 : voice track libre (complement ADR-0014 du 2026-10-01) : overlay (voix posee pendant une ligne) et duck (baisse sous la voix d'une
    /// ligne VT) sur les lignes de playlist et de log, logEntryIdAfter / playlistEntryIdAfter / duck sur l'enregistrement d'un VT,
    /// PUT / DELETE .../log/entries/{id}/overlay, commandes d'antenne SetOverlay / ClearOverlay ; ajouts compatibles (un ancien poste ignore
    /// les voix posees : il ne les affiche pas et, s'il tient l'antenne en studio local, ne les joue pas).
    /// 1.7 : Stereo Tool integre et sorties de diffusion (ADR-0041) : signalSource sur les profils d'encodeurs, currentKbps sur leur etat,
    /// S/stereotool (etat, bypass, preset STS, licence en ecriture seule, ticket de l'interface web et son mandataire), S/outputs (sorties
    /// Icecast / SHOUTcast, mot de passe en ecriture seule, test de connexion), message WebSocket « stereotool » ; ajouts compatibles.
    /// 1.8 : chiens de garde des sorties (complement ADR-0013 du 2026-10-08) : restarts et stalledSeconds sur l'etat d'un flux et sur l'etat
    /// du logger d'antenne ; ajouts compatibles (un ancien poste les ignore ; il voit deja un flux relance passer en reconnexion).
    /// 1.9 : administration web (ADR-0044) : GET /api/admin/auth-check (authentification externe d'un ingress par le cookie de session de
    /// l'administration, sans en-tete de contrat) ; POST /api/auth/login repond 429 (« trop de tentatives », Retry-After) apres trop d'echecs
    /// depuis une meme adresse. Ajouts compatibles : aucun point d'entree des postes ne change (un poste affiche le 429 comme tout refus).
    /// 1.13 : voix preparees a l'avance (complement ADR-0014 du 2026-11-02) : creneau d'horloge VoiceTrack (8) et durationMs (duree nominale),
    /// voiceSlotMs sur les lignes de log (emplacement vide ou rempli), logEntryIdSlot sur l'enregistrement d'un VT, PUT / DELETE
    /// S/log/entries/{id}/voicetrack (remplir, vider), GET S/log/voicetracks (voix a preparer avec leur contexte et leurs totaux), type de creneau
    /// « voicetrack » du plan de station. Ajouts facultatifs et compatibles : un poste 1.12 affiche un emplacement comme une ligne voice track
    /// (vide : sans fichier) et ne la remplit pas ; un emplacement vide n'est jamais diffuse (retire au chargement de l'heure).
    /// 1.14 : synchronisation des postes (ADR-0048) : versions par station et par domaine (SyncDomains : categories, mediatheque, horloges,
    /// grille, sequences, regles, listes, campagnes, log, voix, reglages) incrementees a chaque enregistrement quel que soit le processus ;
    /// message WebSocket « sync » (domaines changes et leurs versions, changements rapproches regroupes ; versions completes a l'ouverture),
    /// GET S/sync (secours du poste quand le WebSocket est coupe), POST S/categories (creation d'une categorie). Ajouts compatibles : un poste
    /// 1.13 ignore le message « sync » et ne lit pas les versions.
    /// 1.15 : hebergement multi-stations (ADR-0049) : un serveur peut faire tourner toutes les stations actives de sa base (run --all,
    /// RADIO_STATIONS). hosted / state / stateReason / streamUrl sur les stations (StationSummaryDto, StationHostingStates) ; code d'erreur stable
    /// « station_not_hosted » (ApiErrorDto.Code, ApiErrorCodes) sur la 404 d'une station dont l'antenne ne tourne pas ici, distinct d'une panne ;
    /// hostingMode et hostedStations sur GET /api/health ; fermeture du WebSocket d'une station arretee (1001, « station_not_hosted ») ;
    /// administration : GET /api/hosting, POST /api/stations, PUT et DELETE /api/stations/{code}, POST /api/stations/{code}/retry. Ajouts
    /// compatibles : un poste 1.14 ignore les champs et lit la 404 comme avant.
    /// 1.16 : charger une heure choisie (complement ADR-0011 du 2026-11-04) : commande d'antenne LoadHour (hourUtc, atCurrentTime) ; ClearPending
    /// rend les heures a venir qu'il retire au chargement automatique. Ajouts compatibles : un poste 1.15 ne l'envoie pas.
    /// 1.17 : retirer une heure entiere de la playlist (complement ADR-0011 du 2026-11-05) : commande d'antenne RemoveHour (hourUtc). Ajout
    /// compatible : un serveur 1.16 repond « commande inconnue », un poste 1.16 ne l'envoie pas.
    /// 1.19 : ranger sans bouger les fichiers (complement ADR-0035 du 2026-11-05) : POST S/media/move (changer de categorie, entrer dans un dossier
    /// virtuel, quitter un dossier virtuel, en un seul appel et une seule transaction ; la reponse peut demander une confirmation sans rien ecrire)
    /// et POST S/media/move/undo (remet l'etat rendu par le deplacement) ; POST S/media/folders et DELETE S/media/folders/{id} (creer et supprimer un
    /// dossier virtuel). Ajouts compatibles : un poste 1.18 ne les appelle pas, un serveur 1.18 repond 404 et le poste dit qu'il faut le mettre a jour.
    /// 1.20 : double authentification (ADR-0056) : POST /api/auth/login repond 403 totp_required ou totp_enrollment_required, avec un jeton court (ApiErrorDto.Challenge), quand le mot
    /// de passe est bon et qu'un code est attendu ; POST /api/auth/totp/verify, POST /api/auth/totp/enroll, POST /api/auth/totp/enroll/confirm ; LoginResponse.RecoveryCodesLeft. Le
    /// reste de l'API ne change pas, /api/auth/refresh et les jetons existants non plus. Un poste qui annonce moins de 1.20 ne sait pas franchir ces etapes : apres le bon mot de
    /// passe il recoit 426, qu'il lit comme une version a mettre a jour. Serveur RADIO_TOTP=off : la connexion repond comme en 1.19.
    /// 1.21 : droits par compte (ADR-0059) : plus de role fixe, des regles allow / deny par droit, par joker de categorie ou pour tout, par station ou partout, et un drapeau de super administrateur.
    /// UserDto et UserUpsertRequest gagnent isSuperAdmin et rules ; 403 permission_denied avec le droit manquant (ApiErrorDto.permission) ; message WebSocket « access » quand les droits du compte changent ;
    /// ecoute d'une pige par ?ecoute=true (droit piges.ecouter), son telechargement restant sans parametre (piges.telecharger). Ajouts compatibles : role et allowedStations restent remplis pour un poste de moins de 1.21,
    /// avec le plus haut ancien role entierement couvert ; un poste 1.21 face a un serveur plus ancien se replie sur le role.
    /// 1.23 : sessions des postes (complement ADR-0056 du 2026-11-07) : « Rester connecté » (remember sur la connexion, LoginResponse.RenewalToken, POST /api/auth/resume au demarrage
    /// suivant, sans mot de passe), « Se déconnecter » (POST /api/auth/logout : la session se termine sur le serveur) et code du telephone redemande a intervalle regulier (RADIO_TOTP_REVERIFY,
    /// 2 h par defaut) : LoginResponse.SecondFactorDueUtc et SecondFactorMinutes, POST /api/auth/totp/session ; passe l'echeance, la session ne garde que les lectures (Perm.KeptWhileCodeDue)
    /// et l'antenne qu'elle tient, les autres gestes repondent 403 totp_session_required. Ajouts compatibles : un poste 1.22 ne demande jamais a rester connecte ; passe l'echeance, il lit
    /// ces refus comme des droits refuses et retrouve tout en se reconnectant ; un poste 1.23 face a un serveur plus ancien garde seulement son jeton porteur, protege par le systeme,
    /// jusqu'a sa fin (comme avant), et ne demande jamais de code en cours de session.
    /// 1.24 : suppression definitive dans la mediatheque, plus de corbeille (complement ADR-0035 du 2026-11-07) : POST S/media/delete (MediaDeleteRequest) supprime la fiche
    /// et son fichier en un seul geste, apres un apercu sans ecriture (Confirmed faux : question, refus et heures a venir touchees) ; refus nommes (a l'antenne, dans la
    /// playlist, creneau d'horloge, campagne, cart, evenement, fichier impossible a supprimer). DELETE S/media/{id} et POST S/media/{id}/restore ne changent pas : la
    /// « corbeille » des postes de moins de 1.24 (fiche mise hors diffusion, fichier garde, reversible) ; un poste 1.24 ne s'en sert que pour remettre en diffusion une
    /// fiche hors diffusion, et face a un serveur plus ancien il met hors diffusion au lieu de supprimer, en le disant.
    /// 1.25 : suppression d'une categorie (2026-11-08) : DELETE S/categories/{id} supprime une categorie vide et inutilisee (200, la CategoryDto supprimee), 409 avec la
    /// raison sinon (elements ranges dedans, fichiers manquants compris, sous-categories, creneau d'horloge ou de sequence, categorie par defaut d'une racine de scan), 404
    /// inconnue ; droit mediatheque.classer, audit category.delete. GET S/categories remplit CategoryDto.DeleteBlockers (memes phrases). Ajouts compatibles : un poste
    /// 1.24 ignore DeleteBlockers et n'appelle pas la route ; un poste 1.25 face a un serveur plus ancien (DeleteBlockers null) n'offre pas la suppression.
    /// 1.26 : regenerer la suite d'une heure chargee (complement ADR-0011 du 2026-11-08) : POST S/log/hours/{hour}/regenerate-loaded
    /// (LoadedHourRegenerationRequest : apercu sans ecriture qui rend un PreviewToken, puis Confirmed avec ce jeton ; reponse LoadedHourRegenerationDto).
    /// La suite de l'heure est tiree a nouveau a partir de l'instant ou ce qui joue (et ce qui est garde devant) laisse la place, jusqu'a la ligne
    /// d'arret (UntilUtc : premiere ligne a venir apres elle quand l'heure continue) ou la fin de l'heure, et remplace dans la playlist d'antenne les
    /// lignes a venir de l'heure venues du log, non prechargees et non retouchees ; l'element a l'antenne, le deja passe, les ajouts et deplacements a la
    /// main, les voix, les ecrans commences ou inseres et les autres heures ne bougent pas. Droits programmation.generer ET antenne.heures, audit
    /// log.regenerate-loaded (refus compris) ; refus ecrit (200, Refusal) quand un studio tient l'antenne, que l'apercu confirme n'est plus le bon, ou
    /// que la suite ne tombe pas juste avant la ligne d'arret. Ajout compatible : un poste 1.25 ne l'appelle pas ; un poste 1.26 face a un serveur plus
    /// ancien grise le geste et dit pourquoi.
    /// 1.27 : generation suivie en tache de fond (complement ADR-0011 du 2026-11-09) : POST S/log/generate/jobs (GenerationRequestDto, avec
    /// JobToken facultatif : meme jeton et meme demande, meme generation ; HourFrom / HourTo : plage d'heures locales de chaque jour, en une seule
    /// generation ; 62 jours au plus, 400 au-dela, ici comme sur POST S/log/generate) lance la generation et rend 202 avec son etat (GenerationJobDto) sans attendre la fin ;
    /// GET S/log/generate/jobs/{id} (404 « génération inconnue » apres un redemarrage) et GET S/log/generate/jobs/current (204 sans generation) la relisent :
    /// etape, heures parcourues sur heures a parcourir, liste et heure en cours, rapport final ou erreur. 409 avec le code generation_busy
    /// (ApiErrorCodes.GenerationBusy) quand une generation tourne deja pour la station, sur ces routes, sur POST S/log/generate et sur « Régénérer l'heure »,
    /// tout de suite, avec qui et depuis quand. POST S/log/generate rend toujours le meme rapport a la fin, dans la meme requete, mais passe par la meme file :
    /// la generation ne s'arrete jamais parce que le poste a coupe, et l'audit log.generate est ecrit par elle. Ajouts compatibles : un poste 1.26 garde
    /// l'ancienne route ; un poste 1.27 face a un serveur plus ancien l'appelle avec un delai long et ne dit jamais « refusée » quand la reponse ne vient pas.
    /// 1.28 : suppression d'une sequence musicale (complement ADR-0025 du 2026-11-11) : DELETE S/templates/{id} supprime une sequence qui ne sert
    /// plus (200, la MusicTemplateDto supprimee), 409 avec la raison sinon (horloges qui la citent dans un creneau, cases de grille, exceptions de date), 404
    /// inconnue ; droit programmation.horloges, comme PUT S/templates ; audit sequence.delete. GET S/templates et PUT S/templates remplissent
    /// MusicTemplateDto.DeleteBlockers (memes phrases que le refus). Les heures deja generees gardent le nom de la sequence. Ajouts compatibles : un poste
    /// 1.27 ignore DeleteBlockers et n'appelle pas la route ; un poste 1.28 face a un serveur plus ancien (DeleteBlockers null) n'offre pas la suppression.
    /// 1.29 : heure libre (complement ADR-0011 du 2026-11-11) : LogHourDto.IsFree ; PUT S/log/hours/{hour}/free (FreeHourRequest, droit
    /// programmation.log, audit log.hour.free) marque ou demarque une heure planifiee de la liste principale : elle passe en entier, ses heures fixes internes
    /// sont retirees, et le chargeur d'antenne reprend l'heure suivante calee sur l'heure a sa fin (FreeHourRules) ; 409 si l'heure est chargee ou passee.
    /// DELETE S/log/hours/{hour}/screens/{listId} (droit programmation.log, audit log.screen.remove) retire un ecran d'une heure planifiee, libre ou non, en
    /// vidant l'heure de l'ecran dans sa liste (son evenement n'insere plus rien, ses copies quittent l'heure principale) ; 409 si l'heure principale est
    /// chargee ou l'ecran deja passe. Ajouts compatibles : un poste plus ancien ignore IsFree et lit la phrase « Heure libre… » dans les conflits ; un poste
    /// 1.29 face a un serveur plus ancien masque les deux gestes (FreeHourRules.FirstContractMinor).
    /// 1.30 : creneau d'horloge « Condition » (complement ADR-0011 du 2026-11-11) : ClockSlotKind.Condition (9) et ClockSlotDto.Branches, la liste
    /// ordonnee de ses cas (ClockSlotBranchDto : jours, plage en minutes du jour, contenu = element fixe, titre tire dans une source, ou rien). Le premier cas qui
    /// correspond gagne, le dernier est toujours « Sinon » (ajoute par le serveur s'il manque). La generation juge chaque creneau a sa position prevue dans l'horloge,
    /// en heure locale de la station ; la regle est dans ClockConditions (instant juge, cas retenu, refus, mots), partagee par le serveur et le poste. GET S/clocks
    /// rend les cas, PUT S/clocks les enregistre : 400 pour un creneau Condition sans cas ou invalide, 409 quand un appelant qui annonce moins de 1.30 enregistre une
    /// horloge qui contient (en base ou dans l'envoi) un creneau Condition, rien n'est ecrit. Ajouts compatibles : un poste 1.29 ou plus ancien lit ces horloges (le
    /// creneau s'affiche sans ses cas), ne peut pas les ecraser, et fait tout le reste comme avant ; les lignes de log produites sont ordinaires. Un poste 1.30 face a
    /// un serveur plus ancien ne propose pas la nature (ce serveur perdrait les cas sans le dire).
    /// 1.31 : heure libre, suite (complement ADR-0011 du 2026-11-17) : PUT S/log/hours/{hour}/free accepte aussi une heure deja chargee dans la
    /// playlist d'antenne tant qu'elle n'a pas commence (aucune de ses lignes partie, engagee ou a moins de 20 s ; heure suivante pas chargee ; serveur qui tient
    /// l'antenne) : la regle de l'heure libre s'applique a ses lignes en attente ; 409 avec la raison sinon (FreeHourOnAirRules). Sans changement de l'API : un
    /// evenement a heure fixe ne coupe plus une heure libre a l'antenne, et le flux de secours suit la meme regle. Ajouts compatibles : un poste plus ancien grise
    /// toujours le geste sur une heure chargee ; un poste 1.31 face a un serveur plus ancien aussi (FreeHourOnAirRules.FirstContractMinor).
    /// 1.32 : retrait groupe de lignes du log (complement ADR-0011 du 2026-11-17) : POST S/log/entries/remove (LogEntriesRemovalRequest, droit
    /// programmation.log, une seule ligne d'audit log.entries.remove) retire les lignes choisies, d'une ou plusieurs heures, une ecriture par heure touchee ;
    /// chaque ligne est jugee seule (LogBulkRemoval : heure chargee, ligne d'ecran pub, ligne passee, voix enregistree) et rendue retiree ou gardee avec sa
    /// raison (LogEntriesRemovalDto, avec les heures a jour). Ajouts compatibles : un poste plus ancien retire ligne par ligne ; un poste 1.32 face a un
    /// serveur plus ancien grise le retrait de plusieurs lignes (LogBulkRemoval.FirstContractMinor) et garde le retrait d'une ligne.
    /// 1.33 : categories secondaires (complement ADR-0006 du 2026-11-17 ; regles dans MediaCategoryRules) : un titre range dans une categorie
    /// principale (CategoryId, inchange) peut appartenir a d'autres categories, qui le tirent aussi ; separations et regles de categorie restent celles du titre.
    /// MediaItemDto.SecondaryCategoryIds et MediaDetailDto.SecondaryCategoryIds ; MediaQueryDto.IncludeSecondary (une page de categorie montre aussi les titres
    /// qui y sont en secondaire) ; MediaTreeNodeDto.SecondaryCount ; POST S/media/categories (MediaCategoryMembershipRequest : ajouter aussi a une categorie ou en
    /// retirer, sans deplacer ; droit mediatheque.classer, audit media.categories) ; MediaMoveUndoDto.SecondaryCategoryId / WasSecondary (un deplacement vers une
    /// categorie secondaire en fait la principale ; l'annulation la rend). Ajouts compatibles : un poste plus ancien ne voit que la categorie principale,
    /// et son PUT d'une fiche ne touche jamais aux categories secondaires ; un poste recent face a un serveur plus ancien masque les gestes.
    /// 1.34 : ecrans dans une heure du LOG (complement ADR-0026 du 2026-11-17) : DELETE S/log/hours/{hour}/screens/{listId}/entries/{entryId}
    /// retire une ligne (un spot) d'un ecran integre depuis l'heure principale (entryId = sa copie dans l'heure ; 404 avec corps si elle n'y est plus, 409 si
    /// l'ecran a change, si l'heure est chargee ou passee ; audit log.screen.line.remove) ; POST S/log/hours/{hour}/screens/{listId}/move (ScreenMoveRequest)
    /// deplace l'ecran entier, habillage compris, son heure fixe restant au meme instant (audit log.screen.move). Les deux rendent l'heure principale
    /// (LogHourDto), droit programmation.log ; regles communes dans ScreenBlocks et ScreenInHourRules. Une ligne qui remonte au milieu d'un ecran (POST
    /// S/log/entries/{id}/move) passe desormais avant lui au lieu de rester apres. Ajouts compatibles : un poste 1.33 n'appelle pas les routes ; un poste
    /// 1.34 face a un serveur plus ancien grise les gestes (ScreenInHourRules.FirstContractMinor).
    /// 1.35 : log modifiable sur une heure chargee et « Recharger l'heure » (complement ADR-0011 du 2026-11-17) : remplacer, retirer, deplacer et
    /// inserer (S/log/entries/…, S/log/hours/{hour}/entries) acceptent une heure chargee de la liste principale (refus : ligne d'ecran, heure libre, ligne deja
    /// passee, voix) ; la playlist d'antenne ne change pas. LogHourDto.LoadedVersion ; POST S/log/hours/{hour}/reload (LoadedHourReloadRequest : apercu avec
    /// PreviewToken, puis Confirmed ; reponse LoadedHourReloadDto, droit antenne.heures, audit log.reload) rapproche la playlist du log : lignes inchangees
    /// gardees telles quelles, rien ne bouge avant ce qui joue, est precharge ou part bientot, ajouts a la main gardes, lignes retirees a la main jamais remises.
    /// Ajouts compatibles : un poste plus ancien ignore LoadedVersion et garde le log d'une heure chargee en lecture seule ; un poste 1.35 face a un serveur plus
    /// ancien aussi, sans puce ni « Recharger » (LoadedHourReload.FirstContractMinor).
    /// 1.36 : deplacer un dossier virtuel (complement ADR-0035 du 2026-12-01) : POST S/media/folders/{id}/move (VirtualFolderMoveRequest :
    /// ParentId, null = racine, Confirmed ; reponse VirtualFolderMoveResultDto ; droit mediatheque.classer, audit folder.move) change le parent d'un dossier,
    /// avec ses sous-dossiers et ses elements ; les chemins du sous-arbre suivent. Sans Confirmed, une question quand une horloge ou une sequence tire dans
    /// un ancien ou un nouveau dossier ancetre. 409 : dans lui-meme ou un de ses sous-dossiers, nom deja pris dans le dossier d'arrivee ; 400 : parent inconnu ; 404 ecrit :
    /// dossier inconnu. Ajout compatible : un poste plus ancien n'appelle pas la route ; un poste 1.36 face a un serveur plus ancien ne propose pas le geste
    /// (VirtualFolderMoveRules.FirstContractMinor).
    /// 1.37 : supprimer un marqueur (complement ADR-0009 du 2026-12-01) : ManualCuesDto.NoIntro / NoOutro / NoSegue (« aucun » : fin d'intro,
    /// debut d'outro ou enchainement absents meme quand l'analyse en propose un ; une valeur manuelle l'emporte ; jamais pour le cue-in ni le cue-out), lus et
    /// ecrits par GET / PUT /api/media/{id}/cues, appliques par CueRules.Effective et par toutes les valeurs effectives du serveur (lignes de log et de
    /// playlist, mediatheque). Ajouts compatibles : un poste plus ancien ignore les drapeaux, lit le marqueur absent dans les valeurs effectives et, faute de
    /// les envoyer (null), ne les efface pas en enregistrant ; un poste 1.37 face a un serveur plus ancien n'offre pas « Supprimer »
    /// (CueNoneRules.FirstContractMinor) et dit pourquoi.
    /// 1.39 : retrait de fonctions facultatives (contrats 1.10, 1.11, 1.12, 1.18, 1.22 et 1.38) : leurs routes repondent 404 et leurs droits ne sont plus au catalogue.
    /// Un poste plus ancien n'affiche pas ces ecrans, faute de reponse. Aucun autre point d'entree ne change.
    pub const MINOR: i32 = 39;

    /// « 1.39 ».
    pub fn full() -> String {
        format!("{MAJOR}.{MINOR}")
    }
}

wire_enum! {
    /// Nature d'un element de mediatheque ou de playlist.
    pub enum ItemKind {
        Music = 0,
        Jingle = 1,
        Id = 2,
        Sweeper = 3,
        Ad = 4,
        News = 5,
        Voicetrack = 6,
        Bed = 7,
        /// « Extraits à venir » : montage des hooks des prochains titres, rendu a la volee par l'automation (ADR-0029).
        Hook = 8,
        /// « Flux » : une URL (Icecast, HTTP, SRT…) relayee par FFmpeg, duree nominale, repli sur la suite si le flux tombe (ADR-0030).
        Stream = 9,
        /// « Commande » : une liste d'actions executee comme une ligne de playlist, sans prendre l'antenne ni de temps de backtiming (ADR-0030).
        Command = 10,
        Other = 99,
    }
}

wire_enum! {
    pub enum ScanState {
        Idle = 0,
        Running = 1,
        Failed = 2,
    }
}

record! {
    /// Marqueurs de montage effectifs d'un element (manuel prioritaire sur automatique). Millisecondes depuis le debut du fichier.
    pub struct CuePointsDto {
        pub cue_in_ms: i32,
        pub cue_out_ms: Option<i32>,
        pub intro_end_ms: Option<i32>,
        pub outro_start_ms: Option<i32>,
        pub segue_ms: Option<i32>,
        pub fade_in_ms: Option<i32>,
        pub fade_out_ms: Option<i32>,
        pub gain_db: f32,
        // Contrat 1.1 : marqueurs etendus (ajouts compatibles, ignores par un client 1.0).
        /// Deuxieme et troisieme points de parole dans l'intro (apres IntroEndMs).
        pub intro2_ms: Option<i32>,
        pub intro3_ms: Option<i32>,
        /// Extrait « hook » pour les teasers : debut, fondu de sortie (duree ms), fin.
        pub hook_in_ms: Option<i32>,
        pub hook_fade_ms: Option<i32>,
        pub hook_out_ms: Option<i32>,
        /// Boucle (tapis, beds) : le player revient a LoopIn en atteignant LoopOut, jusqu'a l'enchainement.
        pub loop_in_ms: Option<i32>,
        pub loop_out_ms: Option<i32>,
        /// Ancre : le point du fichier qui doit tomber sur l'heure fixe (par defaut le cue-in).
        pub anchor_ms: Option<i32>,
    }
}

record! {
    /// Resultat d'analyse audio d'un fichier (EBU R128 + detection de seuils).
    pub struct AudioAnalysisDto {
        pub duration_ms: i32,
        pub integrated_lufs: f64,
        pub loudness_range_lu: f64,
        pub true_peak_dbtp: f64,
        pub sample_peak_dbfs: f64,
        pub replay_gain_db: f64,
        pub cue_in_ms: i32,
        pub cue_out_ms: i32,
        pub segue_ms: Option<i32>,
        pub outro_start_ms: Option<i32>,
        pub fade_in_end_ms: Option<i32>,
        pub silence_threshold_dbfs: f64,
        pub hook_in_ms: Option<i32>,
        pub hook_out_ms: Option<i32>,
    }
}

record! {
    /// Element de mediatheque tel qu'expose aux clients.
    pub struct MediaItemDto {
        pub id: i64,
        pub station_id: i32,
        pub kind: ItemKind,
        pub category_id: Option<i32>,
        pub title: String,
        pub artist: String,
        pub album: Option<String>,
        pub year: Option<i32>,
        pub duration_ms: i32,
        pub cues: CuePointsDto,
        pub loudness_lufs: Option<f64>,
        pub file_path: String,
        pub is_missing: bool,
        pub added_at: DateTime,
        pub last_played_at: Option<DateTime>,
        pub play_count: i32,
        pub start_date: Option<DateTime>,
        pub end_date: Option<DateTime>,
        /// Categories secondaires (contrat 1.33, `media_category_rules`) : vide si aucune ; null : serveur plus ancien.
        pub secondary_category_ids: Option<Vec<i32>>,
    }
}

record! {
    pub struct StationDto {
        pub id: i32,
        pub code: String,
        pub name: String,
        pub time_zone: String,
    }
}

record! {
    /// Une categorie de la mediatheque. DeleteBlockers (contrat 1.25) : ce qui empeche aujourd'hui de la supprimer (elements ranges dedans,
    /// sous-categories, horloges, sequences, racine de scan), memes phrases que l'administration web ; vide : elle peut partir ; null : serveur de
    /// moins de 1.25, qui ne sait pas supprimer une categorie par l'API.
    pub struct CategoryDto {
        pub id: i32,
        pub station_id: i32,
        pub code: String,
        pub name: String,
        pub kind: ItemKind,
        pub color: Option<String>,
        pub parent_id: Option<i32>,
        pub delete_blockers: Option<Vec<String>>,
    }
}

record! {
    pub struct VirtualFolderDto {
        pub id: i32,
        pub station_id: i32,
        pub parent_id: Option<i32>,
        pub name: String,
        pub path: String,
    }
}

record! {
    /// Creer un dossier virtuel (contrat 1.19) : a la racine, ou sous `parent_id`.
    pub struct VirtualFolderCreateRequest {
        pub name: String,
        pub parent_id: Option<i32>,
    }
}

record! {
    /// Deplacer un dossier virtuel (contrat 1.36) : sous `parent_id`, ou a la racine (null). Ses sous-dossiers et ses elements le suivent.
    /// `confirmed` faux : si le deplacement change ce que tire une horloge ou une sequence, rien n'est ecrit et la reponse porte la question.
    pub struct VirtualFolderMoveRequest {
        pub parent_id: Option<i32>,
        pub confirmed: bool,
    }
}

record! {
    /// Reponse d'un deplacement de dossier (contrat 1.36). `applied` faux : rien n'est ecrit, `confirm_question` et
    /// `confirm_detail` sont a poser, puis la demande se renvoie avec Confirmed. Vrai : `folder` est le dossier a sa nouvelle place.
    pub struct VirtualFolderMoveResultDto {
        pub applied: bool,
        pub folder: Option<VirtualFolderDto>,
        pub confirm_question: Option<String>,
        pub confirm_detail: Option<String>,
    }
}

/// Deplacer un dossier virtuel (contrat 1.36) : regles communes au serveur, au poste et a la demonstration.
pub mod virtual_folder_move_rules {
    use std::collections::HashSet;

    /// Premier contrat mineur qui connait POST S/media/folders/{id}/move : en dessous, le poste ne propose pas le geste.
    pub const FIRST_CONTRACT_MINOR: i32 = 36;

    /// Phrase du refus : un dossier ne va ni dans lui-meme ni dans un de ses sous-dossiers.
    pub fn into_itself(name: &str) -> String {
        format!("Le dossier « {name} » ne peut pas aller dans lui-même ni dans un de ses sous-dossiers.")
    }

    /// Vrai si `parent_id` est `folder_id` ou un de ses descendants ; `parent_of` rend le parent d'un dossier
    /// (null a la racine ou s'il est inconnu). Une boucle de parents deja en base arrete la remontee.
    pub fn is_inside_itself(folder_id: i32, parent_id: Option<i32>, parent_of: impl Fn(i32) -> Option<i32>) -> bool {
        let mut seen = HashSet::new();
        let mut parent = parent_id;
        while let Some(id) = parent.filter(|id| seen.insert(*id)) {
            if id == folder_id {
                return true;
            }
            parent = parent_of(id);
        }
        false
    }
}

record! {
    /// Ranger des elements sans toucher a leurs fichiers (contrat 1.19). `category_id` : nouvelle categorie (unique par element).
    /// `folder_id` : dossier virtuel ou ils entrent (appartenance). `from_folder_id` : dossier virtuel qu'ils quittent ;
    /// seul, il les en retire ; avec `folder_id`, c'est un deplacement d'un dossier a l'autre. `confirmed` faux : le
    /// serveur peut repondre `MediaMoveResultDto::applied` faux avec la question a poser, sans rien ecrire.
    pub struct MediaMoveRequest {
        pub ids: Vec<i64>,
        pub category_id: Option<i32>,
        pub folder_id: Option<i32>,
        pub from_folder_id: Option<i32>,
        pub confirmed: bool,
    }
}

record! {
    /// Etat d'avant un changement de categorie : ces elements avaient cette categorie et cette nature.
    pub struct MediaMoveUndoGroupDto {
        pub category_id: Option<i32>,
        pub kind: ItemKind,
        pub ids: Vec<i64>,
    }
}

record! {
    /// De quoi defaire un deplacement, rendu par le serveur et renvoye tel quel a POST S/media/move/undo : les categories d'avant, les elements entres
    /// dans `folder_id` (ils en ressortent), ceux sortis de `from_folder_id` (ils y reviennent).
    pub struct MediaMoveUndoDto {
        pub categories: Vec<MediaMoveUndoGroupDto>,
        pub folder_id: Option<i32>,
        pub folder_added: Vec<i64>,
        pub from_folder_id: Option<i32>,
        pub folder_removed: Vec<i64>,
        /// Contrat 1.33 : elements pour qui la categorie de destination `secondary_category_id` etait secondaire avant d'en devenir la principale ; l'annulation la leur rend.
        pub secondary_category_id: Option<i32>,
        pub was_secondary: Option<Vec<i64>>,
    }
}

record! {
    /// Resultat d'un deplacement. `applied` faux : rien n'est ecrit, le serveur demande confirmation (`confirm_question`,
    /// `confirm_detail`) ; il faut renvoyer la demande avec Confirmed. `moved` : elements dont le classement a change ;
    /// `unchanged` : deja a destination ; `ignored` : inconnus de cette station ; `kind_changed` : elements
    /// dont la nature a suivi la categorie (`media_move_rules::kind_after_move`) ; `undo` : null si rien n'a change.
    /// `secondary_removed` (contrat 1.33) : categories secondaires retirees parce que la nature nouvelle ne les admet plus (`media_category_rules::can_also_belong`) ;
    /// l'annulation ne les rend pas.
    pub struct MediaMoveResultDto {
        pub applied: bool,
        pub moved: i32,
        pub unchanged: i32,
        pub ignored: i32,
        pub kind_changed: i32,
        pub confirm_question: Option<String>,
        pub confirm_detail: Option<String>,
        pub undo: Option<MediaMoveUndoDto>,
        pub secondary_removed: i32,
    }
}

/// Regles communes du deplacement (serveur, demonstration du poste).
pub mod media_move_rules {
    use crate::media::ItemKind;

    /// A partir de ce nombre d'elements, un deplacement qui touche la rotation se confirme : ce n'est plus un geste courant.
    pub const CONFIRM_THRESHOLD: i32 = 50;
    /// Taille maximale d'une demande (une liste de resultats entiere : 10 000 lignes au plus au poste).
    pub const MAX_ITEMS: i32 = 10_000;

    /// Natures entre lesquelles un element peut changer de categorie : musique, habillage, pub, info, tapis.
    pub(crate) fn comparable(k: ItemKind) -> bool {
        matches!(
            k,
            ItemKind::Music | ItemKind::Jingle | ItemKind::Id | ItemKind::Sweeper | ItemKind::Ad | ItemKind::News | ItemKind::Bed
        )
    }

    /// Nature d'un element apres un changement de categorie : elle suit la categorie entre natures comparables (musique, habillage, pub, info, tapis),
    /// comme un ajout de fichier. Jamais pour un voice track, un flux, une commande ou un montage d'extraits (un fichier
    /// de musique ne devient pas une liste d'actions), ni vers une categorie de nature « autre » ; dans l'habillage, un jingle, un identifiant et un
    /// sweeper restent ce qu'ils sont.
    pub fn kind_after_move(current: ItemKind, category: ItemKind) -> ItemKind {
        let imaging = |k: ItemKind| matches!(k, ItemKind::Jingle | ItemKind::Id | ItemKind::Sweeper);
        if !comparable(current) || !comparable(category) || (imaging(current) && imaging(category)) {
            current
        } else {
            category
        }
    }
}

record! {
    /// Ajouter des elements a une categorie secondaire, ou les en retirer, sans les deplacer (contrat 1.33, complement ADR-0006 du 2026-11-17). `remove`
    /// faux : ils entrent dans `category_id` en plus de leur categorie principale ; vrai : ils en sortent (jamais de leur categorie principale).
    pub struct MediaCategoryMembershipRequest {
        pub ids: Vec<i64>,
        pub category_id: i32,
        pub remove: bool,
    }
}

record! {
    /// Un element que le serveur n'ajoute pas a la categorie ou n'en retire pas : son libelle (« Artiste — Titre ») et la raison, ecrite pour l'operateur.
    pub struct MediaCategoryRefusalDto {
        pub id: i64,
        pub label: String,
        pub reason: String,
    }
}

record! {
    /// Resultat d'un ajout ou d'un retrait. `changed` : elements entres dans la categorie (ou sortis) ; `unchanged` : deja dedans
    /// (ou deja dehors) ; `ignored` : inconnus de cette station ; `refused` : refus nommes (categorie principale, nature).
    /// `changed_ids` : les elements reellement entres (ou sortis) par cette demande ; un poste annule exactement ceux-la.
    pub struct MediaCategoryMembershipResultDto {
        pub changed: i32,
        pub unchanged: i32,
        pub ignored: i32,
        pub refused: Vec<MediaCategoryRefusalDto>,
        pub changed_ids: Option<Vec<i64>>,
    }
}

/// Regles et phrases communes des categories secondaires (serveur, poste, demonstration ; contrat 1.33, complement ADR-0006 du 2026-11-17). Un titre a une
/// categorie principale (`MediaItemDto::category_id` : elle le range, ses regles de categorie et ses plafonds s'appliquent) et des categories secondaires
/// qui le tirent aussi. Les separations (piste, titre, artiste, album) se calculent sur le titre, jamais par categorie.
pub mod media_category_rules {
    use crate::media::{ItemKind, MediaCategoryMembershipResultDto, media_move_rules};

    /// Premier contrat mineur qui connait les categories secondaires : en dessous, le poste n'offre aucun des gestes et ne montre que la categorie principale.
    pub const FIRST_CONTRACT_MINOR: i32 = 33;
    /// Taille maximale d'une demande (une liste de resultats entiere, comme un deplacement).
    pub const MAX_ITEMS: i32 = media_move_rules::MAX_ITEMS;
    /// Refus d'un retrait : la categorie est la principale de l'element (on l'en sort en le deplacant).
    pub const REFUSED_PRIMARY: &str = "y est rangé en catégorie principale : déplacez-le pour l'en sortir.";
    /// Refus d'un ajout : la categorie est deja la principale de l'element.
    pub const REFUSED_ALREADY_PRIMARY: &str = "y est déjà rangé en catégorie principale.";
    /// Refus d'un ajout : l'element n'a pas de categorie principale.
    pub const REFUSED_NO_PRIMARY: &str = "n'a pas de catégorie principale : rangez-le d'abord.";
    /// Refus : la nature de l'element ne va pas avec celle de la categorie.
    pub const REFUSED_KIND: &str = "n'est pas de la même nature que cette catégorie.";

    /// Un element peut-il appartenir aussi a une categorie de cette nature ? Seulement si un deplacement vers elle ne changerait pas sa nature
    /// (`media_move_rules::kind_after_move`) et entre natures comparables : un titre de musique n'entre pas dans une categorie de jingles, un flux,
    /// une commande, un voice track ou un montage d'extraits n'entrent dans aucune categorie secondaire.
    pub fn can_also_belong(item: ItemKind, category: ItemKind) -> bool {
        media_move_rules::comparable(item)
            && media_move_rules::comparable(category)
            && media_move_rules::kind_after_move(item, category) == item
    }

    /// Compte rendu pour la barre d'etat du poste : « « A — T » ajouté aussi à « Danse » », « 3 éléments retirés de « Danse » · 1 refusé : … ».
    pub fn summary(r: &MediaCategoryMembershipResultDto, category_name: &str, remove: bool, single_label: Option<&str>) -> String {
        let one = r.changed == 1;
        let verb = match (remove, one) {
            (true, true) => "retiré",
            (true, false) => "retirés",
            (false, true) => "ajouté aussi",
            (false, false) => "ajoutés aussi",
        };
        let place = if remove {
            format!("de « {category_name} »")
        } else {
            format!("à « {category_name} »")
        };
        let mut text = match (r.changed, single_label) {
            (0, _) if remove => format!("Rien n'a été retiré {place}"),
            (0, _) => format!("Rien n'a été ajouté {place}"),
            (1, Some(label)) => format!("« {label} » {verb} {place}"),
            (1, None) => format!("1 élément {verb} {place}"),
            (n, _) => format!("{n} éléments {verb} {place}"),
        };
        text += &match (r.unchanged, remove) {
            (..=0, _) => String::new(),
            (1, true) => " · 1 n'y était pas".to_owned(),
            (1, false) => " · 1 y était déjà".to_owned(),
            (n, true) => format!(" · {n} n'y étaient pas"),
            (n, false) => format!(" · {n} y étaient déjà"),
        };
        match r.refused.as_slice() {
            [] => {}
            [only] => text += &format!(" · « {} » {}", only.label, only.reason),
            [first, ..] => text += &format!(" · {} refusés, dont « {} » {}", r.refused.len(), first.label, first.reason),
        }
        text
    }
}

record! {
    /// Supprimer des elements de la mediatheque (contrat 1.24, complement ADR-0035 du 2026-11-07) : la fiche et son fichier audio, definitivement, en un seul
    /// geste. `confirmed` faux : le serveur n'ecrit rien et rend l'apercu (question a poser, refus, lignes des heures a venir touchees) ; seule
    /// une demande confirmee supprime.
    pub struct MediaDeleteRequest {
        pub ids: Vec<i64>,
        pub confirmed: bool,
    }
}

record! {
    /// Un element que le serveur ne supprime pas : son libelle (« Artiste — Titre ») et la raison, ecrite pour l'operateur.
    pub struct MediaDeleteRefusalDto {
        pub id: i64,
        pub label: String,
        pub reason: String,
    }
}

wire_enum! {
    /// Ce qu'il advient du fichier d'un element supprime.
    pub enum MediaFileOutcome {
        /// Fichier supprime du disque.
        Deleted = 0,
        /// Fichier deja absent : seule la fiche part.
        AlreadyMissing = 1,
        /// Une autre fiche (une autre station) lit le meme fichier : il reste.
        KeptShared = 2,
        /// Fichier hors des dossiers de la mediatheque (racines de scan, voice tracks) : jamais efface par le serveur, aucun scan ne le reprendra.
        KeptOutside = 3,
        /// Element sans fichier (flux, commande, extraits a venir).
        NoFile = 4,
        /// Fiche supprimee, fichier renomme a l'ecart (son effacement a echoue apres coup) : a effacer a la main, aucun scan ne le reprendra.
        SetAside = 5,
    }
}

record! {
    /// Un element supprime : libelle, chemin du fichier et ce qu'il en est advenu.
    pub struct MediaDeletedDto {
        pub id: i64,
        pub label: String,
        pub file_path: String,
        pub file: MediaFileOutcome,
    }
}

record! {
    /// Resultat d'une suppression. `applied` faux : apercu, rien n'est ecrit ; `confirm_question` et `confirm_detail`
    /// disent ce qui se passera (null si rien n'est supprimable : les refus disent pourquoi). `deletable` : elements que la demande confirmee
    /// supprimerait (apercu) ou a supprimes ; `ignored` : inconnus de cette station ; `future_lines` : lignes des heures a venir
    /// non chargees qui les programment ; `lines_replaced` : lignes remplacees par un nouveau tirage ; `lines_removed` : lignes
    /// retirees, emplacements voice track vides, voix posees retirees ; `notes` : le reste a savoir (fichier garde, copie d'un doublon).
    pub struct MediaDeleteResultDto {
        pub applied: bool,
        pub deletable: i32,
        pub ignored: i32,
        pub refused: Vec<MediaDeleteRefusalDto>,
        pub deleted: Vec<MediaDeletedDto>,
        pub future_lines: i32,
        pub lines_replaced: i32,
        pub lines_removed: i32,
        pub notes: Option<Vec<String>>,
        pub confirm_question: Option<String>,
        pub confirm_detail: Option<String>,
    }
}

/// Regles et phrases communes de la suppression (serveur, demonstration du poste).
pub mod media_delete_rules {
    use crate::media::{MediaDeleteRefusalDto, MediaDeleteResultDto, media_move_rules};

    /// Premier contrat mineur qui connait POST S/media/delete : en dessous, le poste met hors diffusion (l'ancienne corbeille) et le dit.
    pub const FIRST_CONTRACT_MINOR: i32 = 24;
    /// Taille maximale d'une demande (une liste de resultats entiere, comme un deplacement).
    pub const MAX_ITEMS: i32 = media_move_rules::MAX_ITEMS;

    /// « Artiste — Titre » (tiret cadratin, comme au poste), ou le titre seul.
    pub fn label(artist: Option<&str>, title: Option<&str>) -> String {
        let title = title.unwrap_or("").trim();
        match artist {
            Some(a) if !a.trim().is_empty() => format!("{} — {title}", a.trim()),
            _ => title.to_owned(),
        }
    }

    /// « Supprimer « Artiste — Titre » ? », « Supprimer ces 12 éléments ? ».
    pub fn question(count: i32, single_label: Option<&str>) -> String {
        match single_label {
            Some(label) if count == 1 => format!("Supprimer « {label} » ?"),
            _ => format!("Supprimer ces {count} éléments ?"),
        }
    }

    /// Ce que l'operateur doit savoir avant de confirmer : definitif, historique garde, heures a venir, refus, fichiers gardes.
    pub fn detail(count: i32, future_lines: i32, refused: &[MediaDeleteRefusalDto], files_kept: i32) -> String {
        let mut parts = vec![
            if count == 1 {
                "Suppression définitive : la fiche et son fichier audio disparaissent du serveur, rien ne pourra être annulé.".to_owned()
            } else {
                "Suppression définitive : les fiches et leurs fichiers audio disparaissent du serveur, rien ne pourra être annulé."
                    .to_owned()
            },
            "L'historique de diffusion et les relevés gardent le titre et l'artiste.".to_owned(),
        ];
        match future_lines {
            ..=0 => {}
            1 => parts.push("1 ligne des heures à venir sera remplacée par un nouveau tirage, ou retirée.".to_owned()),
            n => parts.push(format!(
                "{n} lignes des heures à venir seront remplacées par un nouveau tirage, ou retirées."
            )),
        }
        match files_kept {
            ..=0 => {}
            1 => parts.push("1 fichier sera gardé : il sert à une autre fiche ou il est hors de la médiathèque.".to_owned()),
            n => parts.push(format!(
                "{n} fichiers seront gardés : ils servent à d'autres fiches ou ils sont hors de la médiathèque."
            )),
        }
        if !refused.is_empty() {
            let head = if refused.len() == 1 {
                "Non supprimé : ".to_owned()
            } else {
                format!("{} éléments ne seront pas supprimés : ", refused.len())
            };
            let named: Vec<String> = refused.iter().take(5).map(|r| format!("« {} » {}", r.label, r.reason)).collect();
            let more = if refused.len() > 5 {
                format!(" ; et {} autre(s)", refused.len() - 5)
            } else {
                String::new()
            };
            parts.push(format!("{head}{}{more}.", named.join(" ; ")));
        }
        parts.join(" ")
    }

    /// Compte rendu d'une suppression appliquee, pour la barre d'etat du poste : « « A — T » supprimé », « 12 éléments supprimés · 1 refusé : … ».
    pub fn summary(r: &MediaDeleteResultDto) -> String {
        let mut text = match r.deleted.as_slice() {
            [] => "Rien n'a été supprimé".to_owned(),
            [only] => format!("« {} » supprimé", only.label),
            all => format!("{} éléments supprimés", all.len()),
        };
        if r.lines_replaced + r.lines_removed > 0 {
            let plural = |n: i32| if n > 1 { "s" } else { "" };
            let mut hours = Vec::new();
            if r.lines_replaced > 0 {
                hours.push(format!("{} remplacée{}", r.lines_replaced, plural(r.lines_replaced)));
            }
            if r.lines_removed > 0 {
                hours.push(format!("{} retirée{}", r.lines_removed, plural(r.lines_removed)));
            }
            text += &format!(" · heures à venir : {}", hours.join(", "));
        }
        match r.refused.as_slice() {
            [] => {}
            [only] => text += &format!(" · « {} » {}", only.label, only.reason),
            [first, ..] => text += &format!(" · {} refusés, dont « {} » {}", r.refused.len(), first.label, first.reason),
        }
        if let Some(note) = r.notes.as_ref().and_then(|n| n.first()) {
            text += " · ";
            text += note;
        }
        text
    }
}

record! {
    pub struct ScanRunDto {
        pub id: i64,
        pub station_id: i32,
        pub started_at: DateTime,
        pub finished_at: Option<DateTime>,
        pub files_seen: i32,
        pub added: i32,
        pub updated: i32,
        pub missing: i32,
        pub duplicates: i32,
        pub errors: i32,
    }
}

record! {
    /// Criteres de recherche instantanee.
    pub struct MediaSearchRequest {
        pub station_id: i32,
        pub text: Option<String>,
        pub kind: Option<ItemKind>,
        pub category_id: Option<i32>,
        pub virtual_folder_id: Option<i32>,
        pub year_from: Option<i32>,
        pub year_to: Option<i32>,
        pub bpm_from: Option<i32>,
        pub bpm_to: Option<i32>,
        pub language: Option<String>,
        pub mood: Option<String>,
        pub include_missing: bool,
        pub include_expired: bool,
        pub order_by: Option<String>,
        pub descending: bool,
        pub skip: i32,
        pub take: i32 = 200,
        /// Filtre special : null = diffusables (present, actif, dans sa periode) ; missing, disabled, expired, recent (ajoutes depuis 7 jours), all.
        pub filter: Option<String>,
        /// Plusieurs categories (une categorie et ses sous-categories, navigateur de mediatheque) ; remplace CategoryId quand il est pose.
        pub category_ids: Option<Vec<i32>>,
        /// Contrat 1.33 : le filtre de categorie retient aussi les titres qui y sont en categorie secondaire.
        pub include_secondary: bool,
    }
}

// ---------------------------------------------------------------------------
// Navigateur de mediatheque (client) : arbre, pages, fiche, historique, mise a jour
// ---------------------------------------------------------------------------

record! {
    /// Un noeud de l'arbre de navigation : categorie, dossier virtuel, type ou filtre special (« missing », « disabled », « expired », « recent »).
    /// SecondaryCount (contrat 1.33) : titres d'autres categories qui sont aussi dans celle-ci (sous-categories comprises), en plus de Count ; 0 hors categories.
    pub struct MediaTreeNodeDto {
        pub key: String,
        pub parent_key: Option<String>,
        pub label: String,
        pub count: i32,
        pub category_id: Option<i32>,
        pub folder_id: Option<i32>,
        pub kind: Option<ItemKind>,
        pub filter: Option<String>,
        pub color: Option<String>,
        pub secondary_count: i32,
    }
}

record! {
    pub struct MediaTreeDto {
        pub station_id: i32,
        pub total: i32,
        pub nodes: Vec<MediaTreeNodeDto>,
    }
}

record! {
    /// Criteres d'une page de mediatheque tels qu'envoyes par le client ; Filter : null (presents et actifs, quelle que soit leur periode de diffusion, comme les compteurs de l'arbre),
    /// missing, disabled (hors diffusion, fichier present), expired, recent, trash (toutes les fiches hors diffusion : l'ancienne corbeille, fichier present ou non), all.
    /// IncludeSecondary (contrat 1.33) : une page de categorie montre aussi les titres qui y sont en categorie secondaire ; faux (postes plus anciens) : la categorie principale seule.
    pub struct MediaQueryDto {
        pub text: Option<String>,
        pub kind: Option<ItemKind>,
        pub category_id: Option<i32>,
        pub folder_id: Option<i32>,
        pub filter: Option<String>,
        pub order_by: Option<String>,
        pub descending: bool,
        pub skip: i32,
        pub take: i32 = 200,
        pub include_secondary: bool,
    }
}

record! {
    pub struct MediaPageDto {
        pub total: i32,
        pub skip: i32,
        pub items: Vec<MediaItemDto>,
    }
}

record! {
    pub struct MediaHistoryEntryDto {
        pub started_at_utc: DateTime,
        pub ended_at_utc: Option<DateTime>,
        pub played_ms: i32,
        pub source: String,
        pub holder_name: String,
        pub note: Option<String>,
    }
}

record! {
    pub struct MediaHistoryDto {
        pub media_item_id: i64,
        pub play_count: i32,
        pub last_played_at_utc: Option<DateTime>,
        pub last7_days: i32,
        pub last30_days: i32,
        pub entries: Vec<MediaHistoryEntryDto>,
    }
}

record! {
    /// Fiche complete d'un element (onglets Général, Fichier, Lecture, Programmation, Historique).
    pub struct MediaDetailDto {
        pub id: i64,
        pub station_id: i32,
        pub kind: ItemKind,
        pub category_id: Option<i32>,
        pub category_name: Option<String>,
        pub title: String,
        pub artist: String,
        pub album: Option<String>,
        pub album_artist: Option<String>,
        pub year: Option<i32>,
        pub genre: Option<String>,
        pub label: Option<String>,
        pub publisher: Option<String>,
        pub author: Option<String>,
        pub composer: Option<String>,
        pub isrc: Option<String>,
        pub language: Option<String>,
        pub bpm: Option<i32>,
        pub mood: Option<String>,
        pub energy: Option<i32>,
        pub comment: Option<String>,
        pub is_enabled: bool,
        pub is_missing: bool,
        pub start_date: Option<DateTime>,
        pub end_date: Option<DateTime>,
        pub daypart_hours_mask: i32,
        pub daypart_days_mask: i32,
        pub gain_override_db: Option<f64>,
        pub file_path: String,
        pub file_size: i64,
        pub duration_ms: i32,
        pub sample_rate: Option<i32>,
        pub channels: Option<i32>,
        pub bitrate_kbps: Option<i32>,
        pub codec: Option<String>,
        pub loudness_lufs: Option<f64>,
        pub loudness_range_lu: Option<f64>,
        pub true_peak_dbtp: Option<f64>,
        pub replay_gain_db: Option<f64>,
        pub analyzed_at: Option<DateTime>,
        pub cues: CuePointsDto,
        pub added_at: DateTime,
        pub updated_at: DateTime,
        pub last_played_at: Option<DateTime>,
        pub play_count: i32,
        pub folders: Vec<String>,
        /// Masque de diffusion de 168 h (ADR-0028), voir WeekMasks ; null = aucune restriction (les anciens masques heures × jours s'appliquent alors).
        pub week_mask: Option<String>,
        /// Categories secondaires (contrat 1.33) dans l'ordre de leur ajout ; null : serveur plus ancien. Jamais modifiees par PUT S/media/{id} : voir POST S/media/categories.
        pub secondary_category_ids: Option<Vec<i32>>,
    }
}

record! {
    /// Champs modifiables d'une fiche (role Programmer). Le fichier, l'analyse et les marqueurs ne passent pas par ici.
    pub struct MediaUpdateRequest {
        pub title: String,
        pub artist: String,
        pub album: Option<String>,
        pub album_artist: Option<String>,
        pub year: Option<i32>,
        pub genre: Option<String>,
        pub label: Option<String>,
        pub publisher: Option<String>,
        pub author: Option<String>,
        pub composer: Option<String>,
        pub isrc: Option<String>,
        pub language: Option<String>,
        pub bpm: Option<i32>,
        pub mood: Option<String>,
        pub energy: Option<i32>,
        pub comment: Option<String>,
        pub kind: ItemKind,
        pub category_id: Option<i32>,
        pub is_enabled: bool,
        pub start_date: Option<DateTime>,
        pub end_date: Option<DateTime>,
        pub daypart_hours_mask: i32,
        pub daypart_days_mask: i32,
        pub gain_override_db: Option<f64>,
        pub week_mask: Option<String>,
    }
}

/// Masque de diffusion hebdomadaire de 168 cases (ADR-0028) : le caractere d × 24 + h vaut '1' si l'element est diffusable
/// le jour d (System.DayOfWeek, 0 = dimanche) a l'heure locale h. Null = aucune restriction. Prioritaire sur les anciens masques
/// heures × jours quand il existe.
pub mod week_masks {

    pub const LENGTH: i32 = 168;

    /// Toutes les cases à 1.
    pub fn full() -> String {
        "1".repeat(LENGTH as usize)
    }

    /// Case d'un jour (0 dimanche … 6 samedi) et d'une heure.
    pub const fn index(day_of_week: i32, hour: i32) -> usize {
        (day_of_week * 24 + hour) as usize
    }

    pub fn is_valid(mask: Option<&str>) -> bool {
        mask.is_none_or(|m| m.len() == LENGTH as usize && m.bytes().all(|c| matches!(c, b'0' | b'1')))
    }

    /// Null si vide ou tout a 1 (aucune restriction) ; sinon le masque tel quel.
    pub fn normalize(mask: Option<&str>) -> Option<&str> {
        mask.filter(|m| !m.bytes().all(|c| c == b'1'))
    }

    /// Un masque d'une autre longueur que [`LENGTH`] ne restreint rien.
    fn usable(mask: Option<&str>) -> Option<Vec<char>> {
        mask.map(|m| m.chars().collect::<Vec<char>>())
            .filter(|m| m.len() == LENGTH as usize)
    }

    pub fn is_allowed(mask: Option<&str>, day_of_week: i32, hour: i32) -> bool {
        usable(mask).is_none_or(|m| m[index(day_of_week, hour)] == '1')
    }

    pub fn count(mask: Option<&str>) -> i32 {
        usable(mask).map_or(LENGTH, |m| m.iter().filter(|c| **c == '1').count() as i32)
    }

    /// Equivalent 168 cases des anciens masques heures × jours (0 = tout).
    pub fn from_legacy(hours_mask: i32, days_mask: i32) -> String {
        let on = |mask: i32, bit: i32| mask == 0 || mask & (1 << bit) != 0;
        (0..7)
            .flat_map(|d| (0..24).map(move |h| if on(hours_mask, h) && on(days_mask, d) { '1' } else { '0' }))
            .collect()
    }

    pub fn set(mask: Option<&str>, day_of_week: i32, hour: i32, allowed: bool) -> String {
        let mut chars = usable(mask).unwrap_or_else(|| full().chars().collect());
        chars[index(day_of_week, hour)] = if allowed { '1' } else { '0' };
        chars.into_iter().collect()
    }
}

record! {
    /// Ajout d'un fichier depuis un poste vers le stockage du serveur (ADR-0035) : parametres passes en requete, le corps HTTP est le fichier brut
    /// (application/octet-stream). Le serveur range le fichier dans la racine de scan de la categorie (sinon de sa famille), l'analyse et cree la fiche.
    /// KeepFileTags : garder titre / artiste / album des tags du fichier ; sinon Title / Artist fournis font foi (les tags restent la source pour le reste).
    pub struct MediaUploadRequest {
        pub category_id: i32,
        pub file_name: String,
        pub length: i64,
        pub keep_file_tags: bool = true,
        pub title: Option<String>,
        pub artist: Option<String>,
    }
}

record! {
    /// Resultat d'un ajout : la fiche (existante si le contenu etait deja present : Created = false), le chemin range, un avertissement eventuel.
    pub struct MediaUploadResultDto {
        pub item: MediaDetailDto,
        pub created: bool,
        pub stored_path: String,
        pub warning: Option<String>,
    }
}
