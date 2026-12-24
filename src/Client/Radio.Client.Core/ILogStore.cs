using Radio.Contracts;

namespace Radio.Client.Core;

/// <summary>
/// Log genere (programmation musicale) vu par un client : lecture par journee, edition d'une heure planifiee,
/// generation a la demande, et depuis la grille jour × heure (rotations, exceptions), les listes
/// separees (ecrans pub) et l'import / export d'une heure. Implemente par l'API ; bouchon de demonstration dans le client.
/// Le client ne detient aucune donnee de reference : tout vient du serveur.
/// Les membres a implementation par defaut gardent compatibles les magasins qui ne connaissent que la liste principale.
/// </summary>
public interface ILogStore
{
    /// <summary>Heures de [fromUtc, toUtc[ avec leurs lignes et conflits ; les heures non generees sont absentes.</summary>
    Task<IReadOnlyList<LogHourDto>> GetHoursAsync(int stationId, DateTime fromUtc, DateTime toUtc, CancellationToken ct = default);
    Task<LogHourDto> ReplaceEntryAsync(int stationId, long entryId, CancellationToken ct = default);
    Task<LogHourDto> RemoveEntryAsync(int stationId, long entryId, CancellationToken ct = default);
    Task<LogHourDto> MoveEntryAsync(int stationId, long entryId, int newPosition, CancellationToken ct = default);
    Task<GenerationReportDto> GenerateAsync(int stationId, DateTime fromUtc, DateTime toUtc, bool overwrite, CancellationToken ct = default);
    Task<GenerationReportDto> RegenerateHourAsync(int stationId, DateTime hourStartUtc, CancellationToken ct = default);
    /// <summary>Insere un element de la mediatheque dans une heure planifiee a la position donnee (int.MaxValue = fin).</summary>
    Task<LogHourDto> InsertEntryAsync(int stationId, DateTime hourStartUtc, int position, long mediaItemId, CancellationToken ct = default);

    // ------------------------------------------------------------------ listes separees

    /// <summary>Heures d'une liste (0 = principale).</summary>
    Task<IReadOnlyList<LogHourDto>> GetHoursAsync(int stationId, DateTime fromUtc, DateTime toUtc, int logListId, CancellationToken ct = default)
        => logListId == LogListDto.MainId ? GetHoursAsync(stationId, fromUtc, toUtc, ct) : Task.FromResult<IReadOnlyList<LogHourDto>>(Array.Empty<LogHourDto>());

    Task<GenerationReportDto> RegenerateHourAsync(int stationId, DateTime hourStartUtc, int logListId, CancellationToken ct = default)
        => logListId == LogListDto.MainId ? RegenerateHourAsync(stationId, hourStartUtc, ct) : throw new NotSupportedException("listes séparées non prises en charge par ce magasin");

    // ------------------------------------------------------------------ regenerer la suite d'une heure chargee (contrat 1.26)

    /// <summary>Le serveur sait regenerer la suite d'une heure deja chargee dans la playlist d'antenne (contrat 1.26) ; faux : le geste reste grise.</summary>
    bool RegeneratesLoadedHours => false;

    /// <summary>
    /// « Régénérer la suite » d'une heure chargee de la liste principale : <paramref name="confirmed"/> faux = apercu (rien n'est ecrit, phrases de la
    /// confirmation et jeton fournis) ; vrai = la suite est tiree a nouveau et remplace les lignes a venir de l'heure dans la playlist d'antenne, jusqu'a
    /// la premiere ligne gardee. <paramref name="previewToken"/> : le jeton de l'apercu confirme (la playlist a change depuis : refus). Un refus est rendu
    /// dans <see cref="LoadedHourRegenerationDto.Refusal"/>.
    /// </summary>
    Task<LoadedHourRegenerationDto> RegenerateLoadedHourAsync(int stationId, DateTime hourStartUtc, bool confirmed, string? previewToken = null, CancellationToken ct = default)
        => throw new NotSupportedException(LoadedHourRegeneration.TooOld);

