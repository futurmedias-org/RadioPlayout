namespace Radio.Contracts;

/// <summary>Version du contrat d'API. Un client d'une version majeure differente est refuse a la connexion.</summary>
public static class ContractVersion
{
    public const int Major = 1;
    /// <summary>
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
    /// </summary>
    public const int Minor = 39;
    public static string Full => $"{Major}.{Minor}";
}

/// <summary>Nature d'un element de mediatheque ou de playlist.</summary>
public enum ItemKind
{
    Music = 0,
    Jingle = 1,
    Id = 2,
    Sweeper = 3,
    Ad = 4,
    News = 5,
    Voicetrack = 6,
    Bed = 7,
    /// <summary>« Extraits à venir » : montage des hooks des prochains titres, rendu a la volee par l'automation (ADR-0029).</summary>
    Hook = 8,
    /// <summary>« Flux » : une URL (Icecast, HTTP, SRT…) relayee par FFmpeg, duree nominale, repli sur la suite si le flux tombe (ADR-0030).</summary>
    Stream = 9,
    /// <summary>« Commande » : une liste d'actions executee comme une ligne de playlist, sans prendre l'antenne ni de temps de backtiming (ADR-0030).</summary>
    Command = 10,
    Other = 99,
}

public enum ScanState { Idle = 0, Running = 1, Failed = 2 }

/// <summary>Marqueurs de montage effectifs d'un element (manuel prioritaire sur automatique). Millisecondes depuis le debut du fichier.</summary>
public sealed record CuePointsDto(
    int CueInMs,
    int? CueOutMs,
    int? IntroEndMs,
    int? OutroStartMs,
    int? SegueMs,
    int? FadeInMs,
    int? FadeOutMs,
    float GainDb,
    // Contrat 1.1 : marqueurs etendus (ajouts compatibles, ignores par un client 1.0).
    /// <summary>Deuxieme et troisieme points de parole dans l'intro (apres IntroEndMs).</summary>
    int? Intro2Ms = null,
    int? Intro3Ms = null,
    /// <summary>Extrait « hook » pour les teasers : debut, fondu de sortie (duree ms), fin.</summary>
    int? HookInMs = null,
    int? HookFadeMs = null,
    int? HookOutMs = null,
    /// <summary>Boucle (tapis, beds) : le player revient a LoopIn en atteignant LoopOut, jusqu'a l'enchainement.</summary>
    int? LoopInMs = null,
    int? LoopOutMs = null,
    /// <summary>Ancre : le point du fichier qui doit tomber sur l'heure fixe (par defaut le cue-in).</summary>
    int? AnchorMs = null);

/// <summary>Resultat d'analyse audio d'un fichier (EBU R128 + detection de seuils).</summary>
public sealed record AudioAnalysisDto(
    int DurationMs,
    double IntegratedLufs,
    double LoudnessRangeLu,
    double TruePeakDbtp,
    double SamplePeakDbfs,
    double ReplayGainDb,
    int CueInMs,
    int CueOutMs,
    int? SegueMs,
    int? OutroStartMs,
    int? FadeInEndMs,
    double SilenceThresholdDbfs,
    int? HookInMs = null,
    int? HookOutMs = null);

/// <summary>Element de mediatheque tel qu'expose aux clients.</summary>
public sealed record MediaItemDto(
    long Id,
    int StationId,
    ItemKind Kind,
    int? CategoryId,
    string Title,
    string Artist,
    string? Album,
    int? Year,
    int DurationMs,
    CuePointsDto Cues,
    double? LoudnessLufs,
    string FilePath,
    bool IsMissing,
    DateTime AddedAt,
    DateTime? LastPlayedAt,
    int PlayCount,
    DateTime? StartDate,
    DateTime? EndDate,
    /// <summary>Categories secondaires (contrat 1.33, <see cref="MediaCategoryRules"/>) : vide si aucune ; null : serveur plus ancien.</summary>
    IReadOnlyList<int>? SecondaryCategoryIds = null);

public sealed record StationDto(int Id, string Code, string Name, string TimeZone);

