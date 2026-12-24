using System.Text.Json.Serialization;

namespace Radio.Contracts;

/// <summary>
/// Anciens roles fixes, du plus restreint au plus large. Ils ne decident plus de rien (contrat 1.21, ADR-0059) : un compte est une liste de regles (<see cref="PermissionRuleDto"/>).
/// Le type reste pour les postes de moins de 1.21 et pour la colonne historique, qu'un retour arriere de l'image relit : voir <see cref="LegacyRoles"/>. Jamais montre a l'ecran.
/// </summary>
public enum UserRole
{
    /// <summary>Lecture seule : etat, playlist, journaux.</summary>
    Observer = 0,
    /// <summary>Animateur : commandes d'antenne (play, fade, mode, playlist), cartwall, voice tracking, cue editor.</summary>
    Host = 1,
    /// <summary>Programmateur : horloges, grille, generation, evenements, encodeurs, now-playing, rapports.</summary>
    Programmer = 2,
    /// <summary>Administrateur : utilisateurs, prise d'antenne forcee, purges, configuration serveur.</summary>
    Admin = 3,
}

/// <summary>Connexion par mot de passe. Contrat 1.23 : <see cref="Remember"/>, « Rester connecté » : la session ouverte rend un jeton de renouvellement (<see cref="LoginResponse.RenewalToken"/>).</summary>
public sealed record LoginRequest(string Username, string Password, string? ClientName, [property: JsonIgnore(Condition = JsonIgnoreCondition.WhenWritingNull)] bool? Remember = null);

/// <summary>
/// Session ouverte. Contrat 1.20 : <see cref="RecoveryCodesLeft"/>, codes de secours restants, seulement quand un code de secours vient de servir a la connexion ; null sinon.
/// Contrat 1.23 (complement ADR-0056 du 2026-11-07) : <see cref="RenewalToken"/>, jeton de renouvellement de longue duree, seulement a l'ouverture d'une session « Rester connecté »
/// (a garder protege par le systeme, a presenter a POST /api/auth/resume au demarrage suivant) ; <see cref="SecondFactorDueUtc"/>, l'instant ou le serveur redemandera le code du
/// telephone (null : jamais, compte sans telephone relie ou exigence eteinte) et <see cref="SecondFactorMinutes"/>, l'intervalle, pour le dire a l'ecran.
/// </summary>
public sealed record LoginResponse(string Token, DateTime ExpiresUtc, UserDto User, IReadOnlyList<StationSummaryDto> Stations, string ServerContract, string ServerVersion, int? RecoveryCodesLeft = null,
    string? RenewalToken = null, DateTime? SecondFactorDueUtc = null, int? SecondFactorMinutes = null);

/// <summary>
/// Reprise d'une session « Rester connecté » au demarrage du poste (contrat 1.23, POST /api/auth/resume) : le jeton de renouvellement garde par le poste, et le code a 6 chiffres
/// quand le serveur l'a demande (403 <see cref="ApiErrorCodes.TotpSessionRequired"/>). Jamais de mot de passe.
/// </summary>
public sealed record SessionResumeRequest(string RenewalToken, string? ClientName, [property: JsonIgnore(Condition = JsonIgnoreCondition.WhenWritingNull)] string? Code = null);

/// <summary>Fin de session (contrat 1.23, POST /api/auth/logout) : la session du jeton porteur, et celle de ce jeton de renouvellement s'il est donne (jeton porteur deja expire).</summary>
public sealed record LogoutRequest([property: JsonIgnore(Condition = JsonIgnoreCondition.WhenWritingNull)] string? RenewalToken = null);

/// <summary>Sessions des postes (contrat 1.23, complement ADR-0056 du 2026-11-07) : « Rester connecté », « Se déconnecter », code du telephone redemande a intervalle regulier.</summary>
public static class SessionContract
{
    /// <summary>Premier contrat mineur du serveur qui connait /api/auth/resume, /api/auth/logout, /api/auth/totp/session et le jeton de renouvellement : en dessous, le poste n'en appelle aucun.</summary>
    public const int FirstContractMinor = 23;
}

