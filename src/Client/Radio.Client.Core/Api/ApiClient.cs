using System.Net;
using System.Net.Http.Headers;
using System.Net.Http.Json;
using System.Text.Json;
using Radio.Contracts;

namespace Radio.Client.Core.Api;

/// <summary>Erreur renvoyee par l'API, avec son code HTTP et son message francais.</summary>
public sealed class ApiException : Exception
{
    /// <param name="sessionExpired">Vrai quand le 401 signe la fin de la session du poste (jeton refuse et non renouvelable) : il faut se reconnecter.</param>
    public ApiException(HttpStatusCode status, ApiErrorDto? error, string? raw, bool sessionExpired = false) : base(error is null ? $"HTTP {(int)status} : {raw}" : error.Detail is null ? error.Error : $"{error.Error} : {error.Detail}")
    {
        Status = status;
        Error = error;
        IsSessionExpired = sessionExpired;
    }

    public HttpStatusCode Status { get; }
    public ApiErrorDto? Error { get; }
    /// <summary>Code stable de l'erreur (contrat 1.15, <see cref="ApiErrorCodes"/>) ; null quand le serveur n'en donne pas (serveur 1.14, erreur sans code).</summary>
    public string? Code => Error?.Code;
    public bool IsContractMismatch => Status == HttpStatusCode.UpgradeRequired;
    public bool IsUnauthorized => Status == HttpStatusCode.Unauthorized;
    /// <summary>La session du poste est expiree (<see cref="ApiClient.SessionExpired"/> a ete leve) : une boucle doit s'arreter, pas reessayer.</summary>
    public bool IsSessionExpired { get; }

    /// <summary>
    /// 404 « station_not_hosted » (contrat 1.15, ADR-0049 du serveur) : la station existe, mais son antenne ne tourne pas sur ce serveur
    /// (arretee, en demarrage, en attente, en erreur, ou tenue par un autre serveur). C'est un etat de la station, pas une panne du serveur : le
    /// serveur a repondu. Une station inconnue reste un 404 sans code.
    /// </summary>
    public bool IsStationNotHosted => Status == HttpStatusCode.NotFound && string.Equals(Code, ApiErrorCodes.StationNotHosted, StringComparison.Ordinal);

    /// <summary>Mot de passe bon, mais un second facteur est attendu (contrat 1.20) : <see cref="ApiErrorDto.Challenge"/> ouvre l'etape suivante, ni jeton ni session pour l'instant.</summary>
    public bool IsSecondFactorRequired => Status == HttpStatusCode.Forbidden && Code is ApiErrorCodes.TotpRequired or ApiErrorCodes.TotpEnrollmentRequired && !string.IsNullOrEmpty(Error?.Challenge);

    /// <summary>La session attend le code du telephone, redemande a intervalle regulier (contrat 1.23) : rien n'a ete change, le geste reviendra avec le code.</summary>
    public bool IsCodeDue => Status == HttpStatusCode.Forbidden && Code == ApiErrorCodes.TotpSessionRequired;

    /// <summary>Session terminee sur le serveur (contrat 1.23 : deconnexion, jeton de renouvellement expire, mot de passe change) : il faut le mot de passe.</summary>
    public bool IsSessionEnded => Status == HttpStatusCode.Unauthorized && Code == ApiErrorCodes.SessionEnded;

    /// <summary>
    /// Raison lisible d'un 404 « station_not_hosted » : le detail du serveur sans le rappel du code et de l'etat (« TEST : arrêtée — station
    /// désactivée » → « station désactivée »), le detail entier sinon ; null pour une autre erreur.
    /// </summary>
    public string? NotHostedReason
    {
        get
        {
            if (!IsStationNotHosted) return null;
            string? detail = Error?.Detail?.Trim();
            if (string.IsNullOrEmpty(detail)) return null;
            int dash = detail.IndexOf(" — ", StringComparison.Ordinal);
            return dash >= 0 && dash + 3 < detail.Length ? detail[(dash + 3)..].Trim() : detail;
        }
    }
}

/// <summary>
/// Client HTTP de l'API serveur : en-tete de contrat sur chaque appel, jeton porteur apres connexion, JSON camelCase,
/// erreurs typees. Une instance par serveur ; les stores et la liaison de station s'appuient dessus. En https, le certificat du
/// serveur passe par la <see cref="ServerCertificatePolicy"/> du poste (TOFU, ADR-0039), que le WebSocket reutilise.
/// Jeton (ADR-0016, complement du 2026-09-26) : l'expiration est conservee (reponse du serveur, ou champ exp du jeton repris),
/// <see cref="RefreshAsync"/> le renouvelle (POST /api/auth/refresh, contrat 1.3). Un appel authentifie qui recoit 401 tente UNE fois
/// de renouveler puis rejoue la requete une seule fois ; si le renouvellement est refuse, la session est expiree : <see cref="SessionExpired"/>
/// est leve une fois et plus aucun appel authentifie ne part vers le serveur jusqu'a une nouvelle connexion (<see cref="LoginAsync"/>).
/// </summary>
public sealed class ApiClient : IDisposable
{
    /// <summary>Options JSON de l'API (Web) : contrat genere a la compilation (ClientApiJson, Native AOT), reflexion de repli en JIT seulement.</summary>
    public static readonly JsonSerializerOptions Json = new(JsonSerializerDefaults.Web) { TypeInfoResolver = ClientApiJson.Resolver() };