/// <summary>
/// Une categorie de la mediatheque. DeleteBlockers (contrat 1.25) : ce qui empeche aujourd'hui de la supprimer (elements ranges dedans,
/// sous-categories, horloges, sequences, racine de scan), memes phrases que l'administration web ; vide : elle peut partir ; null : serveur de
/// moins de 1.25, qui ne sait pas supprimer une categorie par l'API.
/// </summary>
public sealed record CategoryDto(int Id, int StationId, string Code, string Name, ItemKind Kind, string? Color, int? ParentId, IReadOnlyList<string>? DeleteBlockers = null);

public sealed record VirtualFolderDto(int Id, int StationId, int? ParentId, string Name, string Path);

/// <summary>Creer un dossier virtuel (contrat 1.19) : a la racine, ou sous <paramref name="ParentId"/>.</summary>
public sealed record VirtualFolderCreateRequest(string Name, int? ParentId = null);

/// <summary>
/// Deplacer un dossier virtuel (contrat 1.36) : sous <paramref name="ParentId"/>, ou a la racine (null). Ses sous-dossiers et ses elements le suivent.
/// <paramref name="Confirmed"/> faux : si le deplacement change ce que tire une horloge ou une sequence, rien n'est ecrit et la reponse porte la question.
/// </summary>
public sealed record VirtualFolderMoveRequest(int? ParentId, bool Confirmed = false);

/// <summary>
/// Reponse d'un deplacement de dossier (contrat 1.36). <paramref name="Applied"/> faux : rien n'est ecrit, <paramref name="ConfirmQuestion"/> et
/// <paramref name="ConfirmDetail"/> sont a poser, puis la demande se renvoie avec Confirmed. Vrai : <paramref name="Folder"/> est le dossier a sa nouvelle place.
/// </summary>
public sealed record VirtualFolderMoveResultDto(bool Applied, VirtualFolderDto? Folder, string? ConfirmQuestion = null, string? ConfirmDetail = null);

/// <summary>Deplacer un dossier virtuel (contrat 1.36) : regles communes au serveur, au poste et a la demonstration.</summary>
public static class VirtualFolderMoveRules
{
    /// <summary>Premier contrat mineur qui connait POST S/media/folders/{id}/move : en dessous, le poste ne propose pas le geste.</summary>
    public const int FirstContractMinor = 36;

    /// <summary>Phrase du refus : un dossier ne va ni dans lui-meme ni dans un de ses sous-dossiers.</summary>
    public static string IntoItself(string name) => $"Le dossier « {name} » ne peut pas aller dans lui-même ni dans un de ses sous-dossiers.";

    /// <summary>
    /// Vrai si <paramref name="parentId"/> est <paramref name="folderId"/> ou un de ses descendants ; <paramref name="parentOf"/> rend le parent d'un dossier
    /// (null a la racine ou s'il est inconnu). Une boucle de parents deja en base arrete la remontee.
    /// </summary>
    public static bool IsInsideItself(int folderId, int? parentId, Func<int, int?> parentOf)
    {
        var seen = new HashSet<int>();
        for (int? p = parentId; p is { } id && seen.Add(id); p = parentOf(id))
            if (id == folderId) return true;
        return false;
    }
}

/// <summary>
/// Ranger des elements sans toucher a leurs fichiers (contrat 1.19). <paramref name="CategoryId"/> : nouvelle categorie (unique par element).
/// <paramref name="FolderId"/> : dossier virtuel ou ils entrent (appartenance). <paramref name="FromFolderId"/> : dossier virtuel qu'ils quittent ;
/// seul, il les en retire ; avec <paramref name="FolderId"/>, c'est un deplacement d'un dossier a l'autre. <paramref name="Confirmed"/> faux : le
/// serveur peut repondre <see cref="MediaMoveResultDto.Applied"/> faux avec la question a poser, sans rien ecrire.
/// </summary>
public sealed record MediaMoveRequest(IReadOnlyList<long> Ids, int? CategoryId = null, int? FolderId = null, int? FromFolderId = null, bool Confirmed = false);

/// <summary>Etat d'avant un changement de categorie : ces elements avaient cette categorie et cette nature.</summary>
public sealed record MediaMoveUndoGroupDto(int? CategoryId, ItemKind Kind, IReadOnlyList<long> Ids);