/// <summary>
/// Un compte. Contrat 1.21 (ADR-0059) : <see cref="IsSuperAdmin"/> et <see cref="Rules"/> disent ses droits ; absents d'un serveur plus ancien. <see cref="Role"/> et <see cref="AllowedStations"/> restent remplis pour
/// les postes de moins de 1.21 : le plus haut ancien role entierement couvert, jamais plus que les regles (<see cref="LegacyRoles.Deduce"/>).
/// </summary>
public sealed record UserDto(int Id, string Username, string DisplayName, UserRole Role, bool IsEnabled, IReadOnlyList<string> AllowedStations, DateTime? LastLoginUtc,
    bool? IsSuperAdmin = null, IReadOnlyList<PermissionRuleDto>? Rules = null)
{
    /// <summary>Droits de ce compte : ses regles, ou ceux de son ancien role quand le serveur ne les donne pas (serveur de moins de 1.21).</summary>
    public AccountAccess Access() => Rules is { } rules ? new AccountAccess(IsEnabled, IsSuperAdmin == true, rules) : LegacyRoles.Access(Role, AllowedStations, IsEnabled);
}

/// <summary>
/// Creation ou modification d'un compte. Contrat 1.21 (ADR-0059) : <see cref="Rules"/> remplace ses regles et <see cref="IsSuperAdmin"/> pose ou retire le drapeau. Sans eux (poste de moins de 1.21, raccourci de la
/// ligne de commande) : <see cref="Role"/> et <see cref="AllowedStations"/> ecrivent les regles de cet ancien role, s'ils ont change. Chaque regle passe par la garde : on n'accorde que ce qu'on detient.
/// </summary>
public sealed record UserUpsertRequest(string Username, string DisplayName, string? Password, UserRole Role, bool IsEnabled, IReadOnlyList<string>? AllowedStations,
    bool? IsSuperAdmin = null, IReadOnlyList<PermissionRuleDto>? Rules = null);

/// <summary>Message WebSocket « access » (contrat 1.21) : les droits de ce compte viennent de changer. Les postes plus anciens l'ignorent.</summary>
public sealed record AccessChangedDto(bool IsEnabled, bool IsSuperAdmin, IReadOnlyList<PermissionRuleDto> Rules);

/// <summary>
/// Station vue d'un poste (GET /api/stations, connexion). Contrat 1.15 (ADR-0049, hebergement multi-stations), champs facultatifs (absents
/// d'un serveur 1.14) : <see cref="Hosted"/> (ce processus fait tourner son antenne), <see cref="State"/> (<see cref="StationHostingStates"/> :
/// onAir, starting, stopping, stopped, pending, error), <see cref="StateReason"/> (pourquoi, en francais, pour arretee / en attente / en
/// erreur) et <see cref="StreamUrl"/> (adresse publique du flux quand le serveur la connait, null sinon).
/// </summary>
public sealed record StationSummaryDto(int Id, string Code, string Name, string TimeZone, bool IsEnabled, int MediaCount,
    bool? Hosted = null, string? State = null, string? StateReason = null, string? StreamUrl = null);

/// <summary>
/// Erreur de l'API. Contrat 1.15 : <see cref="Code"/>, code stable lisible par un programme (<see cref="ApiErrorCodes"/>), quand l'erreur en a
/// un ; null sinon (le poste lit alors le statut HTTP et le texte). Contrat 1.20 : <see cref="Challenge"/>, jeton court de la deuxieme etape de la connexion, sur les codes
/// <see cref="ApiErrorCodes.TotpRequired"/> et <see cref="ApiErrorCodes.TotpEnrollmentRequired"/> ; il n'ouvre aucune session et ne vaut pas jeton porteur (ADR-0056).
/// Contrat 1.21 : <see cref="Permission"/>, le droit manquant, avec le code <see cref="ApiErrorCodes.PermissionDenied"/> (ADR-0059).
/// </summary>
public sealed record ApiErrorDto(string Error, string? Detail = null, string? ServerContract = null, string? Code = null, string? Challenge = null, string? Permission = null);