    /// <summary>Contrat JSON d'un type de l'API, sans reflexion (Native AOT).</summary>
    internal static System.Text.Json.Serialization.Metadata.JsonTypeInfo<T> Info<T>() => (System.Text.Json.Serialization.Metadata.JsonTypeInfo<T>)Json.GetTypeInfo(typeof(T));
    /// <summary>Apres un echec reseau du renouvellement, les 401 suivants ne relancent pas de tentative pendant ce delai.</summary>
    public static readonly TimeSpan RecoveryCooldown = TimeSpan.FromSeconds(30);
    private readonly HttpMessageHandler _handler;
    private readonly HttpClient _http;
    private HttpClient? _uploads;
    private readonly SemaphoreSlim _refreshGate = new(1, 1);
    /// <summary>Jeton envoye (celui d'une reprise en cours de verification, puis celui de la session).</summary>
    private volatile string? _bearer;
    private int _expired;
    private long _lastRecoveryFailureTicks;

    /// <param name="handler">Gestionnaire HTTP impose (tests : serveur simule) ; sinon celui de <paramref name="certificates"/>, sinon un HttpClientHandler nu.</param>
    /// <param name="certificates">Politique de certificat du poste ; conservee pour le WebSocket (<see cref="Certificates"/>).</param>
    public ApiClient(Uri baseAddress, TimeSpan? timeout = null, HttpMessageHandler? handler = null, ServerCertificatePolicy? certificates = null)
    {
        BaseAddress = baseAddress;
        Certificates = certificates;
        _handler = handler ?? certificates?.CreateHandler() ?? new HttpClientHandler();
        _http = new HttpClient(_handler, disposeHandler: false);
        _http.BaseAddress = baseAddress;
        _http.Timeout = timeout ?? TimeSpan.FromSeconds(15);
        _http.DefaultRequestHeaders.Add("X-Radio-Contract", ContractVersion.Full);
        _http.DefaultRequestHeaders.UserAgent.ParseAdd("RadioPlayout/1.0");
    }

    /// <summary>Client sans delai global pour les transferts de fichiers (un WAV d'emission ou une pige de 28 Mo depassent le delai de 15 s des appels ordinaires) ; l'annulation vient du jeton de l'appelant. Le jeton porteur est pose sur chaque requete.</summary>
    private HttpClient LongTransfers
    {
        get
        {
            if (_uploads is null)
            {
                _uploads = new HttpClient(_handler, disposeHandler: false) { BaseAddress = BaseAddress, Timeout = Timeout.InfiniteTimeSpan };
                _uploads.DefaultRequestHeaders.Add("X-Radio-Contract", ContractVersion.Full);
                _uploads.DefaultRequestHeaders.UserAgent.ParseAdd("RadioPlayout/1.0");
            }
            return _uploads;
        }
    }

    public Uri BaseAddress { get; }
    /// <summary>Politique de certificat (null quand un gestionnaire a ete impose sans politique : http, tests).</summary>
    public ServerCertificatePolicy? Certificates { get; }
    /// <summary>Vrai en https : liaison chiffree (REST et WebSocket).</summary>
    public bool IsEncrypted => BaseAddress.Scheme == Uri.UriSchemeHttps;
    public string? Token { get; private set; }
    /// <summary>Fin de validite du jeton (UTC) : reponse du serveur a la connexion et au renouvellement, champ exp d'un jeton repris ; null si inconnue.</summary>
    public DateTime? ExpiresUtc { get; private set; }
    /// <summary>Emission du jeton (UTC, champ iat) : avec <see cref="ExpiresUtc"/>, donne la duree de vie qui cale le renouvellement ; null si inconnue.</summary>
    public DateTime? IssuedUtc { get; private set; }
    public UserDto? User { get; private set; }
    public IReadOnlyList<StationSummaryDto> Stations { get; private set; } = Array.Empty<StationSummaryDto>();
    public bool IsAuthenticated => Token is not null;
    /// <summary>Session expiree (jeton refuse, renouvellement impossible) : les appels authentifies echouent sans partir, jusqu'a <see cref="LoginAsync"/>.</summary>
    public bool IsSessionExpired => Volatile.Read(ref _expired) == 1;

    /// <summary>Jeton renouvele (proactif ou apres un 401) : nouveau jeton et sa fin de validite. Leve hors de tout verrou, sur le thread de l'appel.</summary>
    public event Action<string, DateTime>? TokenRenewed;
    /// <summary>Session expiree : leve une seule fois (jusqu'a la connexion suivante), sur le thread de l'appel refuse. Les abonnes ne rappellent pas l'API de facon synchrone.</summary>
    public event Action? SessionExpired;
    /// <summary>Nouvelle connexion reussie apres une expiration (bouton « Se reconnecter ») : les boucles arretees peuvent repartir.</summary>
    public event Action? SessionRestored;

    /// <summary>Contrat annonce par le serveur a la derniere connexion ou au dernier renouvellement (« 1.23 ») ; null avant.</summary>
    public string? ServerContract { get; private set; }
    /// <summary>Mineur du contrat du serveur (23 pour « 1.23 ») ; 0 s'il est inconnu.</summary>
    public int ServerContractMinor => ServerContract is { } c && c.Split('.') is { Length: >= 2 } parts && int.TryParse(parts[1], System.Globalization.NumberStyles.None, System.Globalization.CultureInfo.InvariantCulture, out int minor) ? minor : 0;
    /// <summary>Le serveur connait les sessions des postes (contrat 1.23) : reprise sans mot de passe, deconnexion, code redemande.</summary>
    public bool ServerHasSessions => ServerContractMinor >= SessionContract.FirstContractMinor;
    /// <summary>Echeance du code du telephone sur cette session (contrat 1.23, UTC) ; null : rien n'est redemande (ou serveur plus ancien).</summary>
    public DateTime? SecondFactorDueUtc { get; private set; }
    /// <summary>Intervalle du code redemande, en minutes, pour l'ecran ; null si inconnu.</summary>
    public int? SecondFactorMinutes { get; private set; }
    /// <summary>Le serveur a refuse un geste parce que le code du telephone est du (403 totp_session_required), jusqu'au code.</summary>
    public bool IsCodeDue => Volatile.Read(ref _codeDue) == 1;
    private int _codeDue;
    /// <summary>Le serveur vient de dire que le code est du (premier refus 403 totp_session_required) : l'ecran le demande. Leve une fois jusqu'au code.</summary>
    public event Action? CodeDue;
    /// <summary>Code accepte (contrat 1.23) : l'echeance repart, les gestes reviennent.</summary>
    public event Action? CodeAccepted;