/// <summary>
/// De quoi defaire un deplacement, rendu par le serveur et renvoye tel quel a POST S/media/move/undo : les categories d'avant, les elements entres
/// dans <paramref name="FolderId"/> (ils en ressortent), ceux sortis de <paramref name="FromFolderId"/> (ils y reviennent).
/// </summary>
public sealed record MediaMoveUndoDto(IReadOnlyList<MediaMoveUndoGroupDto> Categories, int? FolderId, IReadOnlyList<long> FolderAdded, int? FromFolderId, IReadOnlyList<long> FolderRemoved,
    /// <summary>Contrat 1.33 : elements pour qui la categorie de destination <paramref name="SecondaryCategoryId"/> etait secondaire avant d'en devenir la principale ; l'annulation la leur rend.</summary>
    int? SecondaryCategoryId = null, IReadOnlyList<long>? WasSecondary = null);

/// <summary>
/// Resultat d'un deplacement. <paramref name="Applied"/> faux : rien n'est ecrit, le serveur demande confirmation (<paramref name="ConfirmQuestion"/>,
/// <paramref name="ConfirmDetail"/>) ; il faut renvoyer la demande avec Confirmed. <paramref name="Moved"/> : elements dont le classement a change ;
/// <paramref name="Unchanged"/> : deja a destination ; <paramref name="Ignored"/> : inconnus de cette station ; <paramref name="KindChanged"/> : elements
/// dont la nature a suivi la categorie (<see cref="MediaMoveRules.KindAfterMove"/>) ; <paramref name="Undo"/> : null si rien n'a change.
/// </summary>
/// <paramref name="SecondaryRemoved"/> (contrat 1.33) : categories secondaires retirees parce que la nature nouvelle ne les admet plus (<see cref="MediaCategoryRules.CanAlsoBelong"/>) ;
/// l'annulation ne les rend pas.
public sealed record MediaMoveResultDto(bool Applied, int Moved, int Unchanged, int Ignored, int KindChanged = 0, string? ConfirmQuestion = null, string? ConfirmDetail = null, MediaMoveUndoDto? Undo = null,
    int SecondaryRemoved = 0);

/// <summary>Regles communes du deplacement (serveur, demonstration du poste).</summary>
public static class MediaMoveRules
{
    /// <summary>A partir de ce nombre d'elements, un deplacement qui touche la rotation se confirme : ce n'est plus un geste courant.</summary>
    public const int ConfirmThreshold = 50;
    /// <summary>Taille maximale d'une demande (une liste de resultats entiere : 10 000 lignes au plus au poste).</summary>
    public const int MaxItems = 10_000;

    /// <summary>
    /// Nature d'un element apres un changement de categorie : elle suit la categorie entre natures comparables (musique, habillage, pub, info, tapis),
    /// comme un ajout de fichier. Jamais pour un voice track, un flux, une commande ou un montage d'extraits (un fichier
    /// de musique ne devient pas une liste d'actions), ni vers une categorie de nature « autre » ; dans l'habillage, un jingle, un identifiant et un
    /// sweeper restent ce qu'ils sont.
    /// </summary>
    public static ItemKind KindAfterMove(ItemKind current, ItemKind category)
    {
        static bool Comparable(ItemKind k) => k is ItemKind.Music or ItemKind.Jingle or ItemKind.Id or ItemKind.Sweeper or ItemKind.Ad or ItemKind.News or ItemKind.Bed;
        static bool Imaging(ItemKind k) => k is ItemKind.Jingle or ItemKind.Id or ItemKind.Sweeper;
        if (!Comparable(current) || !Comparable(category)) return current;
        return Imaging(current) && Imaging(category) ? current : category;
    }
}

/// <summary>
/// Ajouter des elements a une categorie secondaire, ou les en retirer, sans les deplacer (contrat 1.33, complement ADR-0006 du 2026-11-17). <paramref name="Remove"/>
/// faux : ils entrent dans <paramref name="CategoryId"/> en plus de leur categorie principale ; vrai : ils en sortent (jamais de leur categorie principale).
/// </summary>
public sealed record MediaCategoryMembershipRequest(IReadOnlyList<long> Ids, int CategoryId, bool Remove = false);