    Task<LogHourDto> InsertEntryAsync(int stationId, DateTime hourStartUtc, int position, long mediaItemId, int logListId, CancellationToken ct = default)
        => logListId == LogListDto.MainId ? InsertEntryAsync(stationId, hourStartUtc, position, mediaItemId, ct) : throw new NotSupportedException("listes séparées non prises en charge par ce magasin");

    // ------------------------------------------------------------------ log d'une heure chargee et « Recharger l'heure » (contrat 1.35)

    /// <summary>
    /// Le serveur accepte les modifications du log d'une heure deja chargee (liste principale) et sait la recharger (contrat 1.35,
    /// <see cref="LoadedHourReload.FirstContractMinor"/>) ; faux : le log d'une heure chargee reste en lecture seule, ni puce ni « Recharger ».
    /// </summary>
    bool EditsLoadedHours => false;

    /// <summary>
    /// « Recharger l'heure » : <paramref name="confirmed"/> faux = apercu (rien n'est ecrit, phrases de la confirmation et jeton fournis) ; vrai = la playlist
    /// d'antenne de l'heure est rapprochee de son log. Un refus est rendu dans <see cref="LoadedHourReloadDto.Refusal"/> ; sans reponse a une confirmation :
    /// <see cref="GenerationOutcomeUnknownException"/> (peut-etre rechargee) ; serveur trop ancien : NotSupportedException.
    /// </summary>
    Task<LoadedHourReloadDto> ReloadLoadedHourAsync(int stationId, DateTime hourStartUtc, bool confirmed, string? previewToken = null, CancellationToken ct = default)
        => throw new NotSupportedException(LoadedHourReload.TooOld);

    // ------------------------------------------------------------------ heure libre et retrait d'un ecran (contrat 1.29)

    /// <summary>
    /// Le serveur connait l'heure libre et le retrait d'un ecran d'une heure (contrat 1.29, <see cref="FreeHourRules.FirstContractMinor"/>) ; faux : les
    /// deux gestes sont masques.
    /// </summary>
    bool SupportsFreeHours => false;

    /// <summary>
    /// Le serveur marque aussi une heure deja chargee, tant qu'elle n'a pas commence (contrat 1.31, <see cref="FreeHourOnAirRules.FirstContractMinor"/>,) ;
    ///  faux : le geste reste grise sur une heure chargee, avec sa raison.
    /// </summary>
    bool SupportsLoadedFreeHours => false;

    /// <summary>
    /// Marque (ou demarque) une heure planifiee de la liste principale comme heure libre : elle passera en entier, l'heure suivante reprendra calee sur
    /// l'heure a sa fin. Rend l'heure a jour. Refus du serveur (heure chargee, passee) : ApiException.
    /// </summary>
    Task<LogHourDto> SetHourFreeAsync(int stationId, DateTime hourStartUtc, bool isFree, CancellationToken ct = default)
        => throw new NotSupportedException(FreeHourRules.TooOld);

    /// <summary>
    /// « Retirer l'écran de cette heure » : l'heure de l'ecran <paramref name="listId"/> est videe dans sa liste, son evenement n'insere plus rien, ses
    /// copies quittent l'heure principale. Rend l'heure principale a jour.
    /// </summary>
    Task<LogHourDto> RemoveScreenFromHourAsync(int stationId, DateTime hourStartUtc, int listId, CancellationToken ct = default)
        => throw new NotSupportedException(FreeHourRules.TooOld);

    // ------------------------------------------------------------------ ecrans dans une heure du LOG (contrat 1.34)

    /// <summary>Le serveur sait retirer un spot d'un ecran et deplacer un ecran entier depuis l'heure (<see cref="ScreenInHourRules.FirstContractMinor"/>) ; faux : gestes grises.</summary>
    bool SupportsScreenEditsInHour => false;