    /// <param name="remember">« Rester connecté » (contrat 1.23) : la reponse porte un jeton de renouvellement ; un serveur plus ancien ignore la demande.</param>
    public async Task<LoginResponse> LoginAsync(string username, string password, string? clientName = null, CancellationToken ct = default, bool remember = false)
    {
        var response = await PostAsync<LoginResponse>("/api/auth/login", new LoginRequest(username, password, clientName, remember ? true : null), ct);
        AdoptLogin(response);
        return response;
    }

    /// <summary>Deuxieme etape de la connexion (contrat 1.20, ADR-0056 du serveur) : code a 6 chiffres ou code de secours ; la session s'ouvre comme par <see cref="LoginAsync"/>.</summary>
    public async Task<LoginResponse> VerifyTotpAsync(string challenge, string code, string? clientName = null, CancellationToken ct = default, bool remember = false)
    {
        var response = await PostAsync<LoginResponse>("/api/auth/totp/verify", new TotpVerifyRequest(challenge, code, clientName, remember ? true : null), ct);
        AdoptLogin(response);
        return response;
    }

    /// <summary>
    /// Reprise d'une session « Rester connecté » au demarrage (contrat 1.23, POST /api/auth/resume) : le jeton de renouvellement garde par le poste, et le code du telephone quand le serveur l'a
    /// demande (<see cref="ApiException.IsCodeDue"/>). Jamais de mot de passe. Session terminee : <see cref="ApiException.IsSessionEnded"/>.
    /// </summary>
    public async Task<LoginResponse> ResumeSessionAsync(string renewalToken, string? clientName = null, string? code = null, CancellationToken ct = default)
    {
        var response = await PostAsync<LoginResponse>("/api/auth/resume", new SessionResumeRequest(renewalToken, clientName, string.IsNullOrWhiteSpace(code) ? null : code.Trim()), ct);
        AdoptLogin(response);
        return response;
    }

    /// <summary>
    /// Code du telephone redemande sur la session ouverte (contrat 1.23, POST /api/auth/totp/session) : 6 chiffres ou code de secours. Jeton neuf et nouvelle echeance ; les gestes reviennent
    /// (<see cref="CodeAccepted"/>). Le jeton neuf suit le meme chemin qu'un renouvellement (<see cref="TokenRenewed"/>).
    /// </summary>
    public async Task<LoginResponse> ConfirmSessionCodeAsync(string code, CancellationToken ct = default)
    {
        var response = await PostAsync<LoginResponse>("/api/auth/totp/session", new TotpSessionRequest(code.Trim()), ct);
        Adopt(response);
        Volatile.Write(ref _codeDue, 0);
        CodeAccepted?.Invoke();
        TokenRenewed?.Invoke(response.Token, AsUtc(response.ExpiresUtc));
        return response;
    }

    /// <summary>
    /// « Se déconnecter » (contrat 1.23, POST /api/auth/logout) : le serveur termine la session de ce jeton, et celle de <paramref name="renewalToken"/> s'il est donne. Au mieux : un serveur
    /// plus ancien, injoignable ou lent n'empeche pas le poste d'oublier sa session (faux rendu). Ce client ne sert plus ensuite.
    /// </summary>
    public async Task<bool> LogoutAsync(string? renewalToken = null, CancellationToken ct = default)
    {
        if (!ServerHasSessions && renewalToken is null) return false;
        try
        {
            using var bounded = CancellationTokenSource.CreateLinkedTokenSource(ct);
            bounded.CancelAfter(TimeSpan.FromSeconds(5));
            using var r = await _http.SendAsync(Build(HttpMethod.Post, "/api/auth/logout", () => JsonBody(new LogoutRequest(renewalToken)), _bearer, null), bounded.Token);
            return r.IsSuccessStatusCode;
        }
        catch (Exception ex) when (ex is HttpRequestException or IOException or OperationCanceledException) { return false; }
    }

    /// <summary>Premiere connexion d'un compte sans appli reliee (contrat 1.20) : la cle et le QR code a montrer ; aucune session pour l'instant.</summary>
    public Task<TotpEnrollmentDto> BeginTotpEnrollmentAsync(string challenge, CancellationToken ct = default)
        => PostAsync<TotpEnrollmentDto>("/api/auth/totp/enroll", new TotpEnrollRequest(challenge), ct);

    /// <summary>Premier code de l'appli (contrat 1.20) : l'enrolement devient effectif, la session s'ouvre, et les codes de secours arrivent, cette seule fois.</summary>
    public async Task<TotpEnrollConfirmResponse> ConfirmTotpEnrollmentAsync(string challenge, string code, string? clientName = null, CancellationToken ct = default, bool remember = false)
    {
        var response = await PostAsync<TotpEnrollConfirmResponse>("/api/auth/totp/enroll/confirm", new TotpEnrollConfirmRequest(challenge, code, clientName, remember ? true : null), ct);
        AdoptLogin(response.Login);
        return response;
    }