/// <summary>Un element que le serveur n'ajoute pas a la categorie ou n'en retire pas : son libelle (« Artiste — Titre ») et la raison, ecrite pour l'operateur.</summary>
public sealed record MediaCategoryRefusalDto(long Id, string Label, string Reason);

/// <summary>
/// Resultat d'un ajout ou d'un retrait. <paramref name="Changed"/> : elements entres dans la categorie (ou sortis) ; <paramref name="Unchanged"/> : deja dedans
/// (ou deja dehors) ; <paramref name="Ignored"/> : inconnus de cette station ; <paramref name="Refused"/> : refus nommes (categorie principale, nature).
/// </summary>
/// <paramref name="ChangedIds"/> : les elements reellement entres (ou sortis) par cette demande ; un poste annule exactement ceux-la.
public sealed record MediaCategoryMembershipResultDto(int Changed, int Unchanged, int Ignored, IReadOnlyList<MediaCategoryRefusalDto> Refused, IReadOnlyList<long>? ChangedIds = null);

/// <summary>
/// Regles et phrases communes des categories secondaires (serveur, poste, demonstration ; contrat 1.33, complement ADR-0006 du 2026-11-17). Un titre a une
/// categorie principale (<see cref="MediaItemDto.CategoryId"/> : elle le range, ses regles de categorie et ses plafonds s'appliquent) et des categories secondaires
/// qui le tirent aussi. Les separations (piste, titre, artiste, album) se calculent sur le titre, jamais par categorie.
/// </summary>
public static class MediaCategoryRules
{
    /// <summary>Premier contrat mineur qui connait les categories secondaires : en dessous, le poste n'offre aucun des gestes et ne montre que la categorie principale.</summary>
    public const int FirstContractMinor = 33;
    /// <summary>Taille maximale d'une demande (une liste de resultats entiere, comme un deplacement).</summary>
    public const int MaxItems = MediaMoveRules.MaxItems;

    /// <summary>
    /// Un element peut-il appartenir aussi a une categorie de cette nature ? Seulement si un deplacement vers elle ne changerait pas sa nature
    /// (<see cref="MediaMoveRules.KindAfterMove"/>) et entre natures comparables : un titre de musique n'entre pas dans une categorie de jingles, un flux,
    /// une commande, un voice track ou un montage d'extraits n'entrent dans aucune categorie secondaire.
    /// </summary>
    public static bool CanAlsoBelong(ItemKind item, ItemKind category)
    {
        static bool Comparable(ItemKind k) => k is ItemKind.Music or ItemKind.Jingle or ItemKind.Id or ItemKind.Sweeper or ItemKind.Ad or ItemKind.News or ItemKind.Bed;
        return Comparable(item) && Comparable(category) && MediaMoveRules.KindAfterMove(item, category) == item;
    }

    /// <summary>Refus d'un retrait : la categorie est la principale de l'element (on l'en sort en le deplacant).</summary>
    public const string RefusedPrimary = "y est rangé en catégorie principale : déplacez-le pour l'en sortir.";
    /// <summary>Refus d'un ajout : la categorie est deja la principale de l'element.</summary>
    public const string RefusedAlreadyPrimary = "y est déjà rangé en catégorie principale.";
    /// <summary>Refus d'un ajout : l'element n'a pas de categorie principale.</summary>
    public const string RefusedNoPrimary = "n'a pas de catégorie principale : rangez-le d'abord.";
    /// <summary>Refus : la nature de l'element ne va pas avec celle de la categorie.</summary>
    public const string RefusedKind = "n'est pas de la même nature que cette catégorie.";

    /// <summary>Compte rendu pour la barre d'etat du poste : « « A — T » ajouté aussi à « Danse » », « 3 éléments retirés de « Danse » · 1 refusé : … ».</summary>
    public static string Summary(MediaCategoryMembershipResultDto r, string categoryName, bool remove, string? singleLabel)
    {
        bool one = r.Changed == 1;
        string verb = remove ? (one ? "retiré" : "retirés") : (one ? "ajouté aussi" : "ajoutés aussi");
        string where = remove ? $"de « {categoryName} »" : $"à « {categoryName} »";
        string text = r.Changed == 0
            ? (remove ? $"Rien n'a été retiré de « {categoryName} »" : $"Rien n'a été ajouté à « {categoryName} »")
            : one && singleLabel is not null ? $"« {singleLabel} » {verb} {where}" : one ? $"1 élément {verb} {where}" : $"{r.Changed} éléments {verb} {where}";
        if (r.Unchanged > 0) text += r.Unchanged == 1 ? (remove ? " · 1 n'y était pas" : " · 1 y était déjà") : (remove ? $" · {r.Unchanged} n'y étaient pas" : $" · {r.Unchanged} y étaient déjà");
        if (r.Refused.Count > 0)
            text += r.Refused.Count == 1 ? $" · « {r.Refused[0].Label} » {r.Refused[0].Reason}" : $" · {r.Refused.Count} refusés, dont « {r.Refused[0].Label} » {r.Refused[0].Reason}";
        return text;
    }
}