    /// <summary>
    /// Retire la ligne <paramref name="entryId"/> (sa copie dans l'heure principale) de l'ecran <paramref name="listId"/>, pour cette heure seulement. Rend
    /// l'heure principale a jour (copies recreees : nouveaux identifiants). Sans reponse : <see cref="LogEditOutcomeUnknownException"/>.
    /// </summary>
    Task<LogHourDto> RemoveScreenLineFromHourAsync(int stationId, DateTime hourStartUtc, int listId, long entryId, CancellationToken ct = default)
        => throw new NotSupportedException(ScreenInHourRules.TooOld);

    /// <summary>
    /// Deplace l'ecran <paramref name="listId"/> entier dans son heure : <paramref name="position"/> = indice voulu dans les lignes sans celles de l'ecran.
    /// <paramref name="expectedVersion"/> : version de l'heure lue (refus si elle a change) ; <paramref name="timing"/> : que faire de l'heure fixe si elle couperait la ligne
    /// d'avant (sans choix : refus, ApiException de code screen_move_cut). Sans reponse : <see cref="LogEditOutcomeUnknownException"/>.
    /// </summary>
    Task<LogHourDto> MoveScreenInHourAsync(int stationId, DateTime hourStartUtc, int listId, int position, int? expectedVersion, ScreenMoveTiming timing = ScreenMoveTiming.Ask, CancellationToken ct = default)
        => throw new NotSupportedException(ScreenInHourRules.TooOld);

    /// <summary>Apercu d'un deplacement d'ecran, rien n'est ecrit : place finale, heure fixe, ligne qui en heriterait, coupure qu'elle ferait.</summary>
    Task<ScreenMovePreviewDto> PreviewScreenMoveAsync(int stationId, DateTime hourStartUtc, int listId, int position, CancellationToken ct = default)
        => throw new NotSupportedException(ScreenInHourRules.TooOld);
    // ------------------------------------------------------------------ retrait groupe (contrat 1.32)

    /// <summary>Le serveur sait retirer plusieurs lignes d'un coup (contrat 1.32, <see cref="LogBulkRemoval.FirstContractMinor"/>) ; faux : le geste est grise.</summary>
    bool SupportsBulkRemoval => false;

    /// <summary>
    /// Retire d'un coup les lignes <paramref name="entryIds"/> : chaque ligne protegee reste avec sa raison, les autres partent ; rend les heures a jour.
    /// Sans reponse du serveur : <see cref="LogRemovalUnknownException"/> (peut-etre retirees), jamais un refus.
    /// </summary>
    Task<LogEntriesRemovalDto> RemoveEntriesAsync(int stationId, IReadOnlyList<long> entryIds, CancellationToken ct = default)
        => throw new NotSupportedException(LogBulkRemoval.TooOld);

    Task<IReadOnlyList<LogListDto>> GetListsAsync(int stationId, CancellationToken ct = default)
        => Task.FromResult<IReadOnlyList<LogListDto>>(new[] { LogListDto.Main(stationId) });
    Task<LogListDto> SaveListAsync(LogListDto list, CancellationToken ct = default) => throw new NotSupportedException("listes séparées non prises en charge par ce magasin");
    Task<bool> DeleteListAsync(int stationId, int listId, CancellationToken ct = default) => throw new NotSupportedException("listes séparées non prises en charge par ce magasin");

    // ------------------------------------------------------------------ generation avec options et apercu

    Task<GenerationReportDto> GenerateAsync(int stationId, GenerationRequestDto request, CancellationToken ct = default)
        => GenerateAsync(stationId, request.FromUtc, request.ToUtc, request.Overwrite, ct);

    Task<GenerationPreviewDto> PreviewGenerationAsync(int stationId, DateTime fromUtc, DateTime toUtc, int logListId = 0, CancellationToken ct = default)
        => Task.FromResult(new GenerationPreviewDto(stationId, logListId, fromUtc, toUtc, Array.Empty<GenerationPreviewHourDto>()));