    /// <summary>Une connexion aboutie : jeton neuf ; une session expiree repart (<see cref="SessionRestored"/>).</summary>
    private void AdoptLogin(LoginResponse response)
    {
        Adopt(response);
        Volatile.Write(ref _codeDue, 0);
        if (Interlocked.Exchange(ref _expired, 0) == 1)
        {
            Interlocked.Exchange(ref _lastRecoveryFailureTicks, 0);
            SessionRestored?.Invoke();
        }
    }

    /// <summary>Reprend une session avec un jeton conserve (verifie aupres du serveur) ; l'expiration est lue dans le jeton (champ exp, sans verifier la signature).</summary>
    public async Task<bool> ResumeAsync(string token, CancellationToken ct = default)
    {
        _bearer = token;
        try
        {
            var me = await GetAsync<MeResponse>("/api/auth/me", ct);
            var (issued, expires) = TokenTimes.Read(token);
            Token = token;
            IssuedUtc = issued;
            ExpiresUtc = expires;
            User = me.User;
            Stations = me.Stations;
            Volatile.Write(ref _expired, 0);
            return true;
        }
        catch (ApiException ex) when (ex.IsUnauthorized)
        {
            _bearer = Token;
            return false;
        }
    }

    /// <summary>
    /// Client neuf repris sur le jeton de la session que tient <paramref name="live"/> (changer d'antenne, ADR-0016 complement du 2026-11-08) : meme jeton, donc meme session sur le
    /// serveur. <see cref="ResumeAsync"/> ne lit que le compte (GET /api/auth/me) ; ce que le serveur a dit de cette session (contrat 1.23, echeance et intervalle du code du telephone,
    /// code deja attendu) vient du client qui l'a ouverte. Sans cela, le poste se croyait face a un serveur sans sessions : jamais de volet du code et, passe l'echeance, plus aucun
    /// geste. Le renouvellement suivant ou le code accepte le remplacent par ce que dit le serveur. Autre compte : rien n'est repris.
    /// </summary>
    public void ContinueSessionOf(ApiClient live)
    {
        if (ReferenceEquals(live, this) || live.User?.Id != User?.Id) return;
        ServerContract ??= live.ServerContract;
        SecondFactorDueUtc ??= live.SecondFactorDueUtc;
        SecondFactorMinutes ??= live.SecondFactorMinutes;
        if (live.IsCodeDue) Volatile.Write(ref _codeDue, 1);
    }

    /// <summary>
    /// Renouvelle le jeton courant (POST /api/auth/refresh, contrat 1.3) : Token, ExpiresUtc, utilisateur, stations et en-tetes suivent, puis
    /// <see cref="TokenRenewed"/>. 401 (jeton expire, compte desactive ou supprime) : la session est expiree (<see cref="SessionExpired"/>) et
    /// l'exception le dit (<see cref="ApiException.IsSessionExpired"/>). 404 / 405 (serveur sans l'endpoint) et erreurs reseau : exception rendue
    /// telle quelle, la session continue jusqu'a la fin de validite du jeton.
    /// </summary>
    public async Task<LoginResponse> RefreshAsync(CancellationToken ct = default)
    {
        if (IsSessionExpired) throw SessionExpiredError();
        var outcome = new RefreshOutcome();
        LoginResponse response;
        await _refreshGate.WaitAsync(ct);
        try { response = await RefreshCoreAsync(anyRefusalExpires: false, outcome, ct); }
        finally
        {
            _refreshGate.Release();
            if (outcome.ExpiredNow) SessionExpired?.Invoke();
        }
        TokenRenewed?.Invoke(response.Token, AsUtc(response.ExpiresUtc));
        return response;
    }

    /// <summary>
    /// Apres un 401 recu avec <paramref name="rejectedToken"/> alors que le poste se croyait authentifie : vrai si la requete peut etre rejouee
    /// avec un jeton neuf. Un jeton deja remplace par un autre appel suffit ; sinon UNE tentative de renouvellement (serialisee avec les autres).
    /// Un refus du renouvellement (4xx : 401, ou 404 / 405 d'un serveur sans l'endpoint) expire la session (<see cref="SessionExpired"/>, une
    /// fois) ; un echec reseau ou 5xx la laisse en l'etat mais bloque les tentatives pendant <see cref="RecoveryCooldown"/>.
    /// </summary>
    public async Task<bool> TryRecoverAsync(string rejectedToken, CancellationToken ct = default)
    {
        if (IsSessionExpired || Token is null) return false;
        LoginResponse? renewed = null;
        var outcome = new RefreshOutcome();
        await _refreshGate.WaitAsync(ct);
        try
        {
            if (IsSessionExpired) return false;
            if (Token is not null && Token != rejectedToken) return true;
            if (DateTime.UtcNow.Ticks - Interlocked.Read(ref _lastRecoveryFailureTicks) < RecoveryCooldown.Ticks) return false;
            try { renewed = await RefreshCoreAsync(anyRefusalExpires: true, outcome, ct); }
            catch (ApiException ex) when ((int)ex.Status is >= 400 and < 500) { /* refus : session expiree, notee par RefreshCoreAsync */ }
            catch (Exception ex) when (ex is ApiException or HttpRequestException or IOException or JsonException || (ex is OperationCanceledException && !ct.IsCancellationRequested))
            {
                Interlocked.Exchange(ref _lastRecoveryFailureTicks, DateTime.UtcNow.Ticks);
            }
        }
        finally { _refreshGate.Release(); }
        if (outcome.ExpiredNow) SessionExpired?.Invoke();
        if (renewed is not null) TokenRenewed?.Invoke(renewed.Token, AsUtc(renewed.ExpiresUtc));
        return renewed is not null;
    }