/// <summary>Codes d'erreur stables de l'API (contrat 1.15), dans <see cref="ApiErrorDto.Code"/>.</summary>
public static class ApiErrorCodes
{
    /// <summary>
    /// 404 sur un point d'entree d'antenne (etat, commandes, verrou, WebSocket…) : la station existe et le compte y a acces, mais ce processus ne
    /// fait pas tourner son antenne (mode une station : un autre serveur la tient ; plusieurs stations : arretee, en attente, en erreur ou en
    /// cours de demarrage). Ce n'est pas une panne du serveur : le poste affiche l'etat (GET /api/stations) et reessaie plus tard.
    /// </summary>
    public const string StationNotHosted = "station_not_hosted";

    /// <summary>403 (contrat 1.21) : ce compte n'a pas ce droit, sur cette station s'il s'agit d'une station. Le droit manquant est dans <see cref="ApiErrorDto.Permission"/>. Une session ouverte le reste.</summary>
    public const string PermissionDenied = "permission_denied";

    /// <summary>403 de POST /api/auth/login (contrat 1.20) : mot de passe bon, code a 6 chiffres attendu sur POST /api/auth/totp/verify, avec <see cref="ApiErrorDto.Challenge"/>.</summary>
    public const string TotpRequired = "totp_required";
    /// <summary>403 de POST /api/auth/login (contrat 1.20) : mot de passe bon, compte sans appli reliee : enrolement obligatoire avant d'entrer, avec <see cref="ApiErrorDto.Challenge"/>.</summary>
    public const string TotpEnrollmentRequired = "totp_enrollment_required";
    /// <summary>401 (contrat 1.20) : code ou code de secours faux. Compte dans la limitation des tentatives de connexion.</summary>
    public const string TotpInvalid = "totp_invalid";
    /// <summary>401 (contrat 1.20) : code exact mais deja utilise pour ce compte ; il faut attendre le suivant.</summary>
    public const string TotpReplayed = "totp_replayed";
    /// <summary>401 (contrat 1.20) : jeton de deuxieme etape expire, faux ou caduc (mot de passe change, nouvelle connexion) : recommencer par le mot de passe.</summary>
    public const string TotpChallengeExpired = "totp_challenge_expired";
    /// <summary>409 (contrat 1.20) : secret du compte illisible (cle de chiffrement du serveur perdue ou changee, ADR-0056) : un code de secours passe encore, sinon reinitialisation par un administrateur.</summary>
    public const string TotpUnreadable = "totp_unreadable";
    /// <summary>503 (contrat 1.20) : le serveur n'a aucune cle de chiffrement : il ne peut pas relier de telephone, et n'ecrit jamais un secret en clair. A corriger par l'exploitant.</summary>
    public const string TotpKeyUnavailable = "totp_key_unavailable";

    /// <summary>
    /// 403 (contrat 1.23) : la session attend le code du telephone, redemande a intervalle regulier (RADIO_TOTP_REVERIFY). Sur un appel : rien n'est change, le code se donne a POST
    /// /api/auth/totp/session ; l'antenne tenue par ce poste et les lectures continuent. A la reprise (POST /api/auth/resume) : reprendre avec le code.
    /// </summary>
    public const string TotpSessionRequired = "totp_session_required";

    /// <summary>401 (contrat 1.23) : session terminee (deconnexion, jeton de renouvellement inconnu ou expire, mot de passe change, compte desactive) : reconnectez-vous avec le mot de passe.</summary>
    public const string SessionEnded = "session_ended";