    // ------------------------------------------------------------------ generation suivie (contrat 1.27, complement ADR-0011 du 2026-11-09)

    /// <summary>
    /// Le serveur fait les generations en tache de fond et en rend l'avancement (contrat 1.27) : le poste suit une generation heure par heure, la retrouve
    /// apres une coupure et suit celle d'un autre. Faux : la generation se fait dans une seule requete, sans avancement.
    /// </summary>
    bool TracksGenerations => false;

    /// <summary>
    /// Genere et rend le rapport final, en rapportant l'avancement (<paramref name="progress"/>, sur le fil de l'appelant) quand le serveur le donne. Ne dit
    /// jamais « refusée » a tort : <see cref="GenerationInProgressException"/> (une generation tourne deja, rien n'est lance),
    /// <see cref="GenerationInterruptedException"/> (arretee en route sur le serveur, avec ce qui est ecrit), <see cref="GenerationOutcomeUnknownException"/>
    /// (le poste ne sait pas : le serveur l'a peut-etre faite) ; une ApiException est un refus ecrit par le serveur avant tout tirage.
    /// </summary>
    Task<GenerationReportDto> RunGenerationAsync(int stationId, GenerationRequestDto request, IProgress<GenerationProgress>? progress = null, CancellationToken ct = default)
        => GenerateAsync(stationId, request, ct);

    /// <summary>La generation suivie en cours pour la station, sinon la derniere terminee (depuis moins d'une heure) ; null s'il n'y en a pas ou si le serveur ne les suit pas.</summary>
    Task<GenerationJobDto?> CurrentGenerationAsync(int stationId, CancellationToken ct = default) => Task.FromResult<GenerationJobDto?>(null);

    /// <summary>Suit une generation deja lancee (par ce poste avant une coupure, ou par un autre) jusqu'a sa fin ; rend son dernier etat (memes exceptions que <see cref="RunGenerationAsync"/>).</summary>
    Task<GenerationJobDto> FollowGenerationAsync(int stationId, GenerationJobDto job, IProgress<GenerationProgress>? progress = null, CancellationToken ct = default)
        => Task.FromResult(job);

    // ------------------------------------------------------------------ grille jour × heure

    Task<IReadOnlyList<ClockDto>> GetClocksAsync(int stationId, CancellationToken ct = default) => Task.FromResult<IReadOnlyList<ClockDto>>(Array.Empty<ClockDto>());
    /// <summary>Cree (Id 0) ou remplace une horloge et ses creneaux ; retourne la version enregistree (onglet HORLOGES).</summary>
    Task<ClockDto> SaveClockAsync(ClockDto clock, CancellationToken ct = default) => throw new NotSupportedException("horloges non modifiables avec ce magasin");
    /// <summary>
    /// Le serveur connait les creneaux d'horloge « Condition » (contrat 1.30, <see cref="ClockConditions.FirstContractMinor"/>) ; faux :
    /// la nature est grisee et aucune horloge qui en contient n'est envoyee (un serveur plus ancien perdrait les cas sans le dire).
    /// </summary>
    bool SupportsConditionSlots => false;
    Task<bool> DeleteClockAsync(int stationId, int clockId, CancellationToken ct = default) => throw new NotSupportedException("horloges non modifiables avec ce magasin");
    /// <summary>Cases de la grille d'une liste, toutes rotations confondues.</summary>
    Task<IReadOnlyList<GridAssignmentDto>> GetGridAsync(int stationId, int logListId = 0, CancellationToken ct = default) => Task.FromResult<IReadOnlyList<GridAssignmentDto>>(Array.Empty<GridAssignmentDto>());
    /// <summary>Ecrit des cases (ClockId 0 = effacer).</summary>
    Task SetGridAsync(int stationId, IReadOnlyList<GridAssignmentDto> cells, CancellationToken ct = default) => throw new NotSupportedException("grille non modifiable avec ce magasin");
    Task CopyDayAsync(int stationId, int fromDay, int toDay, int logListId = 0, CancellationToken ct = default) => throw new NotSupportedException("grille non modifiable avec ce magasin");
    Task<IReadOnlyList<GridExceptionDto>> GetExceptionsAsync(int stationId, int logListId = 0, CancellationToken ct = default) => Task.FromResult<IReadOnlyList<GridExceptionDto>>(Array.Empty<GridExceptionDto>());
    Task<GridExceptionDto> AddExceptionAsync(int stationId, GridExceptionDto exception, CancellationToken ct = default) => throw new NotSupportedException("grille non modifiable avec ce magasin");
    Task<bool> RemoveExceptionAsync(int stationId, int exceptionId, CancellationToken ct = default) => throw new NotSupportedException("grille non modifiable avec ce magasin");