    /// <summary>Ce que le renouvellement a decide (lu apres la sortie du verrou pour lever les evenements hors verrou).</summary>
    private sealed class RefreshOutcome
    {
        public bool ExpiredNow;
    }

    /// <summary>
    /// Appel du renouvellement lui-meme, sous <see cref="_refreshGate"/>, jamais rejoue. Un 401 expire la session ; avec
    /// <paramref name="anyRefusalExpires"/> (apres un 401 sur un appel), tout refus 4xx aussi (404 / 405 : serveur sans l'endpoint).
    /// </summary>
    private async Task<LoginResponse> RefreshCoreAsync(bool anyRefusalExpires, RefreshOutcome outcome, CancellationToken ct)
    {
        string token = Token ?? throw new InvalidOperationException("Aucune session à renouveler");
        using var r = await _http.SendAsync(Build(HttpMethod.Post, "/api/auth/refresh", null, token, null), ct);
        if (!r.IsSuccessStatusCode)
        {
            if (r.StatusCode == HttpStatusCode.Unauthorized || (anyRefusalExpires && (int)r.StatusCode is >= 400 and < 500)) outcome.ExpiredNow = MarkExpired();
            throw await ErrorAsync(r, ct);
        }
        var response = await r.Content.ReadFromJsonAsync(Info<LoginResponse>(), ct) ?? throw new ApiException(r.StatusCode, null, "réponse de renouvellement vide");
        Adopt(response);
        return response;
    }

    /// <summary>Reponse de connexion ou de renouvellement : jeton, compte, stations, et ce que dit le serveur de sa session (contrat, echeance du code).</summary>
    private void Adopt(LoginResponse response)
    {
        ServerContract = response.ServerContract;
        SecondFactorDueUtc = response.SecondFactorDueUtc is { } due ? AsUtc(due) : null;
        SecondFactorMinutes = response.SecondFactorMinutes;
        Adopt(response.Token, response.ExpiresUtc, response.User, response.Stations);
    }

    /// <summary>Jeton neuf (connexion ou renouvellement) : il sert aux requetes suivantes, WebSocket compris.</summary>
    private void Adopt(string token, DateTime expiresUtc, UserDto user, IReadOnlyList<StationSummaryDto> stations)
    {
        var (issued, _) = TokenTimes.Read(token);
        IssuedUtc = issued ?? DateTime.UtcNow;
        ExpiresUtc = AsUtc(expiresUtc);
        User = user;
        Stations = stations;
        Token = token;
        _bearer = token;
    }

    private bool MarkExpired() => Interlocked.Exchange(ref _expired, 1) == 0;

    private static ApiException SessionExpiredError()
        => new(HttpStatusCode.Unauthorized, new ApiErrorDto("session expirée", "reconnectez-vous pour reprendre la télécommande"), null, sessionExpired: true);

    private static DateTime AsUtc(DateTime d) => d.Kind switch
    {
        DateTimeKind.Utc => d,
        DateTimeKind.Local => d.ToUniversalTime(),
        _ => DateTime.SpecifyKind(d, DateTimeKind.Utc),
    };

    public Task<ServerInfoDto> VersionAsync(CancellationToken ct = default) => GetAsync<ServerInfoDto>("/api/version", ct);

    /// <summary>
    /// Stations autorisees et actives (GET /api/stations), avec leur hebergement depuis le contrat 1.15 (<see cref="StationSummaryDto.State"/>,
    /// raison, flux) ; <see cref="Stations"/> suit. Une station desactivee n'y est pas.
    /// </summary>
    public async Task<IReadOnlyList<StationSummaryDto>> StationsAsync(CancellationToken ct = default)
    {
        var list = await GetAsync<List<StationSummaryDto>>("/api/stations", ct);
        Stations = list;
        return list;
    }

    /// <summary>
    /// Sante publique du serveur, sans contrat ni jeton ; lue aussi quand le serveur repond 503 (antenne en panne), car le bloc
    /// <see cref="ServerHealthDto.Tls"/> qui permet la bascule vers https y est quand meme (ADR-0039).
    /// </summary>
    public async Task<ServerHealthDto> HealthAsync(CancellationToken ct = default)
    {
        using var r = await SendAsync(HttpMethod.Get, "/api/health", null, ct);
        if (r.StatusCode is not (HttpStatusCode.OK or HttpStatusCode.ServiceUnavailable)) throw await ErrorAsync(r, ct);
        return (await r.Content.ReadFromJsonAsync(Info<ServerHealthDto>(), ct)) ?? throw new ApiException(r.StatusCode, null, "réponse de santé vide");
    }

    public async Task<T> GetAsync<T>(string path, CancellationToken ct = default)
    {
        using var r = await SendAsync(HttpMethod.Get, path, null, ct);
        return await ReadAsync<T>(r, ct);
    }

    public async Task<string> GetStringAsync(string path, CancellationToken ct = default)
    {
        using var r = await SendAsync(HttpMethod.Get, path, null, ct);
        if (!r.IsSuccessStatusCode) throw await ErrorAsync(r, ct);
        return await r.Content.ReadAsStringAsync(ct);
    }

    /// <summary>
    /// Petite ressource binaire lue en memoire (extrait de 30 s, pochette : quelques Mo au plus, bornes par le serveur), avec son type
    /// annonce ; meme jeton, meme relance apres un 401 que les autres appels.
    /// </summary>
    public async Task<(byte[] Bytes, string? ContentType)> GetBytesAsync(string path, CancellationToken ct = default)
    {
        using var r = await SendAsync(HttpMethod.Get, path, null, ct);
        if (!r.IsSuccessStatusCode) throw await ErrorAsync(r, ct);
        return (await r.Content.ReadAsByteArrayAsync(ct), r.Content.Headers.ContentType?.MediaType);
    }