    /// <summary>
    /// 409 (contrat 1.27) : une generation tourne deja pour cette station (generation suivie d'un poste, generation de la nuit, ligne de
    /// commande, « Régénérer l'heure »…) : rien n'a ete lance. <see cref="ApiErrorDto.Detail"/> dit qui la fait et depuis quand ; quand c'est une generation
    /// suivie, GET S/log/generate/jobs/current la rend, avec sa progression.
    /// </summary>
    public const string GenerationBusy = "generation_busy";

    /// <summary>
    /// 409 (contrat 1.34) : deplacer cet ecran ferait couper une ligne par son heure fixe (gardee au meme instant) ; rien n'a ete ecrit.
    /// Le poste demande le choix (ScreenMoveTiming.KeepFixed ou MakeSoft) ; l'apercu POST S/log/hours/{hour}/screens/{listId}/move/preview dit la coupure.
    /// </summary>
    public const string ScreenMoveCut = "screen_move_cut";
}

/// <summary>Etats d'hebergement d'une station (contrat 1.15, <see cref="StationSummaryDto.State"/>, ADR-0049).</summary>
public static class StationHostingStates
{
    /// <summary>A l'antenne : son moteur tourne dans ce processus (le serveur ou un studio tient l'antenne : voir l'etat d'antenne).</summary>
    public const string OnAir = "onAir";
    /// <summary>Demarrage en cours (quelques secondes) : les points d'entree d'antenne repondent encore station_not_hosted.</summary>
    public const string Starting = "starting";
    /// <summary>Arret en cours (desactivee ou supprimee) : verrou d'antenne rendu, encodeurs fermes.</summary>
    public const string Stopping = "stopping";
    /// <summary>Arretee : desactivee, tenue par un autre serveur (mode une station) ou absente de la liste des stations hebergees.</summary>
    public const string Stopped = "stopped";
    /// <summary>En attente : active, mais la limite de stations de ce serveur est atteinte (RADIO_MAX_STATIONS).</summary>
    public const string Pending = "pending";
    /// <summary>En erreur : son demarrage a echoue ; elle attend un nouvel essai (administration web, POST /api/stations/{code}/retry).</summary>
    public const string Error = "error";

    public static readonly IReadOnlyList<string> All = new[] { OnAir, Starting, Stopping, Stopped, Pending, Error };
}

/// <summary>
/// Station vue de l'administration (contrat 1.15, GET /api/hosting, droit stations.voir) : identite, hebergement (etat, raison, depuis quand), adresse
/// du flux, etat des encodeurs quand elle tourne ici et ses derniers incidents (les plus recents d'abord).
/// </summary>
public sealed record StationHostingDto(int Id, string Code, string Name, string TimeZone, bool IsEnabled, int MediaCount, bool Hosted, string State,
    string? StateReason, DateTime? StateSinceUtc, string? StreamUrl, IReadOnlyList<EncoderStatusDto> Encoders, IReadOnlyList<IncidentDto> Incidents);

/// <summary>
/// Hebergement des stations par ce processus (contrat 1.15, GET /api/hosting) : <see cref="Mode"/> « single » (une station : run CODE,
/// RADIO_STATION), « all » (toutes les stations actives : run --all, RADIO_STATIONS=*) ou « list » (RADIO_STATIONS=A,B) ; limite et stations.
/// </summary>
public sealed record HostingDto(string Mode, int MaxStations, int HostedCount, IReadOnlyList<StationHostingDto> Stations);

/// <summary>Creation d'une station par l'API (contrat 1.15, POST /api/stations, droit stations.creer).</summary>
public sealed record StationCreateRequest(string Code, string? Name = null, string? TimeZone = null);

/// <summary>Modification d'une station (contrat 1.15, PUT /api/stations/{code}) : un champ null reste tel quel ; le code ne change jamais.</summary>
public sealed record StationUpdateRequest(string? Name = null, string? TimeZone = null, bool? IsEnabled = null);