    // ------------------------------------------------------------------ sequences musicales

    /// <summary>Sequences musicales de la station : par bloc, la suite ordonnee des categories a boucler.</summary>
    Task<IReadOnlyList<MusicTemplateDto>> GetTemplatesAsync(int stationId, CancellationToken ct = default) => Task.FromResult<IReadOnlyList<MusicTemplateDto>>(Array.Empty<MusicTemplateDto>());
    /// <summary>Cree (Id 0) ou remplace une sequence ; retourne la version enregistree.</summary>
    Task<MusicTemplateDto> SaveTemplateAsync(MusicTemplateDto template, CancellationToken ct = default) => throw new NotSupportedException("séquences non modifiables avec ce magasin");
    /// <summary>Categories de la station (sources des creneaux de sequence).</summary>
    Task<IReadOnlyList<CategoryDto>> GetCategoriesAsync(int stationId, CancellationToken ct = default) => Task.FromResult<IReadOnlyList<CategoryDto>>(Array.Empty<CategoryDto>());

    /// <summary>
    /// Le serveur sait supprimer une sequence et dit ce qui retient chacune (contrat 1.28 : <see cref="MusicTemplateDto.DeleteBlockers"/>) ;
    /// faux : le geste reste grise et la suppression n'est jamais demandee.
    /// </summary>
    bool DeletesTemplates => false;

    /// <summary>
    /// Supprime une sequence qui ne sert plus (ni creneau d'horloge, ni case de grille, ni exception de date) ; rend la sequence supprimee. Les heures
    /// deja generees ne changent pas. Ne dit jamais « refusée » a tort : une ApiException est une reponse ecrite par le serveur (409 : elle sert encore,
    /// la raison est son detail ; 404 : il ne la connait plus) ; <see cref="SequenceDeleteUnknownException"/> : pas de reponse, elle est peut-etre
    /// supprimee, relire la liste avant de conclure ; NotSupportedException : serveur trop ancien (rien n'est demande) ou qui ne connait pas la route.
    /// </summary>
    Task<MusicTemplateDto> DeleteTemplateAsync(int stationId, int templateId, CancellationToken ct = default) => throw new NotSupportedException(SequenceDeletion.TooOld);

    // ------------------------------------------------------------------ campagnes publicitaires

    Task<IReadOnlyList<AdCampaignDto>> GetCampaignsAsync(int stationId, bool includeEnded = false, CancellationToken ct = default) => Task.FromResult<IReadOnlyList<AdCampaignDto>>(Array.Empty<AdCampaignDto>());
    Task<AdCampaignDto> SaveCampaignAsync(AdCampaignDto campaign, CancellationToken ct = default) => throw new NotSupportedException("campagnes non modifiables avec ce magasin");
    Task<bool> DeleteCampaignAsync(int stationId, int campaignId, CancellationToken ct = default) => throw new NotSupportedException("campagnes non modifiables avec ce magasin");
    /// <summary>Preuve de passage : reservations et passages reels (as-run) du spot sur la periode.</summary>
    Task<AdCampaignReportDto> CampaignReportAsync(int stationId, int campaignId, DateTime fromUtc, DateTime toUtc, CancellationToken ct = default) => throw new NotSupportedException("rapport non pris en charge par ce magasin");