    public async Task<T> PostAsync<T>(string path, object? body, CancellationToken ct = default)
    {
        using var r = await SendAsync(HttpMethod.Post, path, () => JsonBody(body), ct);
        return await ReadAsync<T>(r, ct);
    }

    /// <summary>
    /// POST d'une operation longue cote serveur (application d'un plan de station suivie de la regeneration des heures a venir, contrat
    /// 1.12 : une trentaine de secondes sur une grande mediatheque) : sans le delai de 15 s des appels ordinaires, borne par
    /// <paramref name="limit"/> (au-dela, OperationCanceledException alors que <paramref name="ct"/> n'est pas annule).
    /// </summary>
    public async Task<T> PostLongAsync<T>(string path, object? body, TimeSpan limit, CancellationToken ct = default)
    {
        using var bounded = CancellationTokenSource.CreateLinkedTokenSource(ct);
        bounded.CancelAfter(limit);
        using var r = await SendAsync(HttpMethod.Post, path, () => JsonBody(body), bounded.Token, longTransfer: true);
        return await ReadAsync<T>(r, bounded.Token);
    }

    public async Task PostAsync(string path, object? body, CancellationToken ct = default)
    {
        using var r = await SendAsync(HttpMethod.Post, path, () => JsonBody(body), ct);
        if (!r.IsSuccessStatusCode) throw await ErrorAsync(r, ct);
    }

    public async Task<T> PutAsync<T>(string path, object body, CancellationToken ct = default)
    {
        using var r = await SendAsync(HttpMethod.Put, path, () => JsonBody(body), ct);
        return await ReadAsync<T>(r, ct);
    }

    public async Task PutAsync(string path, object body, CancellationToken ct = default)
    {
        using var r = await SendAsync(HttpMethod.Put, path, () => JsonBody(body), ct);
        if (!r.IsSuccessStatusCode) throw await ErrorAsync(r, ct);
    }

    public async Task PutRawAsync(string path, string content, string mediaType, CancellationToken ct = default)
    {
        using var r = await SendAsync(HttpMethod.Put, path, () => new StringContent(content, System.Text.Encoding.UTF8, mediaType), ct);
        if (!r.IsSuccessStatusCode) throw await ErrorAsync(r, ct);
    }

    public async Task<T> PostRawAsync<T>(string path, string content, string mediaType, CancellationToken ct = default)
    {
        using var r = await SendAsync(HttpMethod.Post, path, () => new StringContent(content, System.Text.Encoding.UTF8, mediaType), ct);
        return await ReadAsync<T>(r, ct);
    }

    public async Task<T> DeleteAsync<T>(string path, CancellationToken ct = default)
    {
        using var r = await SendAsync(HttpMethod.Delete, path, null, ct);
        return await ReadAsync<T>(r, ct);
    }

    /// <summary>Borne d'un envoi multipart (voice track) : sans le delai de 15 s des appels ordinaires, mais pas sans limite.</summary>
    public static readonly TimeSpan MultipartLimit = TimeSpan.FromMinutes(10);

    /// <summary>
    /// Envoi multipart (voice track : fiche JSON et WAV). Sans le delai de 15 s des appels ordinaires : un WAV de quelques minutes sur une
    /// liaison lente le depasse, et un depot que le serveur enregistre juste apres le delai etait dit en echec, puis redepose en double. Borne par
    /// <see cref="MultipartLimit"/>.
    /// </summary>
    public async Task<T> PostMultipartAsync<T>(string path, string metaJson, string fileName, Stream file, CancellationToken ct = default)
    {
        using var bounded = CancellationTokenSource.CreateLinkedTokenSource(ct);
        bounded.CancelAfter(MultipartLimit);
        long start = file.CanSeek ? file.Position : 0;
        HttpContent Content()
        {
            var content = new MultipartFormDataContent();
            content.Add(new StringContent(metaJson, System.Text.Encoding.UTF8, "application/json"), "meta");
            var fileContent = new StreamContent(file);
            fileContent.Headers.ContentType = new MediaTypeHeaderValue("audio/wav");
            content.Add(fileContent, "file", fileName);
            return content;
        }
        using var r = await SendAsync(HttpMethod.Post, path, Content, bounded.Token, longTransfer: true, rewind: () => Rewind(file, start));
        return await ReadAsync<T>(r, bounded.Token);
    }

    /// <summary>
    /// Envoie un flux brut en corps de requete (application/octet-stream par defaut) sans delai global, avec la part envoyee (0..1) rapportee
    /// a mesure ; length = taille annoncee (Content-Length). Utilise pour l'ajout de fichiers a la mediatheque (ADR-0035).
    /// </summary>
    public async Task<T> PostStreamAsync<T>(string path, Stream body, long length, IProgress<double>? progress = null, string mediaType = "application/octet-stream", CancellationToken ct = default)
    {
        long start = body.CanSeek ? body.Position : 0;
        HttpContent Content()
        {
            var content = new ProgressStreamContent(body, length, progress);
            content.Headers.ContentType = new MediaTypeHeaderValue(mediaType);
            return content;
        }
        using var r = await SendAsync(HttpMethod.Post, path, Content, ct, longTransfer: true, rewind: () => Rewind(body, start));
        return await ReadAsync<T>(r, ct);
    }

    /// <summary>Un corps en flux ne se rejoue que si le flux sait revenir a son debut.</summary>
    private static bool Rewind(Stream stream, long start)
    {
        if (!stream.CanSeek) return false;
        stream.Position = start;
        return true;
    }