/// <summary>
/// Commande d'antenne envoyee par un client en telecommande. Kinds : PlayNext, Fade, Stop, StopEntry, FadeEntry, Pause, Unpause,
/// SkipNext, Resume, SetMode, MakeNext, PlayNow (place en suivant et enchaine tout de suite), Recycle (remet un element deja joue en
/// attente juste apres le courant), Remove, Move, Insert, SetCues (marqueurs revises d'une ligne : editeur de mix),
/// ClearPlayed (retire les lignes jouees / sautees / en erreur ; role animateur) et ClearPending (retire tout ce qui reste a venir ;
/// role programmateur ; acceptee avec un message d'avertissement quand la station est en AUTO : la categorie de secours prend le relais).
/// Contrat 1.6 (complement ADR-0014 du 2026-10-01) : SetOverlay (pose ou deplace la voix Overlay sur la ligne EntryId ; le fichier est celui du
/// voice track MediaItemId de l'overlay, enregistre avant par POST /voicetracks) et ClearOverlay (retire la voix de la ligne EntryId).
/// Contrat 1.16 (complement ADR-0011 du 2026-11-04) : LoadHour (role programmateur) charge l'heure de log HourUtc (debut d'heure, UTC, liste
/// principale), deja chargee ou non. L'heure en cours remplace tout ce qui reste a venir (l'element a l'antenne va au bout) ; une autre heure
/// part en suivant et remplace seulement ses propres lignes a venir. AtCurrentTime vrai : calee sur l'heure, les lignes deja passees a
/// l'instant ou l'antenne se libere arrivent « expirées » (sautees, jamais jouees) et l'heure reprend a la ligne prevue a cet instant ; sinon
/// l'heure entiere, sans ses heures fixes. ClearPending et LoadHour rendent au chargement automatique les heures a venir qu'ils retirent
/// (elles reviennent a H:45).
/// Contrat 1.17 (complement ADR-0011 du 2026-11-05) : RemoveHour (role programmateur) retire les lignes a venir de l'heure de log HourUtc ; la
/// ligne a l'antenne va au bout. Geste explicite : l'heure reste marquee chargee et ne revient pas d'elle-meme, LoadHour la remet.
/// </summary>
public sealed record AirCommandDto(string Kind, long? EntryId = null, int? Index = null, int? Mode = null, long? MediaItemId = null, string? FilePath = null, int? Position = null, CuePointsDto? Cues = null,
    VoiceOverlayDto? Overlay = null, DateTime? HourUtc = null, bool? AtCurrentTime = null);

public sealed record AirCommandResultDto(bool Accepted, string? Message, StationStateDto? State);

/// <summary>Message pousse sur le WebSocket d'une station.</summary>
public sealed record WsMessageDto(string Type, DateTime AtUtc, object? Data);

public sealed record AuditEntryDto(long Id, DateTime AtUtc, string User, string Action, int? StationId, string? Details, string? RemoteAddress, bool Success);

public sealed record ServerInfoDto(string Version, string Contract, DateTime StartedUtc, IReadOnlyList<string> Stations);

/// <summary>Connexion chiffree annoncee par le serveur (ADR-0039) : port HTTPS, empreinte SHA-256 du certificat (« AB:CD:… »), auto-signe ou non.</summary>
public sealed record HealthTlsDto(int Port, string FingerprintSha256, bool SelfSigned);

/// <summary>
/// Reponse de GET /api/health (publique, sans contrat) : etat global, station tenue, etat d'antenne et le bloc <see cref="Tls"/>
/// (null quand le serveur n'ecoute pas en HTTPS), qui permet a un poste configure en http de basculer tout seul en https (ADR-0039).
/// Contrat 1.15 : <see cref="HostingMode"/> (« single », « all », « list ») et <see cref="HostedStations"/> (codes des stations dont l'antenne
/// tourne ici) ; hors mode « single », <see cref="Station"/> et <see cref="AirState"/> sont null.
/// </summary>
public sealed record ServerHealthDto(string Status, int UptimeSeconds, string? Station, string? AirState, HealthTlsDto? Tls = null,
    string? HostingMode = null, IReadOnlyList<string>? HostedStations = null);