    // ------------------------------------------------------------------ regles de rotation et penalites

    Task<RotationRulesDto> GetRulesAsync(int stationId, CancellationToken ct = default) => Task.FromResult(new RotationRulesDto(60, 180, 30, true, 3, 15, 30));
    Task SaveRulesAsync(int stationId, RotationRulesDto rules, CancellationToken ct = default) => throw new NotSupportedException("règles non modifiables avec ce magasin");
    Task<IReadOnlyList<CategoryRuleDto>> GetCategoryRulesAsync(int stationId, CancellationToken ct = default) => Task.FromResult<IReadOnlyList<CategoryRuleDto>>(Array.Empty<CategoryRuleDto>());
    /// <summary>Toutes valeurs nulles = la surcharge est retiree.</summary>
    Task SaveCategoryRuleAsync(CategoryRuleDto rule, CancellationToken ct = default) => throw new NotSupportedException("règles non modifiables avec ce magasin");

    // ------------------------------------------------------------------ import / export d'une heure

    /// <summary>Contenu du fichier (« xml » Radio reimportable, ou « m3u »).</summary>
    Task<string> ExportHourAsync(int stationId, DateTime hourStartUtc, string format, int logListId = 0, CancellationToken ct = default) => throw new NotSupportedException("export non pris en charge par ce magasin");
    Task<LogHourDto> ImportHourAsync(int stationId, DateTime hourStartUtc, string content, int logListId = 0, CancellationToken ct = default) => throw new NotSupportedException("import non pris en charge par ce magasin");

    // ------------------------------------------------------------------ voice track libre (complement ADR-0014 du 2026-10-01)

    /// <summary>Pose, deplace ou retire (null) la voix posee pendant une ligne d'une heure planifiee ; la voix est un voice track deja depose.</summary>
    Task<LogHourDto> SetOverlayAsync(int stationId, long entryId, VoiceOverlayDto? overlay, CancellationToken ct = default)
        => throw new NotSupportedException("voix posée non prise en charge par ce magasin");

    /// <summary>
    /// Insere une ligne voice track deja deposee juste avant (<paramref name="before"/>) ou juste apres une ligne d'une heure planifiee. Sert
    /// aux magasins sans serveur : avec l'API, le serveur insere au depot du fichier (IVoiceTrackStore.CommitToLogAsync).
    /// </summary>
    Task<LogHourDto> InsertVoiceTrackAsync(int stationId, long anchorEntryId, bool before, VoiceTrackDto track, CuePointsDto? previousCues, VoiceDuckDto? duck, CancellationToken ct = default)
        => throw new NotSupportedException("voice track dans une heure planifiée non pris en charge par ce magasin");

    // ------------------------------------------------------------------ voix preparees a l'avance (contrat 1.13, complement ADR-0014 du 2026-11-02)

    /// <summary>Voix a preparer des jours locaux <paramref name="from"/> a <paramref name="from"/> + <paramref name="days"/> - 1 (14 jours au plus).</summary>
    Task<VoiceTrackScheduleDto> GetVoiceTrackScheduleAsync(int stationId, DateOnly from, int days = 1, CancellationToken ct = default)
        => throw new NotSupportedException("voix à préparer non prises en charge par ce magasin");

    /// <summary>Remplit un emplacement voice track avec un voice track deja depose (prise refaite, ou deposee seule puis posee).</summary>
    Task<LogHourDto> FillVoiceSlotAsync(int stationId, long slotEntryId, VoiceSlotFillRequest request, CancellationToken ct = default)
        => throw new NotSupportedException("emplacements voice track non pris en charge par ce magasin");

    /// <summary>Vide un emplacement voice track : il redevient « à enregistrer ».</summary>
    Task<LogHourDto> ClearVoiceSlotAsync(int stationId, long slotEntryId, CancellationToken ct = default)
        => throw new NotSupportedException("emplacements voice track non pris en charge par ce magasin");
}