/// <summary>
/// Supprimer des elements de la mediatheque (contrat 1.24, complement ADR-0035 du 2026-11-07) : la fiche et son fichier audio, definitivement, en un seul
/// geste. <paramref name="Confirmed"/> faux : le serveur n'ecrit rien et rend l'apercu (question a poser, refus, lignes des heures a venir touchees) ; seule
/// une demande confirmee supprime.
/// </summary>
public sealed record MediaDeleteRequest(IReadOnlyList<long> Ids, bool Confirmed = false);

/// <summary>Un element que le serveur ne supprime pas : son libelle (« Artiste — Titre ») et la raison, ecrite pour l'operateur.</summary>
public sealed record MediaDeleteRefusalDto(long Id, string Label, string Reason);

/// <summary>Ce qu'il advient du fichier d'un element supprime.</summary>
public enum MediaFileOutcome
{
    /// <summary>Fichier supprime du disque.</summary>
    Deleted = 0,
    /// <summary>Fichier deja absent : seule la fiche part.</summary>
    AlreadyMissing = 1,
    /// <summary>Une autre fiche (une autre station) lit le meme fichier : il reste.</summary>
    KeptShared = 2,
    /// <summary>Fichier hors des dossiers de la mediatheque (racines de scan, voice tracks) : jamais efface par le serveur, aucun scan ne le reprendra.</summary>
    KeptOutside = 3,
    /// <summary>Element sans fichier (flux, commande, extraits a venir).</summary>
    NoFile = 4,
    /// <summary>Fiche supprimee, fichier renomme a l'ecart (son effacement a echoue apres coup) : a effacer a la main, aucun scan ne le reprendra.</summary>
    SetAside = 5,
}

/// <summary>Un element supprime : libelle, chemin du fichier et ce qu'il en est advenu.</summary>
public sealed record MediaDeletedDto(long Id, string Label, string FilePath, MediaFileOutcome File);

/// <summary>
/// Resultat d'une suppression. <paramref name="Applied"/> faux : apercu, rien n'est ecrit ; <paramref name="ConfirmQuestion"/> et <paramref name="ConfirmDetail"/>
/// disent ce qui se passera (null si rien n'est supprimable : les refus disent pourquoi). <paramref name="Deletable"/> : elements que la demande confirmee
/// supprimerait (apercu) ou a supprimes ; <paramref name="Ignored"/> : inconnus de cette station ; <paramref name="FutureLines"/> : lignes des heures a venir
/// non chargees qui les programment ; <paramref name="LinesReplaced"/> : lignes remplacees par un nouveau tirage ; <paramref name="LinesRemoved"/> : lignes
/// retirees, emplacements voice track vides, voix posees retirees ; <paramref name="Notes"/> : le reste a savoir (fichier garde, copie d'un doublon).
/// </summary>
public sealed record MediaDeleteResultDto(bool Applied, int Deletable, int Ignored, IReadOnlyList<MediaDeleteRefusalDto> Refused, IReadOnlyList<MediaDeletedDto> Deleted,
    int FutureLines = 0, int LinesReplaced = 0, int LinesRemoved = 0, IReadOnlyList<string>? Notes = null, string? ConfirmQuestion = null, string? ConfirmDetail = null);

/// <summary>Regles et phrases communes de la suppression (serveur, demonstration du poste).</summary>
public static class MediaDeleteRules
{
    /// <summary>Premier contrat mineur qui connait POST S/media/delete : en dessous, le poste met hors diffusion (l'ancienne corbeille) et le dit.</summary>
    public const int FirstContractMinor = 24;
    /// <summary>Taille maximale d'une demande (une liste de resultats entiere, comme un deplacement).</summary>
    public const int MaxItems = MediaMoveRules.MaxItems;