    /// <summary>
    /// Telecharge une ressource vers un fichier local sans delai global, avec la part recue (0..1) rapportee a mesure, et reprise d'un
    /// telechargement interrompu : un « .part » deja present est complete par une requete de plage (Range) quand le serveur repond 206,
    /// sinon repris du debut. Ecriture atomique : le fichier final n'apparait qu'entier.
    /// </summary>
    public async Task DownloadFileAsync(string path, string localPath, IProgress<double>? progress = null, CancellationToken ct = default)
    {
        Directory.CreateDirectory(Path.GetDirectoryName(Path.GetFullPath(localPath))!);
        string tmp = localPath + ".part";
        long existing = 0;
        try { if (File.Exists(tmp)) existing = new FileInfo(tmp).Length; } catch (Exception) { existing = 0; }
        for (int attempt = 0; ; attempt++)
        {
            using var r = await SendAsync(HttpMethod.Get, path, null, ct, HttpCompletionOption.ResponseHeadersRead, longTransfer: true,
                configure: request => { if (existing > 0) request.Headers.Range = new RangeHeaderValue(existing, null); });
            if (r.StatusCode == HttpStatusCode.RequestedRangeNotSatisfiable && existing > 0 && attempt == 0)
            {
                // Le « .part » depasse le fichier du serveur (fichier remplace) : on repart de zero.
                existing = 0;
                continue;
            }
            if (!r.IsSuccessStatusCode) throw await ErrorAsync(r, ct);
            bool resume = r.StatusCode == HttpStatusCode.PartialContent && existing > 0;
            long done = resume ? existing : 0;
            long total = r.Content.Headers.ContentLength is { } len ? done + len : -1;
            progress?.Report(total > 0 ? Math.Min(1d, (double)done / total) : 0);
            await using (var fs = new FileStream(tmp, resume ? FileMode.Append : FileMode.Create, FileAccess.Write, FileShare.None, 1 << 16))
            await using (var body = await r.Content.ReadAsStreamAsync(ct))
            {
                var buffer = new byte[1 << 16];
                int n;
                while ((n = await body.ReadAsync(buffer, ct)) > 0)
                {
                    await fs.WriteAsync(buffer.AsMemory(0, n), ct);
                    done += n;
                    if (total > 0) progress?.Report(Math.Min(1d, (double)done / total));
                }
            }
            File.Move(tmp, localPath, overwrite: true);
            progress?.Report(1);
            return;
        }
    }

    /// <summary>Corps HTTP qui recopie un flux par blocs de 64 Ko et rapporte la part envoyee ; la longueur est annoncee pour que le serveur verifie la reception complete.</summary>
    private sealed class ProgressStreamContent : HttpContent
    {
        private readonly Stream _source;
        private readonly long _length;
        private readonly IProgress<double>? _progress;

        public ProgressStreamContent(Stream source, long length, IProgress<double>? progress)
        {
            _source = source;
            _length = length;
            _progress = progress;
        }

        protected override Task SerializeToStreamAsync(Stream stream, System.Net.TransportContext? context) => SerializeToStreamAsync(stream, context, CancellationToken.None);

        protected override async Task SerializeToStreamAsync(Stream stream, System.Net.TransportContext? context, CancellationToken ct)
        {
            var buffer = new byte[1 << 16];
            long sent = 0;
            int n;
            _progress?.Report(0);
            while ((n = await _source.ReadAsync(buffer, ct)) > 0)
            {
                await stream.WriteAsync(buffer.AsMemory(0, n), ct);
                sent += n;
                if (_length > 0) _progress?.Report(Math.Min(1d, (double)sent / _length));
            }
            await stream.FlushAsync(ct);
            _progress?.Report(1);
        }

        protected override bool TryComputeLength(out long length)
        {
            length = _length;
            return _length > 0;
        }
    }

    /// <summary>Telecharge un fichier de la mediatheque vers un chemin local (ecriture atomique).</summary>
    public async Task DownloadMediaAsync(long mediaItemId, string localPath, CancellationToken ct = default)
    {
        using var r = await SendAsync(HttpMethod.Get, $"/api/media/{mediaItemId}/file", null, ct, HttpCompletionOption.ResponseHeadersRead);
        if (!r.IsSuccessStatusCode) throw await ErrorAsync(r, ct);
        Directory.CreateDirectory(Path.GetDirectoryName(Path.GetFullPath(localPath))!);
        string tmp = localPath + ".part";
        await using (var fs = new FileStream(tmp, FileMode.Create, FileAccess.Write, FileShare.None, 1 << 16)) await r.Content.CopyToAsync(fs, ct);
        File.Move(tmp, localPath, overwrite: true);
    }

    // ------------------------------------------------------------------ envoi commun : jeton, 401, rejeu unique

    /// <summary>
    /// Toutes les requetes passent ici. Session expiree : un appel authentifie echoue sans partir (aucune requete refusee de plus cote
    /// serveur). 401 sur un appel authentifie alors que le poste se croyait connecte : <see cref="TryRecoverAsync"/> puis, s'il a abouti, un
    /// seul rejeu (corps reconstruit par <paramref name="content"/> ; un flux non rembobinable n'est pas rejoue). Jamais de boucle ; les
    /// routes /api/auth/* ne sont jamais rejouees.
    /// </summary>
    private async Task<HttpResponseMessage> SendAsync(HttpMethod method, string path, Func<HttpContent?>? content, CancellationToken ct,
        HttpCompletionOption completion = HttpCompletionOption.ResponseContentRead, bool longTransfer = false, Action<HttpRequestMessage>? configure = null, Func<bool>? rewind = null)
    {
        bool session = NeedsSession(path);
        if (session && IsSessionExpired) throw SessionExpiredError();
        var client = longTransfer ? LongTransfers : _http;
        string? sent = BearerFor(path);
        var response = await client.SendAsync(Build(method, path, content, sent, configure), completion, ct);
        if (response.StatusCode != HttpStatusCode.Unauthorized || !session || sent is null || Token is null) return response;
        if (!await TryRecoverAsync(sent, ct) || (rewind is not null && !rewind())) return response;
        response.Dispose();
        return await client.SendAsync(Build(method, path, content, BearerFor(path), configure), completion, ct);
    }