    /// <summary>« Artiste — Titre » (tiret cadratin, comme au poste), ou le titre seul.</summary>
    public static string Label(string? artist, string? title)
        => string.IsNullOrWhiteSpace(artist) ? (title ?? "").Trim() : $"{artist.Trim()} — {(title ?? "").Trim()}";

    /// <summary>« Supprimer « Artiste — Titre » ? », « Supprimer ces 12 éléments ? ».</summary>
    public static string Question(int count, string? singleLabel)
        => count == 1 && singleLabel is not null ? $"Supprimer « {singleLabel} » ?" : $"Supprimer ces {count} éléments ?";

    /// <summary>Ce que l'operateur doit savoir avant de confirmer : definitif, historique garde, heures a venir, refus, fichiers gardes.</summary>
    public static string Detail(int count, int futureLines, IReadOnlyList<MediaDeleteRefusalDto> refused, int filesKept)
    {
        var parts = new List<string>
        {
            count == 1
                ? "Suppression définitive : la fiche et son fichier audio disparaissent du serveur, rien ne pourra être annulé."
                : "Suppression définitive : les fiches et leurs fichiers audio disparaissent du serveur, rien ne pourra être annulé.",
            "L'historique de diffusion et les relevés gardent le titre et l'artiste.",
        };
        if (futureLines > 0)
            parts.Add(futureLines == 1
                ? "1 ligne des heures à venir sera remplacée par un nouveau tirage, ou retirée."
                : $"{futureLines} lignes des heures à venir seront remplacées par un nouveau tirage, ou retirées.");
        if (filesKept > 0)
            parts.Add(filesKept == 1 ? "1 fichier sera gardé : il sert à une autre fiche ou il est hors de la médiathèque." : $"{filesKept} fichiers seront gardés : ils servent à d'autres fiches ou ils sont hors de la médiathèque.");
        if (refused.Count > 0)
            parts.Add((refused.Count == 1 ? "Non supprimé : " : $"{refused.Count} éléments ne seront pas supprimés : ")
                + string.Join(" ; ", refused.Take(5).Select(r => $"« {r.Label} » {r.Reason}")) + (refused.Count > 5 ? $" ; et {refused.Count - 5} autre(s)" : "") + ".");
        return string.Join(" ", parts);
    }

    /// <summary>Compte rendu d'une suppression appliquee, pour la barre d'etat du poste : « « A — T » supprimé », « 12 éléments supprimés · 1 refusé : … ».</summary>
    public static string Summary(MediaDeleteResultDto r)
    {
        int n = r.Deleted.Count;
        string text = n == 0 ? "Rien n'a été supprimé" : n == 1 ? $"« {r.Deleted[0].Label} » supprimé" : $"{n} éléments supprimés";
        if (r.LinesReplaced + r.LinesRemoved > 0)
        {
            var hours = new List<string>();
            if (r.LinesReplaced > 0) hours.Add($"{r.LinesReplaced} remplacée{(r.LinesReplaced > 1 ? "s" : "")}");
            if (r.LinesRemoved > 0) hours.Add($"{r.LinesRemoved} retirée{(r.LinesRemoved > 1 ? "s" : "")}");
            text += $" · heures à venir : {string.Join(", ", hours)}";
        }
        if (r.Refused.Count > 0)
            text += r.Refused.Count == 1 ? $" · « {r.Refused[0].Label} » {r.Refused[0].Reason}" : $" · {r.Refused.Count} refusés, dont « {r.Refused[0].Label} » {r.Refused[0].Reason}";
        if (r.Notes is { Count: > 0 } notes) text += " · " + notes[0];
        return text;
    }
}

public sealed record ScanRunDto(long Id, int StationId, DateTime StartedAt, DateTime? FinishedAt, int FilesSeen, int Added, int Updated, int Missing, int Duplicates, int Errors);

/// <summary>Criteres de recherche instantanee.</summary>
public sealed record MediaSearchRequest(
    int StationId,
    string? Text = null,
    ItemKind? Kind = null,
    int? CategoryId = null,
    int? VirtualFolderId = null,
    int? YearFrom = null,
    int? YearTo = null,
    int? BpmFrom = null,
    int? BpmTo = null,
    string? Language = null,
    string? Mood = null,
    bool IncludeMissing = false,
    bool IncludeExpired = false,
    string? OrderBy = null,
    bool Descending = false,
    int Skip = 0,
    int Take = 200,
    /// <summary>Filtre special : null = diffusables (present, actif, dans sa periode) ; missing, disabled, expired, recent (ajoutes depuis 7 jours), all.</summary>
    string? Filter = null,
    /// <summary>Plusieurs categories (une categorie et ses sous-categories, navigateur de mediatheque) ; remplace CategoryId quand il est pose.</summary>
    IReadOnlyCollection<int>? CategoryIds = null,
    /// <summary>Contrat 1.33 : le filtre de categorie retient aussi les titres qui y sont en categorie secondaire.</summary>
    bool IncludeSecondary = false);

// ---------------------------------------------------------------------------
// Navigateur de mediatheque (client) : arbre, pages, fiche, historique, mise a jour
// ---------------------------------------------------------------------------

/// <summary>Un noeud de l'arbre de navigation : categorie, dossier virtuel, type ou filtre special (« missing », « disabled », « expired », « recent »).</summary>
/// SecondaryCount (contrat 1.33) : titres d'autres categories qui sont aussi dans celle-ci (sous-categories comprises), en plus de Count ; 0 hors categories.
public sealed record MediaTreeNodeDto(string Key, string? ParentKey, string Label, int Count, int? CategoryId = null, int? FolderId = null, ItemKind? Kind = null, string? Filter = null, string? Color = null,
    int SecondaryCount = 0);

public sealed record MediaTreeDto(int StationId, int Total, IReadOnlyList<MediaTreeNodeDto> Nodes);

/// <summary>
/// Criteres d'une page de mediatheque tels qu'envoyes par le client ; Filter : null (presents et actifs, quelle que soit leur periode de diffusion, comme les compteurs de l'arbre),
/// missing, disabled (hors diffusion, fichier present), expired, recent, trash (toutes les fiches hors diffusion : l'ancienne corbeille, fichier present ou non), all.
/// </summary>
/// IncludeSecondary (contrat 1.33) : une page de categorie montre aussi les titres qui y sont en categorie secondaire ; faux (postes plus anciens) : la categorie principale seule.
public sealed record MediaQueryDto(string? Text = null, ItemKind? Kind = null, int? CategoryId = null, int? FolderId = null, string? Filter = null, string? OrderBy = null, bool Descending = false, int Skip = 0, int Take = 200,
    bool IncludeSecondary = false);

public sealed record MediaPageDto(int Total, int Skip, IReadOnlyList<MediaItemDto> Items);

public sealed record MediaHistoryEntryDto(DateTime StartedAtUtc, DateTime? EndedAtUtc, int PlayedMs, string Source, string HolderName, string? Note);

public sealed record MediaHistoryDto(long MediaItemId, int PlayCount, DateTime? LastPlayedAtUtc, int Last7Days, int Last30Days, IReadOnlyList<MediaHistoryEntryDto> Entries);

/// <summary>Fiche complete d'un element (onglets Général, Fichier, Lecture, Programmation, Historique).</summary>
public sealed record MediaDetailDto(
    long Id, int StationId, ItemKind Kind, int? CategoryId, string? CategoryName,
    string Title, string Artist, string? Album, string? AlbumArtist, int? Year, string? Genre, string? Label, string? Publisher,
    string? Author, string? Composer, string? Isrc, string? Language, int? Bpm, string? Mood, int? Energy, string? Comment,
    bool IsEnabled, bool IsMissing, DateTime? StartDate, DateTime? EndDate, int DaypartHoursMask, int DaypartDaysMask, double? GainOverrideDb,
    string FilePath, long FileSize, int DurationMs, int? SampleRate, int? Channels, int? BitrateKbps, string? Codec,
    double? LoudnessLufs, double? LoudnessRangeLu, double? TruePeakDbtp, double? ReplayGainDb, DateTime? AnalyzedAt,
    CuePointsDto Cues, DateTime AddedAt, DateTime UpdatedAt, DateTime? LastPlayedAt, int PlayCount, IReadOnlyList<string> Folders,
    /// <summary>Masque de diffusion de 168 h (ADR-0028), voir WeekMasks ; null = aucune restriction (les anciens masques heures × jours s'appliquent alors).</summary>
    string? WeekMask = null,
    /// <summary>Categories secondaires (contrat 1.33) dans l'ordre de leur ajout ; null : serveur plus ancien. Jamais modifiees par PUT S/media/{id} : voir POST S/media/categories.</summary>
    IReadOnlyList<int>? SecondaryCategoryIds = null);