    private static HttpRequestMessage Build(HttpMethod method, string path, Func<HttpContent?>? content, string? bearer, Action<HttpRequestMessage>? configure)
    {
        var request = new HttpRequestMessage(method, path) { Content = content?.Invoke() };
        if (bearer is not null) request.Headers.Authorization = new AuthenticationHeaderValue("Bearer", bearer);
        configure?.Invoke(request);
        return request;
    }

    private static HttpContent JsonBody(object? body) => JsonContent.Create(body, Json.GetTypeInfo(body?.GetType() ?? typeof(object)));

    private static string Normalize(string path) => path.StartsWith('/') ? path : "/" + path;

    /// <summary>Appel qui depend de la session : tout sauf l'authentification, la sante, la version et le flux de mise a jour.</summary>
    private static bool NeedsSession(string path)
    {
        string p = Normalize(path);
        return !(p.StartsWith("/api/auth/", StringComparison.OrdinalIgnoreCase) || p.StartsWith("/api/health", StringComparison.OrdinalIgnoreCase)
            || p.StartsWith("/api/version", StringComparison.OrdinalIgnoreCase) || p.StartsWith("/updates/", StringComparison.OrdinalIgnoreCase));
    }

    /// <summary>
    /// Jeton a poser : aucun sur la connexion, sa deuxieme etape et la reprise sans mot de passe (elles en produisent un) ; le code redemande sur une session ouverte (contrat 1.23) se donne,
    /// lui, avec le jeton de cette session.
    /// </summary>
    private string? BearerFor(string path)
    {
        string p = Normalize(path);
        if (p.StartsWith("/api/auth/totp/session", StringComparison.OrdinalIgnoreCase)) return _bearer;
        return p.StartsWith("/api/auth/login", StringComparison.OrdinalIgnoreCase) || p.StartsWith("/api/auth/totp/", StringComparison.OrdinalIgnoreCase)
            || p.StartsWith("/api/auth/resume", StringComparison.OrdinalIgnoreCase) ? null : _bearer;
    }

    private async Task<T> ReadAsync<T>(HttpResponseMessage r, CancellationToken ct)
    {
        if (!r.IsSuccessStatusCode) throw await ErrorAsync(r, ct);
        if (r.StatusCode == HttpStatusCode.NoContent) return default!;
        return (await r.Content.ReadFromJsonAsync(Info<T>(), ct))!;
    }

    private async Task<ApiException> ErrorAsync(HttpResponseMessage r, CancellationToken ct)
    {
        string raw = "";
        ApiErrorDto? error = null;
        try
        {
            raw = await r.Content.ReadAsStringAsync(ct);
            if (raw.TrimStart().StartsWith('{')) error = JsonSerializer.Deserialize(raw, Info<ApiErrorDto>());
        }
        catch (Exception) { }
        var exception = new ApiException(r.StatusCode, error, raw, sessionExpired: r.StatusCode == HttpStatusCode.Unauthorized && IsSessionExpired);
        // Le serveur attend le code du telephone (contrat 1.23) : l'ecran le demande, une fois jusqu'au code ; rien n'a ete change.
        if (exception.IsCodeDue && Token is not null && Interlocked.Exchange(ref _codeDue, 1) == 0) CodeDue?.Invoke();
        return exception;
    }

    /// <summary>Adresse du WebSocket d'une station (ws:// ou wss://), jeton courant en parametre : une reconnexion apres renouvellement prend le jeton neuf.</summary>
    public Uri WebSocketUri(string stationCode)
    {
        var b = new UriBuilder(BaseAddress) { Scheme = BaseAddress.Scheme == "https" ? "wss" : "ws", Path = $"/ws/stations/{stationCode}", Query = $"access_token={Uri.EscapeDataString(Token ?? "")}&contract={ContractVersion.Full}" };
        return b.Uri;
    }

    public void Dispose()
    {
        _http.Dispose();
        _uploads?.Dispose();
        _handler.Dispose();
        _refreshGate.Dispose();
    }

    internal sealed record MeResponse(UserDto User, List<StationSummaryDto> Stations);
}

/// <summary>
/// Dates d'un jeton JWT compact lues sans verifier la signature (champs iat et exp de la charge utile base64url) : elles servent a planifier
/// le renouvellement d'un jeton repris, jamais a lui faire confiance (c'est le serveur qui juge).
/// </summary>
public static class TokenTimes
{
    public static (DateTime? IssuedUtc, DateTime? ExpiresUtc) Read(string? token)
    {
        if (string.IsNullOrEmpty(token)) return (null, null);
        var parts = token.Split('.');
        if (parts.Length != 3) return (null, null);
        try
        {
            string p = parts[1].Replace('-', '+').Replace('_', '/');
            switch (p.Length % 4) { case 2: p += "=="; break; case 3: p += "="; break; }
            using var doc = JsonDocument.Parse(Convert.FromBase64String(p));
            var root = doc.RootElement;
            if (root.ValueKind != JsonValueKind.Object) return (null, null);
            DateTime? Seconds(string name) => root.TryGetProperty(name, out var v) && v.ValueKind == JsonValueKind.Number && v.TryGetInt64(out long s) ? DateTimeOffset.FromUnixTimeSeconds(s).UtcDateTime : null;
            return (Seconds("iat"), Seconds("exp"));
        }
        catch (Exception) { return (null, null); }
    }
}