/// <summary>Champs modifiables d'une fiche (role Programmer). Le fichier, l'analyse et les marqueurs ne passent pas par ici.</summary>
public sealed record MediaUpdateRequest(
    string Title, string Artist, string? Album, string? AlbumArtist, int? Year, string? Genre, string? Label, string? Publisher,
    string? Author, string? Composer, string? Isrc, string? Language, int? Bpm, string? Mood, int? Energy, string? Comment,
    ItemKind Kind, int? CategoryId, bool IsEnabled, DateTime? StartDate, DateTime? EndDate, int DaypartHoursMask, int DaypartDaysMask, double? GainOverrideDb, string? WeekMask = null);

/// <summary>
/// Masque de diffusion hebdomadaire de 168 cases (ADR-0028) : le caractere d × 24 + h vaut '1' si l'element est diffusable
/// le jour d (System.DayOfWeek, 0 = dimanche) a l'heure locale h. Null = aucune restriction. Prioritaire sur les anciens masques
/// heures × jours quand il existe.
/// </summary>
public static class WeekMasks
{
    public const int Length = 168;
    public static string Full => new('1', Length);
    public static int Index(DayOfWeek day, int hour) => (int)day * 24 + hour;
    public static bool IsValid(string? mask) => mask is null || (mask.Length == Length && mask.All(c => c is '0' or '1'));
    /// <summary>Null si vide ou tout a 1 (aucune restriction) ; sinon le masque tel quel.</summary>
    public static string? Normalize(string? mask) => string.IsNullOrEmpty(mask) || mask.All(c => c == '1') ? null : mask;
    public static bool IsAllowed(string? mask, DayOfWeek day, int hour) => mask is null || mask.Length != Length || mask[Index(day, hour)] == '1';
    public static int Count(string? mask) => mask is null || mask.Length != Length ? Length : mask.Count(c => c == '1');
    /// <summary>Equivalent 168 cases des anciens masques heures × jours (0 = tout).</summary>
    public static string FromLegacy(int hoursMask, int daysMask)
    {
        var chars = new char[Length];
        for (int d = 0; d < 7; d++)
            for (int h = 0; h < 24; h++)
                chars[d * 24 + h] = (hoursMask == 0 || (hoursMask & (1 << h)) != 0) && (daysMask == 0 || (daysMask & (1 << d)) != 0) ? '1' : '0';
        return new string(chars);
    }
    public static string Set(string? mask, DayOfWeek day, int hour, bool allowed)
    {
        var chars = (mask is { Length: Length } ? mask : Full).ToCharArray();
        chars[Index(day, hour)] = allowed ? '1' : '0';
        return new string(chars);
    }
}

/// <summary>
/// Ajout d'un fichier depuis un poste vers le stockage du serveur (ADR-0035) : parametres passes en requete, le corps HTTP est le fichier brut
/// (application/octet-stream). Le serveur range le fichier dans la racine de scan de la categorie (sinon de sa famille), l'analyse et cree la fiche.
/// KeepFileTags : garder titre / artiste / album des tags du fichier ; sinon Title / Artist fournis font foi (les tags restent la source pour le reste).
/// </summary>
public sealed record MediaUploadRequest(int CategoryId, string FileName, long Length, bool KeepFileTags = true, string? Title = null, string? Artist = null);

/// <summary>Resultat d'un ajout : la fiche (existante si le contenu etait deja present : Created = false), le chemin range, un avertissement eventuel.</summary>
public sealed record MediaUploadResultDto(MediaDetailDto Item, bool Created, string StoredPath, string? Warning = null);
