using System.Collections.ObjectModel;
using System.Globalization;
using CommunityToolkit.Mvvm.ComponentModel;
using CommunityToolkit.Mvvm.Input;
using Radio.Client.Core;
using Radio.Client.Core.Api;
using Radio.Contracts;

namespace Radio.Client.Presentation.ViewModels;

/// <summary>
/// Resultat d'une connexion reussie : le client API authentifie et la station choisie. <paramref name="Keeper"/> : ce que « Rester connecté » garde (contrat 1.23) ; la session ouverte s'en sert
/// pour se terminer (« Se déconnecter ») et pour se rouvrir (reconnexion, code du telephone).
/// </summary>
public sealed record ConnectionResult(ApiClient Api, StationSummaryDto Station, ClientConfig Config, bool StudioLocal, SessionKeeper? Keeper = null);

/// <summary>Ou s'ecrit une erreur de l'ecran de connexion : sous le champ concerne (regle « erreur sous le champ »), sinon au-dessus de l'action.</summary>
public enum ConnectErrorPlace
{
    /// <summary>Au-dessus de l'action principale (erreur sans champ precis).</summary>
    General,
    /// <summary>Sous l'adresse du serveur : injoignable, certificat refuse, version incompatible.</summary>
    Server,
    /// <summary>Sous le mot de passe : identifiants refuses, compte desactive, mauvais compte en reconnexion.</summary>
    Credentials,
    /// <summary>Sous l'antenne et le mode : aucune station autorisee, studio local refuse.</summary>
    Antenna,
    /// <summary>Sous le champ du code : code refuse, deja utilise, trop d'essais (contrat 1.20).</summary>
    SecondFactor,
}

/// <summary>Ou en est la connexion : le mot de passe, puis, quand le serveur l'exige (contrat 1.20, ADR-0056 du serveur), le code ou le premier enrolement.</summary>
public enum ConnectStep
{
    /// <summary>Serveur, compte, mot de passe.</summary>
    Credentials,
    /// <summary>Mot de passe accepte, le compte a une appli reliee : code a 6 chiffres ou code de secours.</summary>
    Code,
    /// <summary>Mot de passe accepte, pas d'appli reliee : instructions, QR code, premier code. Aucun acces avant.</summary>
    Enroll,
    /// <summary>Enrolement confirme, session ouverte : les codes de secours, cette seule fois.</summary>
    RecoveryCodes,
    /// <summary>
    /// Code du telephone redemande sur une session (contrat 1.23) : a la reprise « Rester connecté » quand il est du, ou sur l'antenne ouverte a l'echeance. Jamais le mot de passe.
    /// </summary>
    SessionCode,
}

/// <summary>Un mode d'antenne propose a la connexion, ecrit en toutes lettres : ce qui joue l'antenne.</summary>
public sealed record ConnectModeOption(bool StudioLocal, string Title, string Detail);

/// <summary>
/// Ecran de connexion : adresse du serveur, compte, mot de passe (jamais conserve), puis choix de la station parmi celles
/// autorisees ; une seule antenne par session. La session ne se garde entre deux demarrages que par « Rester connecté » (voir plus bas), jamais en clair.
/// Mode demonstration si aucun serveur n'est configure. Bascule automatique vers https (ADR-0039) : une adresse en
/// http interroge /api/health ; si le serveur annonce TLS, le poste retente en https en exigeant l'empreinte annoncee, enregistre
/// la nouvelle adresse et l'ecrit ; si le port https est injoignable, il reste en http et le dit. Second facteur (contrat 1.20) : le mot de passe accepte n'ouvre rien tant que le code n'est
/// pas passe ; le mot de passe est oublie des cette etape, seul le jeton court du serveur reste en memoire.
/// « Rester connecté » (contrat 1.23) : coche, le poste garde son jeton de renouvellement protege par le systeme (<see cref="SessionKeeper"/>) et se rouvre au demarrage sans mot de passe, avec
/// le code du telephone s'il est du ; decoche, rien n'est garde. Face a un serveur plus ancien, seul le jeton porteur est garde, jusqu'a sa fin, comme avant.
/// </summary>
public sealed partial class ConnectViewModel : ObservableObject
{
    private readonly ClientConfig _config;
    private readonly SessionKeeper _keeper;
    private readonly Func<Uri, ApiClient> _apiFactory;
    /// <summary>Jeton de renouvellement de la reprise en cours, quand le serveur demande le code avant de la rouvrir.</summary>
    private string? _resumeToken;
    /// <summary>Ecran du code redemande sur l'antenne ouverte (<see cref="ForSessionCode"/>) : ni mot de passe, ni choix d'antenne.</summary>
    private bool _sessionCodeOnly;
    /// <summary>Session ouverte par l'enrolement, en attendant que les codes de secours soient notes.</summary>
    private LoginResponse? _pendingLogin;
    private ApiClient? _api;
    /// <summary>Client de l'antenne ouverte dont la session a expire (mode reconnexion) ; null a l'ouverture du poste.</summary>
    private readonly ApiClient? _reconnect;
    /// <summary>Client de la connexion en cours pendant le second facteur : pas encore authentifie ; c'est <see cref="_reconnect"/> en reconnexion.</summary>
    private ApiClient? _secondFactorApi;
    /// <summary>Jeton court de cette connexion, rendu par le serveur avec le mot de passe accepte.</summary>
    private string? _challenge;
    /// <summary>Codes de secours restants, a dire une fois la session ouverte quand un code de secours vient de servir.</summary>
    private int? _recoveryCodesLeft;

    /// <param name="certificates">Politique de certificat du poste : ses avis (« Nouveau serveur : empreinte … enregistrée ») s'ecrivent sur l'ecran ; null dans les tests sans TLS.</param>
    /// <param name="keeper">Ce que « Rester connecté » garde (contrat 1.23) ; null : celui de cette configuration (fichier session.dat a cote de client.json).</param>
    public ConnectViewModel(ClientConfig config, Func<Uri, ApiClient>? apiFactory = null, ServerCertificatePolicy? certificates = null, SessionKeeper? keeper = null)
    {
        _config = config;
        _keeper = keeper ?? new SessionKeeper(config);
        _apiFactory = apiFactory ?? (u => new ApiClient(u, certificates: certificates));
        _serverUrl = config.ServerUrl;
        _username = config.LastUser ?? "";
        _studioLocal = string.Equals(config.AirMode, "StudioLocal", StringComparison.OrdinalIgnoreCase);
        _staySignedIn = config.StaySignedIn;
        if (certificates is not null) certificates.Notice += m => CertificateNotice = m;
    }

    /// <summary>
    /// Reconnexion apres une session expiree (bouton « Se reconnecter » du bandeau, ADR-0016) : meme ecran, serveur de l'antenne ouverte
    /// (non modifiable), identifiant prerempli, seul le mot de passe est demande. La connexion se fait sur le client API de l'antenne : le
    /// jeton neuf remplace l'expire, heartbeat, sondages et WebSocket repartent (<see cref="ApiClient.SessionRestored"/>), sans choix
    /// d'antenne ni fermeture de la fenetre d'antenne (le studio local continue de jouer).
    /// </summary>
    public static ConnectViewModel ForReconnect(ClientConfig config, ApiClient live, bool supportsSecondFactor = true, SessionKeeper? keeper = null)
        => new(config, live, keeper) { SupportsSecondFactor = supportsSecondFactor };

    /// <summary>
    /// Code du telephone redemande sur l'antenne ouverte (contrat 1.23) : le meme ecran, dans le meme volet que la reconnexion, avec le seul champ du code. L'antenne continue pendant la
    /// saisie ; le code accepte rend ses gestes a la session (<see cref="ApiClient.ConfirmSessionCodeAsync"/>), sans mot de passe ni choix d'antenne. Un compte qui n'a plus de telephone
    /// relie repasse par le mot de passe, sur le meme volet.
    /// </summary>
    public static ConnectViewModel ForSessionCode(ClientConfig config, ApiClient live, SessionKeeper? keeper = null)
    {
        var screen = new ConnectViewModel(config, live, keeper) { _sessionCodeOnly = true };
        screen.Step = ConnectStep.SessionCode;
        screen.Status = "";
        return screen;
    }

    private ConnectViewModel(ClientConfig config, ApiClient live, SessionKeeper? keeper) : this(config, _ => throw new InvalidOperationException("Reconnexion : le client de l'antenne sert tel quel"), null, keeper)
    {
        _reconnect = live;
        _serverUrl = live.BaseAddress.ToString().TrimEnd('/');
        _username = live.User?.Username ?? config.LastUser ?? "";
        _status = "Session expirée : entrez votre mot de passe pour reprendre la télécommande.";
    }

    /// <summary>Mode reconnexion : l'ecran rouvre la session de l'antenne ouverte au lieu d'en ouvrir une.</summary>
    public bool IsReconnect => _reconnect is not null;
    /// <summary>L'adresse du serveur se saisit a l'ouverture du poste seulement (ni connecte, ni en reconnexion).</summary>
    public bool CanEditServer => !IsAuthenticated && !IsReconnect && Step == ConnectStep.Credentials;

    /// <summary>Titre de l'ecran : « Radio Playout », la reconnexion, ou l'etape du second facteur.</summary>
    public string Heading => Step switch
    {
        ConnectStep.Code => TotpGuide.CodeTitle,
        ConnectStep.Enroll => TotpGuide.EnrollTitle,
        ConnectStep.RecoveryCodes => TotpGuide.RecoveryTitle,
        ConnectStep.SessionCode => TotpGuide.ReverifyTitle,
        _ => IsReconnect ? "Reconnexion" : "Radio Playout",
    };

    /// <summary>Phrase sous le titre.</summary>
    public string Subheading => Step switch
    {
        ConnectStep.Code => TotpGuide.CodeIntro,
        ConnectStep.Enroll => TotpGuide.EnrollIntro,
        ConnectStep.RecoveryCodes => TotpGuide.RecoveryIntro,
        // A la reprise, le client n'a pas encore de reponse de connexion : l'intervalle n'est pas connu, la phrase s'en passe.
        ConnectStep.SessionCode => TotpGuide.ReverifyIntro((_reconnect ?? _secondFactorApi)?.SecondFactorMinutes),
        _ => IsReconnect ? "Rien n'est coupé : l'antenne continue pendant que vous vous reconnectez." : "Connectez ce poste au serveur d'antenne de votre station.",
    };

    /// <summary>Code redemande sur l'antenne ouverte : ce que fait le poste en attendant (il regarde, l'antenne qu'il tient continue).</summary>
    public bool ShowSessionCodeWaiting => Step == ConnectStep.SessionCode && _sessionCodeOnly;
    public string SessionCodeWaiting => TotpGuide.ReverifyWaiting;

    /// <summary>Infobulle de « Plus tard » : ce qui reste en attente, et comment y revenir.</summary>
    public string CancelReconnectTip => _sessionCodeOnly
        ? "Le code reste attendu : le bandeau en haut de l'écran permet de revenir ici. En attendant, ce poste regarde sans rien changer"
        : "La session reste expirée : le bandeau en haut de l'écran permet de revenir ici";

    /// <summary>« Retour » (au mot de passe), ou « Changer de compte » a la reprise ; absent sur l'antenne ouverte, ou « Plus tard » suffit.</summary>
    public bool ShowCodeBack => !(Step == ConnectStep.SessionCode && _sessionCodeOnly);
    public string CodeBackLabel => Step == ConnectStep.SessionCode ? "Changer de compte" : "Retour";

    /// <summary>
    /// « Rester connecté » (contrat 1.23) : coche, ce poste se rouvrira sans mot de passe ; la case reprend le dernier choix. Le code du telephone reste demande ; sur un poste partage, a
    /// laisser decoche.
    /// </summary>
    [ObservableProperty][NotifyPropertyChangedFor(nameof(StaySignedInHint))] private bool _staySignedIn;

    /// <summary>Ce que la case change, ecrit sous elle.</summary>
    public string StaySignedInHint => StaySignedIn
        ? "Ce poste se rouvrira sans mot de passe. Le code de votre téléphone reste demandé régulièrement. « Se déconnecter » l'oublie."
        : "Au prochain démarrage, le mot de passe sera redemandé. Sur un poste partagé, laissez décoché.";

    /// <summary>Le client sait montrer le second facteur ; faux pour l'ancien client Windows : il dit alors quoi faire au lieu d'attendre un code qu'il ne peut pas demander.</summary>
    public bool SupportsSecondFactor { get; init; } = true;

    /// <summary>Etape courante de la connexion.</summary>
    [ObservableProperty]
    [NotifyPropertyChangedFor(nameof(Heading), nameof(Subheading), nameof(CanEditServer), nameof(IsSecondFactorStep), nameof(ShowCredentials), nameof(ShowCodeStep), nameof(ShowEnrollStep), nameof(ShowRecoveryStep), nameof(ShowCodeEntry), nameof(ShowDemo), nameof(ShowCancelReconnect),
        nameof(ShowSessionCodeWaiting), nameof(ShowCodeBack), nameof(CodeBackLabel))]
    private ConnectStep _step;

    /// <summary>Un des ecrans du second facteur : serveur et demonstration s'effacent, une seule chose a faire.</summary>
    public bool IsSecondFactorStep => Step != ConnectStep.Credentials;
    /// <summary>La demonstration se propose a l'ouverture du poste seulement : jamais pendant un second facteur, ni sur une antenne ouverte.</summary>
    public bool ShowDemo => !IsSecondFactorStep && !IsReconnect;
    /// <summary>En reconnexion, on peut remettre a plus tard, sauf devant les codes de secours : ils ne se montrent qu'une fois, et la session est deja rouverte.</summary>
    public bool ShowCancelReconnect => IsReconnect && Step != ConnectStep.RecoveryCodes;
    public bool ShowCredentials => !IsAuthenticated && Step == ConnectStep.Credentials;
    /// <summary>Le compte et l'aide des codes de secours : a la connexion et quand le code est redemande.</summary>
    public bool ShowCodeStep => Step is ConnectStep.Code or ConnectStep.SessionCode;
    public bool ShowEnrollStep => Step == ConnectStep.Enroll;
    public bool ShowRecoveryStep => Step == ConnectStep.RecoveryCodes;
    /// <summary>Le champ du code et son bouton : a la connexion, a l'enrolement et quand le code est redemande.</summary>
    public bool ShowCodeEntry => Step is ConnectStep.Code or ConnectStep.Enroll or ConnectStep.SessionCode;

    /// <summary>Code a 6 chiffres, ou code de secours ; jamais conserve.</summary>
    [ObservableProperty] private string _totpCode = "";

    /// <summary>Cle et QR code de l'enrolement en cours ; rendus par le serveur tant que l'enrolement n'est pas confirme.</summary>
    [ObservableProperty][NotifyPropertyChangedFor(nameof(EnrollmentKey), nameof(QrRows), nameof(EnrollmentAccount))] private TotpEnrollmentDto? _enrollment;

    /// <summary>Clé groupee par quatre, plus facile a recopier ; les applis ignorent les espaces.</summary>
    public string EnrollmentKey => Enrollment is { } e ? string.Join(' ', e.Secret.Chunk(4).Select(c => new string(c))) : "";
    public IReadOnlyList<string>? QrRows => Enrollment?.QrRows;
    /// <summary>« Compte : julie », pour reconnaitre la ligne dans l'appli.</summary>
    public string EnrollmentAccount => Enrollment is { } e ? $"Compte : {e.Account}" : "";

    /// <summary>Les codes de secours, l'un sous l'autre, montres une seule fois ; effaces de la memoire en quittant l'ecran.</summary>
    [ObservableProperty] private string _recoveryCodesText = "";

    /// <summary>Le compte qui demande un code : on sait pour qui on le saisit.</summary>
    public string SecondFactorAccount => $"Compte : {Username.Trim()}";

    /// <summary>Reconnexion reussie (mode reconnexion) : la vue se ferme, l'antenne reprend la main.</summary>
    public event Action? Reconnected;
    /// <summary>L'operateur remet la reconnexion a plus tard (mode reconnexion) : la vue se ferme, la session reste expiree.</summary>
    public event Action? ReconnectCancelled;

    [ObservableProperty][NotifyPropertyChangedFor(nameof(IsEncrypted), nameof(TransportLabel), nameof(TransportDetail))] private string _serverUrl;
    [ObservableProperty] private string _username;
    [ObservableProperty] private string _password = "";
    [ObservableProperty][NotifyPropertyChangedFor(nameof(SelectedMode))] private bool _studioLocal;
    [ObservableProperty] private bool _isBusy;
    [ObservableProperty][NotifyPropertyChangedFor(nameof(InfoText))] private string _status = "";
    [ObservableProperty][NotifyPropertyChangedFor(nameof(ShowServerError), nameof(ShowLoginError), nameof(ShowAntennaError), nameof(ShowGeneralError), nameof(ShowCodeError), nameof(InfoText))] private bool _hasError;
    /// <summary>Ou s'ecrit l'erreur courante (<see cref="Status"/> quand <see cref="HasError"/>).</summary>
    [ObservableProperty][NotifyPropertyChangedFor(nameof(ShowServerError), nameof(ShowLoginError), nameof(ShowAntennaError), nameof(ShowGeneralError), nameof(ShowCodeError))] private ConnectErrorPlace _errorPlace;
    [ObservableProperty][NotifyPropertyChangedFor(nameof(HasStations), nameof(CanEditServer), nameof(ShowLoginError), nameof(ShowGeneralError), nameof(ShowCredentials))] private bool _isAuthenticated;
    [ObservableProperty][NotifyPropertyChangedFor(nameof(ConnectLabel), nameof(ShowSelectedHosting), nameof(SelectedHostingText))] private StationSummaryDto? _selectedStation;
    [ObservableProperty] private string _serverInfo = "";

    /// <summary>Les deux modes, en toutes lettres (le choix qui change le plus la regie, au niveau de l'antenne).</summary>
    public static IReadOnlyList<ConnectModeOption> Modes { get; } = new[]
    {
        new ConnectModeOption(false, "Télécommande", "Le serveur joue l'antenne ; ce poste la pilote."),
        new ConnectModeOption(true, "Studio local", "Ce poste joue l'antenne sur sa carte son (avec le droit de prendre l'antenne)."),
    };

    /// <summary>Mode choisi (liste de deux cartes) ; lie a <see cref="StudioLocal"/>.</summary>
    public ConnectModeOption SelectedMode
    {
        get => Modes[StudioLocal ? 1 : 0];
        set { if (value is not null) StudioLocal = value.StudioLocal; }
    }

    /// <summary>Libelle de l'action verte une fois connecte : « Ouvrir l'antenne RADIO ».</summary>
    public string ConnectLabel => SelectedStation is { } s ? $"Ouvrir l'antenne {s.Code}" : "Ouvrir l'antenne";

    /// <summary>
    /// La station choisie existe mais son antenne ne tourne pas sur le serveur (contrat 1.15 : arretee, en demarrage, en attente, en erreur) :
    /// on peut l'ouvrir quand meme, une phrase sous la liste dit ce qui marche et ce que montrera l'ecran Antenne.
    /// </summary>
    public bool ShowSelectedHosting => SelectedStation is { State: { Length: > 0 } state } && state != StationHostingStates.OnAir;

    /// <summary>
    /// « L'antenne de TEST-1 est arrêtée sur le serveur. Vous pouvez l'ouvrir… » (la raison est deja ecrite sous la station, dans la liste).
    /// </summary>
    public string SelectedHostingText => SelectedStation is not { State: { Length: > 0 } state } s || state == StationHostingStates.OnAir ? ""
        : $"L'antenne de {s.Code} est {Services.StationHostingText.Words(state)} sur le serveur. "
          + "Vous pouvez l'ouvrir : la Médiathèque, la Programmation et la préparation des voix fonctionnent ; l'écran Antenne dira quand elle tourne.";

    /// <summary>Relit l'etat des stations (GET /api/stations, contrat 1.15) sans changer la station choisie : une antenne qui demarre passe a « À L'ANTENNE ».</summary>
    [RelayCommand(CanExecute = nameof(CanRefreshStations))]
    private async Task RefreshStations()
    {
        if (_api is not { } api) return;
        await RunAsync(async () =>
        {
            string? selected = SelectedStation?.Code;
            var list = await api.StationsAsync();
            FillStations(list);
            SelectedStation = Stations.FirstOrDefault(s => s.Code == selected) ?? Stations.FirstOrDefault();
            OnPropertyChanged(nameof(HasStations));
        });
    }

    private bool CanRefreshStations() => !IsBusy && IsAuthenticated && !IsReconnect;

    public bool ShowServerError => HasError && ErrorPlace == ConnectErrorPlace.Server;
    public bool ShowLoginError => HasError && ErrorPlace == ConnectErrorPlace.Credentials && !IsAuthenticated;
    public bool ShowAntennaError => HasError && ErrorPlace == ConnectErrorPlace.Antenna;
    public bool ShowCodeError => HasError && ErrorPlace == ConnectErrorPlace.SecondFactor;
    /// <summary>Erreur sans champ precis (ou dont le champ n'est plus affiche) : au-dessus de l'action.</summary>
    public bool ShowGeneralError => HasError && (ErrorPlace == ConnectErrorPlace.General || (ErrorPlace == ConnectErrorPlace.Credentials && IsAuthenticated));
    /// <summary>Information (pas une erreur) sous l'action : « Connecté. Choisissez l'antenne. », « Déconnecté. » ; vide en erreur.</summary>
    public string InfoText => HasError ? "" : Status;
    /// <summary>Mise a jour du poste (ADR-0037) : la vue lie la ligne de telechargement et les boutons Redemarrer / Plus tard ; null dans les tests.</summary>
    [ObservableProperty] private Services.AppUpdateService? _updates;
    /// <summary>Bascule http → https : « Connexion chiffrée activée (…) », ou l'avertissement quand le port TLS annonce est injoignable.</summary>
    [ObservableProperty] private string _transportNotice = "";
    /// <summary>Vrai quand <see cref="TransportNotice"/> est un avertissement (reste en clair alors que le serveur propose TLS).</summary>
    [ObservableProperty] private bool _hasTransportWarning;
    /// <summary>Avis de la politique de certificat (premier contact enregistre).</summary>
    [ObservableProperty] private string _certificateNotice = "";

    /// <summary>Les stations du compte dans l'ordre de ce poste (<see cref="ClientConfig.StationOrder"/>) ; la barre de titre de l'antenne ouverte partage cette liste.</summary>
    public ObservableCollection<StationSummaryDto> Stations { get; } = new();

    /// <summary>Remplit <see cref="Stations"/> dans l'ordre de ce poste : les stations rangees d'abord, une station inconnue ensuite, dans l'ordre du serveur.</summary>
    private void FillStations(IEnumerable<StationSummaryDto> fromServer)
    {
        Stations.Clear();
        foreach (var s in StationOrdering.Sort(fromServer, s => s.Code, _config.StationOrder)) Stations.Add(s);
    }
    public bool HasStations => IsAuthenticated && Stations.Count > 0;
    /// <summary>« Julie Martin » une fois connecte (l'identifiant saisi tant que le serveur n'a pas dit qui).</summary>
    public string UserLabel => _api?.User is { } u ? u.DisplayName : Username.Trim();
    /// <summary>Version du contrat d'API (diagnostic) ; jamais ecrite a l'ecran (regle T1).</summary>
    public string Version => ContractVersion.Full;
    /// <summary>Version du poste, au pied de l'ecran (« Ce poste : version 0.2.12 »).</summary>
    public string AppVersion => Services.ClientVersion.Current;
    /// <summary>Pied de l'ecran : « Ce poste : version 0.2.12 », puis la version du serveur une fois lue.</summary>
    public string VersionLine => ServerInfo.Length == 0 ? $"Ce poste : version {AppVersion}" : $"Ce poste : version {AppVersion} · {ServerInfo}";

    partial void OnServerInfoChanged(string value) => OnPropertyChanged(nameof(VersionLine));

    /// <summary>L'adresse saisie est en https : REST et WebSocket chiffres.</summary>
    public bool IsEncrypted => Uri.TryCreate(ServerUrl?.Trim(), UriKind.Absolute, out var u) && u.Scheme == Uri.UriSchemeHttps;
    /// <summary>Etat ecrit de la liaison (jamais une couleur seule) : « Chiffré » / « Non chiffré ».</summary>
    public string TransportLabel => IsEncrypted ? "Chiffré" : "Non chiffré";
    /// <summary>Complement : certificat enregistre et depuis quand, ou ce qui se passera en http.</summary>
    public string TransportDetail
    {
        get
        {
            if (!Uri.TryCreate(ServerUrl?.Trim(), UriKind.Absolute, out var u)) return "";
            if (u.Scheme != Uri.UriSchemeHttps) return "http : le poste basculera en https à la connexion si le serveur le propose.";
            var trusted = _config.FindTrustedServer(u.Host, u.Port);
            return trusted is null
                ? "https : le certificat du serveur sera enregistré au premier contact."
                : $"https : certificat du serveur enregistré le {trusted.FirstSeenUtc.ToLocalTime().ToString("dd/MM/yyyy HH:mm", CultureInfo.CurrentCulture)}.";
        }
    }

    /// <summary>Connexion aboutie : la vue ferme l'ecran et lance l'antenne.</summary>
    public event Action<ConnectionResult>? Connected;
    public event Action? DemoRequested;

    /// <summary>Reprise lancee au premier affichage de l'ecran (<see cref="StartAsync"/>) ; null avant.</summary>
    private Task? _startup;

    /// <summary>
    /// Premier affichage de l'ecran de connexion, au lancement du poste (ConnectView a son chargement, comme ConnectWindow de l'ancien client Windows) : la reprise de la session gardee par « Rester
    /// connecté » (<see cref="TryResumeAsync"/>), une seule fois par ecran. L'ecran qui revient ensuite (« Se déconnecter », antenne qui n'a pas pu s'ouvrir) ne reprend rien ; la reconnexion
    /// et le code redemande sur l'antenne ouverte non plus (<see cref="TryResumeAsync"/> les ignore). Rien ne lancait la reprise dans le poste Avalonia, le poste relance
    /// redemandait le mot de passe et le code malgre la case cochee.
    /// </summary>
    public Task StartAsync() => _startup ??= TryResumeAsync();

    /// <summary>
    /// Au lancement : reprend la session gardee par « Rester connecté » (contrat 1.23 : le jeton de renouvellement, sans mot de passe ; le code du telephone s'il est du), ou, gardee face a
    /// un serveur plus ancien, son jeton porteur tant qu'il vit. Rien de garde : l'ecran attend le mot de passe. Session terminee sur le serveur : elle est oubliee.
    /// </summary>
    public async Task TryResumeAsync()
    {
        if (IsReconnect || !_config.HasServer) return;
        var kept = _keeper.Load();
        // Un jeton laisse en clair par un poste anterieur vient de passer dans le coffre : la case suit.
        StaySignedIn = _config.StaySignedIn;
        if (kept is null) return;
        // Pendant la reprise, l'action est grisee : l'ecran dit pourquoi (un serveur lent ou injoignable peut la faire durer le delai des appels).
        Username = kept.Username;
        SetStatus("Reprise de la session gardée sur ce poste…", false);
        await RunAsync(async () =>
        {
            var api = await OpenAsync(new Uri(_config.ServerUrl));
            try
            {
                var info = await api.VersionAsync();
                ServerInfo = $"serveur {info.Version}";
            }
            catch (ApiException ex) when (ex.IsContractMismatch)
            {
                api.Dispose();
                throw Incompatible();
            }
            catch (Exception) { api.Dispose(); throw; }
            if (kept.RenewalToken is { } renewal)
            {
                LoginResponse resumed;
                try { resumed = await api.ResumeSessionAsync(renewal, _config.ClientName); }
                catch (ApiException ex) when (ex.IsCodeDue)
                {
                    // Le code du telephone, jamais le mot de passe : la session reprend avec lui.
                    _secondFactorApi = api;
                    _resumeToken = renewal;
                    Username = kept.Username;
                    TotpCode = "";
                    SetStatus("", false);
                    Step = ConnectStep.SessionCode;
                    return;
                }
                catch (ApiException ex) when (ex.IsUnauthorized)
                {
                    api.Dispose();
                    _keeper.Forget();
                    Username = kept.Username;
                    SetStatus(ex.IsSessionEnded ? $"Session terminée ({ex.Error?.Detail ?? ex.Message}) : entrez votre mot de passe." : "Session expirée : entrez votre mot de passe.", false);
                    return;
                }
                catch (Exception) { api.Dispose(); throw; }
                _recoveryCodesLeft = resumed.RecoveryCodesLeft;
                CompleteLogin(api, resumed, resumed: true);
                return;
            }
            // Face a un serveur anterieur a 1.23 : le jeton porteur garde, tant qu'il vit. Deja sous le seuil de renouvellement : renouvele tout de suite (ADR-0016).
            if (kept.BearerToken is { } bearer && await api.ResumeAsync(bearer) && await TokenRenewer.RenewIfDueAsync(api))
            {
                AfterLogin(api);
                // Renouvele a la reprise : le coffre garde le jeton neuf, un redemarrage suivant reprend avec lui.
                if (api.Token != bearer) _config.RememberSessionToken(api.Token);
                SetStatus("Session reprise.", false);
            }
            else { api.Dispose(); _keeper.Forget(); SetStatus("Session expirée : entrez votre mot de passe.", false); }
        });
    }

    private bool CanLogin() => !IsBusy && Uri.TryCreate(ServerUrl, UriKind.Absolute, out _) && !string.IsNullOrWhiteSpace(Username) && Password.Length > 0;

    [RelayCommand(CanExecute = nameof(CanLogin))]
    private async Task Login()
    {
        if (_reconnect is { } live) { await RunAsync(() => ReconnectAsync(live)); return; }
        await RunAsync(async () =>
        {
            var api = await OpenAsync(new Uri(ServerUrl.Trim()));
            LoginResponse login;
            try
            {
                var info = await api.VersionAsync();
                ServerInfo = $"serveur {info.Version}";
                login = await api.LoginAsync(Username.Trim(), Password, _config.ClientName, remember: StaySignedIn);
            }
            catch (ApiException ex) when (ex.IsContractMismatch)
            {
                api.Dispose();
                throw Incompatible();
            }
            catch (ApiException ex) when (ex.IsSecondFactorRequired)
            {
                if (!SupportsSecondFactor) api.Dispose();
                await BeginSecondFactorAsync(api, ex);
                return;
            }
            catch (Exception) { api.Dispose(); throw; }
            Password = "";
            CompleteLogin(api, login);
        });
    }

    /// <summary>
    /// Ouverture du poste, mot de passe et code passes, ou reprise sans mot de passe : la suite est la meme. Une connexion par le mot de passe garde ce que demande « Rester connecté » ; une
    /// reprise (<paramref name="resumed"/>) garde le jeton deja garde.
    /// </summary>
    private void CompleteLogin(ApiClient api, LoginResponse login, bool resumed = false)
    {
        // Un mot de passe tape pendant la reprise au demarrage ne reste pas en memoire.
        Password = "";
        string kept = resumed ? "" : KeepNote(_keeper.Opened(api, login, StaySignedIn));
        AfterLogin(api);
        if (Stations.Count == 0) SetError("Connecté, mais aucune antenne n'est autorisée pour ce compte : demandez à la personne qui gère les comptes de vous accorder une station (administration web, page Comptes).", ConnectErrorPlace.Antenna);
        else SetStatus((_recoveryCodesLeft is { } left ? TotpGuide.RecoveryLeft(left) + " " : "") + (resumed ? "Session reprise sans mot de passe. " : "Connecté. ") + kept
            + "Choisissez l'antenne et le mode, puis ouvrez l'antenne.", false);
        _recoveryCodesLeft = null;
    }

    /// <summary>Ce que « Rester connecté » n'a pas pu faire, dit en une phrase ; vide quand tout va bien.</summary>
    private static string KeepNote(KeepOutcome outcome) => outcome switch
    {
        KeepOutcome.KeptUntilTokenEnds => "Ce serveur, plus ancien, ne garde la session que tant que son jeton vit : un arrêt de plus de 12 heures redemandera le mot de passe. ",
        KeepOutcome.RefusedByServer => "Ce serveur ne permet pas de rester connecté : le mot de passe sera redemandé au prochain démarrage. ",
        KeepOutcome.NotWritten => "La session n'a pas pu être gardée sur ce poste : le mot de passe sera redemandé au prochain démarrage. ",
        _ => "",
    };

    /// <summary>
    /// Reconnexion sur le client de l'antenne : meme compte obligatoire (l'antenne ouverte, ses droits et son cartwall sont ceux de ce
    /// compte ; en changer demande de fermer l'antenne), puis connexion ; le jeton neuf est conserve comme a l'ouverture. Quand le serveur demande un code (contrat 1.20),
    /// il se saisit ici, antenne toujours ouverte : un poste en studio local continue de jouer pendant ce temps.
    /// </summary>
    private async Task ReconnectAsync(ApiClient live)
    {
        string expected = live.User?.Username ?? "";
        if (expected.Length > 0 && !string.Equals(Username.Trim(), expected, StringComparison.OrdinalIgnoreCase))
        {
            SetError($"Ce poste est ouvert avec le compte « {expected} » : reconnectez-vous avec ce compte, ou fermez l'antenne pour en changer.", ConnectErrorPlace.Credentials);
            return;
        }
        LoginResponse login;
        try { login = await live.LoginAsync(Username.Trim(), Password, _config.ClientName, remember: StaySignedIn); }
        catch (ApiException ex) when (ex.IsContractMismatch)
        {
            throw Incompatible();
        }
        catch (ApiException ex) when (ex.IsSecondFactorRequired)
        {
            await BeginSecondFactorAsync(live, ex);
            return;
        }
        Password = "";
        CompleteReconnect(live, login);
    }

    /// <summary>Session rouverte sur le client de l'antenne : « Rester connecté » garde la nouvelle session (une reconnexion par le mot de passe en ouvre une neuve sur le serveur).</summary>
    private void CompleteReconnect(ApiClient live, LoginResponse login)
    {
        string kept = KeepNote(_keeper.Opened(live, login, StaySignedIn));
        _config.LastUser = live.User?.Username;
        _config.RememberSessionToken(live.Token);
        try { _config.Save(); } catch (Exception ex) when (ex is IOException or UnauthorizedAccessException) { }
        SetStatus((_recoveryCodesLeft is { } left ? TotpGuide.RecoveryLeft(left) + " " : "") + "Session rouverte : télécommande reprise. " + kept, false);
        _recoveryCodesLeft = null;
        Reconnected?.Invoke();
    }

    /// <summary>Code redemande accepte sur l'antenne ouverte : les gestes reviennent, rien d'autre ne change.</summary>
    private void CompleteSessionCode(ApiClient live, LoginResponse renewed)
    {
        _config.RememberSessionToken(live.Token);
        string next = renewed.SecondFactorMinutes is > 0 and var m ? $" Il sera redemandé {TotpGuide.Every(m)}." : "";
        SetStatus((renewed.RecoveryCodesLeft is { } left ? TotpGuide.RecoveryLeft(left) + " " : "") + "Code accepté : tous vos gestes reviennent." + next, false);
        Reconnected?.Invoke();
    }

    // ------------------------------------------------------------------ second facteur (contrat 1.20, ADR-0056 du serveur)

    /// <summary>
    /// Mot de passe accepte, un code est attendu : le mot de passe est oublie ici ; le client de cette connexion et le jeton court attendent le code. Un compte sans appli reliee voit
    /// aussitot les instructions et le QR code.
    /// </summary>
    private async Task BeginSecondFactorAsync(ApiClient api, ApiException required)
    {
        Password = "";
        if (!SupportsSecondFactor)
            throw new ConnectException("Ce compte demande un code à 6 chiffres, que ce client ne sait pas saisir. Utilisez le poste à jour, ou demandez à la personne qui gère les comptes de réinitialiser le vôtre.", ConnectErrorPlace.Credentials);
        _secondFactorApi = api;
        _challenge = required.Error!.Challenge;
        _recoveryCodesLeft = null;
        TotpCode = "";
        SetStatus("", false);
        if (required.Code == ApiErrorCodes.TotpRequired) { Step = ConnectStep.Code; return; }
        try { Enrollment = await api.BeginTotpEnrollmentAsync(_challenge!); }
        catch (Exception ex)
        {
            ForgetSecondFactor();
            if (!ReferenceEquals(api, _reconnect)) api.Dispose();
            // Le serveur n'a pas de cle de chiffrement : il ne peut pas relier de telephone, il faut l'exploitant.
            if (ex is ApiException { Code: ApiErrorCodes.TotpKeyUnavailable }) throw new ConnectException(TotpGuide.KeyUnavailable, ConnectErrorPlace.Credentials);
            throw;
        }
        Step = ConnectStep.Enroll;
    }

    private bool CanSubmitCode() => !IsBusy && ShowCodeEntry && TotpCode.Trim().Length > 0;

    /// <summary>Valide le code : a la connexion, la session s'ouvre ; a l'enrolement, il devient effectif et les codes de secours s'affichent.</summary>
    [RelayCommand(CanExecute = nameof(CanSubmitCode))]
    private async Task SubmitCode()
    {
        if (Step == ConnectStep.SessionCode) { await SubmitSessionCodeAsync(); return; }
        if (_secondFactorApi is not { } api || _challenge is not { } challenge) return;
        await RunAsync(async () =>
        {
            string code = TotpCode.Trim();
            SetStatus("", false);
            try
            {
                if (Step == ConnectStep.Enroll)
                {
                    var confirmed = await api.ConfirmTotpEnrollmentAsync(challenge, code, _config.ClientName, remember: StaySignedIn);
                    TotpCode = "";
                    Enrollment = null;
                    _pendingLogin = confirmed.Login;
                    RecoveryCodesText = string.Join('\n', confirmed.RecoveryCodes);
                    Step = ConnectStep.RecoveryCodes;
                    return;
                }
                var login = await api.VerifyTotpAsync(challenge, code, _config.ClientName, remember: StaySignedIn);
                _recoveryCodesLeft = login.RecoveryCodesLeft;
                FinishSecondFactor(api, login);
            }
            catch (ApiException ex) when (ex.Code == ApiErrorCodes.TotpChallengeExpired)
            {
                CancelSecondFactor();
                SetError(TotpGuide.ChallengeExpired, ConnectErrorPlace.Credentials);
            }
            catch (ApiException ex) when (ex.Code is ApiErrorCodes.TotpInvalid or ApiErrorCodes.TotpReplayed or ApiErrorCodes.TotpUnreadable || ex.Status == System.Net.HttpStatusCode.TooManyRequests)
            {
                TotpCode = "";
                SetError(ex.Code switch
                {
                    ApiErrorCodes.TotpInvalid => Step == ConnectStep.Enroll ? TotpGuide.EnrollInvalid : TotpGuide.CodeInvalid,
                    ApiErrorCodes.TotpReplayed => TotpGuide.CodeReplayed,
                    ApiErrorCodes.TotpUnreadable => TotpGuide.Unreadable,
                    _ => $"Trop d'essais : {ex.Error?.Detail ?? ex.Message}",
                }, ConnectErrorPlace.SecondFactor);
            }
        });
    }

    /// <summary>
    /// Code redemande (contrat 1.23) : sur l'antenne ouverte, il rend ses gestes a la session ; a la reprise « Rester connecté », il la rouvre. Jamais de mot de passe. Un compte sans
    /// telephone relie repasse par le mot de passe, qui menera a relier le nouveau ; une session terminee entre-temps aussi.
    /// </summary>
    private async Task SubmitSessionCodeAsync()
    {
        await RunAsync(async () =>
        {
            string code = TotpCode.Trim();
            SetStatus("", false);
            try
            {
                if (_sessionCodeOnly && _reconnect is { } live)
                {
                    var renewed = await live.ConfirmSessionCodeAsync(code);
                    TotpCode = "";
                    CompleteSessionCode(live, renewed);
                    return;
                }
                if (_secondFactorApi is not { } api || _resumeToken is not { } renewal) return;
                var resumed = await api.ResumeSessionAsync(renewal, _config.ClientName, code);
                _recoveryCodesLeft = resumed.RecoveryCodesLeft;
                _secondFactorApi = null;
                _resumeToken = null;
                ForgetSecondFactor();
                CompleteLogin(api, resumed, resumed: true);
            }
            catch (ApiException ex) when (ex.Code == ApiErrorCodes.TotpEnrollmentRequired || ex.IsSessionEnded)
            {
                // Le code ne peut plus venir (telephone reinitialise), ou la session n'existe plus : le mot de passe, sur le meme ecran.
                if (!_sessionCodeOnly) { _keeper.Forget(); CancelSecondFactor(); }
                else { _sessionCodeOnly = false; ForgetSecondFactor(); }
                SetError(ex.Code == ApiErrorCodes.TotpEnrollmentRequired ? TotpGuide.ReverifyNoPhone : $"Session terminée ({ex.Error?.Detail ?? ex.Message}) : entrez votre mot de passe.", ConnectErrorPlace.Credentials);
            }
            catch (ApiException ex) when (ex.Code is ApiErrorCodes.TotpInvalid or ApiErrorCodes.TotpReplayed or ApiErrorCodes.TotpUnreadable || ex.Status == System.Net.HttpStatusCode.TooManyRequests)
            {
                TotpCode = "";
                SetError(ex.Code switch
                {
                    ApiErrorCodes.TotpInvalid => TotpGuide.CodeInvalid,
                    ApiErrorCodes.TotpReplayed => TotpGuide.CodeReplayed,
                    ApiErrorCodes.TotpUnreadable => TotpGuide.Unreadable,
                    _ => $"Trop d'essais : {ex.Error?.Detail ?? ex.Message}",
                }, ConnectErrorPlace.SecondFactor);
            }
        });
    }

    /// <summary>Les codes de secours sont notes : on entre.</summary>
    [RelayCommand]
    private void FinishRecoveryCodes()
    {
        if (_secondFactorApi is { } api && _pendingLogin is { } login) FinishSecondFactor(api, login);
    }

    /// <summary>
    /// Retour au mot de passe (bouton « Retour », etape expiree) : le jeton court est oublie, la connexion en cours abandonnee. A la reprise « Rester connecté » (« Changer de compte »), la
    /// session gardee reste gardee tant qu'une autre connexion ne la remplace pas.
    /// </summary>
    [RelayCommand]
    private void CancelSecondFactor()
    {
        var api = _secondFactorApi;
        _resumeToken = null;
        ForgetSecondFactor();
        if (api is not null && !ReferenceEquals(api, _reconnect)) api.Dispose();
        SetStatus("", false);
    }

    /// <summary>« Plus tard » : le jeton court et le code sont oublies, le client de l'antenne reste tel quel.</summary>
    [RelayCommand(CanExecute = nameof(ShowCancelReconnect))]
    private void CancelReconnect()
    {
        CancelSecondFactor();
        ReconnectCancelled?.Invoke();
    }

    private void FinishSecondFactor(ApiClient api, LoginResponse login)
    {
        ForgetSecondFactor();
        if (_reconnect is { } live) CompleteReconnect(live, login);
        else CompleteLogin(api, login);
    }

    /// <summary>Plus rien en memoire de cette etape : jeton court, code, cle, codes de secours.</summary>
    private void ForgetSecondFactor()
    {
        _secondFactorApi = null;
        _challenge = null;
        _pendingLogin = null;
        TotpCode = "";
        Enrollment = null;
        RecoveryCodesText = "";
        Step = ConnectStep.Credentials;
    }

    /// <summary>
    /// Ouvre le client API sur l'adresse donnee. En http : lit /api/health ; si le serveur annonce TLS, retente en https en exigeant
    /// l'empreinte annoncee (refus ecrit sinon), enregistre la nouvelle adresse et l'ecrit ; port https injoignable : reste en http avec
    /// l'avertissement. Serveur injoignable ou ancien (sans bloc tls) : le client http est rendu tel quel, la suite dira l'erreur reelle.
    /// </summary>
    private async Task<ApiClient> OpenAsync(Uri address)
    {
        var api = _apiFactory(address);
        if (address.Scheme != Uri.UriSchemeHttp) return api;
        ServerHealthDto health;
        try { health = await api.HealthAsync(); }
        catch (Exception) { return api; }
        if (health.Tls is null) { SetTransportNotice("", false); return api; }

        var secureAddress = new UriBuilder(address) { Scheme = Uri.UriSchemeHttps, Port = health.Tls.Port }.Uri;
        var secure = _apiFactory(secureAddress);
        secure.Certificates?.Expect(secureAddress.Host, secureAddress.Port, health.Tls.FingerprintSha256);
        try { await secure.HealthAsync(); }
        catch (CertificateRejectedException ex)
        {
            secure.Dispose();
            api.Dispose();
            SetTransportNotice("", false);
            throw new ConnectException(ex.Message, ConnectErrorPlace.Server);
        }
        catch (Exception)
        {
            secure.Dispose();
            SetTransportNotice($"Connexion NON chiffrée : le serveur annonce TLS sur le port {health.Tls.Port} mais il est injoignable (pare-feu ?)", true);
            return api;
        }
        api.Dispose();
        string url = secureAddress.ToString().TrimEnd('/');
        _config.ServerUrl = url;
        try { _config.Save(); } catch (Exception) { }
        ServerUrl = url;
        SetTransportNotice($"Connexion chiffrée activée ({url})", false);
        return secure;
    }

    private void SetTransportNotice(string text, bool warning) { TransportNotice = text; HasTransportWarning = warning; }

    private void AfterLogin(ApiClient api)
    {
        _api?.Dispose();
        _api = api;
        FillStations(api.Stations);
        // La derniere station ouverte sur ce poste, sinon la premiere de son ordre (ADR-0022, complement du 2026-11-07).
        SelectedStation = Stations.FirstOrDefault(s => string.Equals(s.Code, _config.LastStation, StringComparison.OrdinalIgnoreCase)) ?? Stations.FirstOrDefault();
        IsAuthenticated = true;
        OnPropertyChanged(nameof(HasStations));
        OnPropertyChanged(nameof(UserLabel));
        _config.ServerUrl = api.BaseAddress.ToString().TrimEnd('/');
        _config.LastUser = api.User?.Username;
        _config.SessionToken = api.Token;
        try { _config.Save(); } catch (Exception) { }
        // Le serveur vient de changer ou d'etre confirme : son flux dit tout de suite si une version du poste l'attend (ADR-0037), sans attendre les six heures.
        _ = Updates?.CheckNowAsync();
        OnPropertyChanged(nameof(TransportDetail));
        ConnectCommand.NotifyCanExecuteChanged();
    }

    /// <summary>
    /// Client neuf pour changer d'antenne, sur le jeton de cette session : l'ancien appartient a la session qui va se fermer et se libere avec elle. Leve une exception avec la raison si le
    /// serveur refuse ; rien n'a alors change, et l'antenne ouverte continue.
    /// </summary>
    public async Task<ConnectionResult> PrepareSwitchAsync(StationSummaryDto station, bool studioLocal)
    {
        if (string.IsNullOrEmpty(_config.SessionToken)) throw new InvalidOperationException("La session a expiré : reconnectez-vous.");
        var api = await OpenAsync(new Uri(_config.ServerUrl));
        StationSummaryDto target;
        try
        {
            if (!await api.ResumeAsync(_config.SessionToken!)) throw new InvalidOperationException("La session a expiré : reconnectez-vous.");
            // Meme session : son contrat et l'echeance du code suivent le client neuf, sinon le code n'est plus jamais redemande sur cette antenne.
            if (_api is { } live) api.ContinueSessionOf(live);
            if (!await TokenRenewer.RenewIfDueAsync(api)) throw new InvalidOperationException("La session a expiré : reconnectez-vous.");
            if (studioLocal && api.User?.Access().Can(Perm.AntenneStudio, station.Code) != true) throw new InvalidOperationException("Votre compte n'a pas le droit de prendre l'antenne en studio local sur cette station.");
            target = api.Stations.FirstOrDefault(s => s.Code == station.Code) ?? throw new InvalidOperationException($"La station {station.Code} n'est plus autorisée pour ce compte.");
        }
        catch (Exception) { api.Dispose(); throw; }
        _api = api;
        FillStations(api.Stations);
        SelectedStation = target;
        StudioLocal = studioLocal;
        _config.LastStation = target.Code;
        _config.AirMode = studioLocal ? "StudioLocal" : "Remote";
        _config.SessionToken = api.Token;
        try { _config.Save(); } catch (Exception) { }
        return new ConnectionResult(api, target, _config, studioLocal, _keeper);
    }

    private bool CanConnect() => !IsBusy && IsAuthenticated && SelectedStation is not null;

    [RelayCommand(CanExecute = nameof(CanConnect))]
    private void Connect()
    {
        if (_api is null || SelectedStation is null) return;
        if (StudioLocal && _api.User?.Access().Can(Perm.AntenneStudio, SelectedStation.Code) != true) { SetError("Votre compte n'a pas le droit de prendre l'antenne en studio local sur cette station : choisissez Télécommande.", ConnectErrorPlace.Antenna); return; }
        _config.LastStation = SelectedStation.Code;
        _config.AirMode = StudioLocal ? "StudioLocal" : "Remote";
        try { _config.Save(); } catch (Exception) { }
        Connected?.Invoke(new ConnectionResult(_api, SelectedStation, _config, StudioLocal, _keeper));
    }

    [RelayCommand]
    private void Demo() => DemoRequested?.Invoke();

    /// <summary>Parametres du poste (cartes son, chemins) accessibles avant meme la connexion.</summary>
    public event Action? SettingsRequested;

    [RelayCommand]
    private void OpenSettings() => SettingsRequested?.Invoke();

    /// <summary>Apres modification des parametres : l'adresse du serveur ou l'empreinte enregistree peuvent avoir change.</summary>
    public void RefreshFromConfig()
    {
        if (!IsAuthenticated) ServerUrl = _config.ServerUrl;
        StudioLocal = string.Equals(_config.AirMode, "StudioLocal", StringComparison.OrdinalIgnoreCase);
        OnPropertyChanged(nameof(TransportDetail));
    }

    /// <summary>
    /// « Changer de compte », avant d'ouvrir une antenne : la session se termine sur le serveur (contrat 1.23 ; au mieux, un serveur injoignable n'empeche rien) et plus rien n'est garde sur
    /// ce poste.
    /// </summary>
    [RelayCommand]
    private async Task Logout()
    {
        var api = _api;
        _api = null;
        string? renewal = _keeper.RenewalToken;
        _keeper.Forget();
        if (api is not null)
        {
            await api.LogoutAsync(renewal);
            api.Dispose();
        }
        SignedOut("Déconnecté.");
    }

    /// <summary>
    /// La session de l'antenne vient de se terminer (« Se déconnecter » de la coquille, contrat 1.23) : rien de garde, l'ecran revient au compte et au mot de passe. Le client de cette session
    /// appartenait a l'antenne fermee, il est deja libere.
    /// </summary>
    public void SignedOut(string status)
    {
        _keeper.Forget();
        _api = null;
        _config.SessionToken = null;
        CancelSecondFactor();
        IsAuthenticated = false;
        Stations.Clear();
        Password = "";
        try { _config.Save(); } catch (Exception ex) when (ex is IOException or UnauthorizedAccessException) { }
        OnPropertyChanged(nameof(HasStations));
        OnPropertyChanged(nameof(UserLabel));
        SetStatus(status, false);
    }

    partial void OnServerUrlChanged(string value) => LoginCommand.NotifyCanExecuteChanged();
    partial void OnUsernameChanged(string value) { LoginCommand.NotifyCanExecuteChanged(); OnPropertyChanged(nameof(UserLabel)); OnPropertyChanged(nameof(SecondFactorAccount)); }
    partial void OnPasswordChanged(string value) => LoginCommand.NotifyCanExecuteChanged();
    partial void OnTotpCodeChanged(string value) => SubmitCodeCommand.NotifyCanExecuteChanged();
    partial void OnStepChanged(ConnectStep value) { SubmitCodeCommand.NotifyCanExecuteChanged(); CancelReconnectCommand.NotifyCanExecuteChanged(); }
    partial void OnSelectedStationChanged(StationSummaryDto? value) => ConnectCommand.NotifyCanExecuteChanged();
    partial void OnIsAuthenticatedChanged(bool value) => RefreshStationsCommand.NotifyCanExecuteChanged();

    private void SetStatus(string text, bool error) { Status = text; ErrorPlace = ConnectErrorPlace.General; HasError = error; }

    private void SetError(string text, ConnectErrorPlace place) { Status = text; ErrorPlace = place; HasError = true; }

    private async Task RunAsync(Func<Task> action)
    {
        IsBusy = true;
        LoginCommand.NotifyCanExecuteChanged();
        ConnectCommand.NotifyCanExecuteChanged();
        RefreshStationsCommand.NotifyCanExecuteChanged();
        SubmitCodeCommand.NotifyCanExecuteChanged();
        try { await action(); }
        catch (Exception ex)
        {
            var (text, place) = Explain(ex);
            // Sur un ecran du second facteur, le champ du serveur n'est pas affiche : l'erreur s'ecrit sous le code.
            SetError(text, Step != ConnectStep.Credentials && place == ConnectErrorPlace.Server ? ConnectErrorPlace.SecondFactor : place);
        }
        finally
        {
            IsBusy = false;
            LoginCommand.NotifyCanExecuteChanged();
            ConnectCommand.NotifyCanExecuteChanged();
            RefreshStationsCommand.NotifyCanExecuteChanged();
            SubmitCodeCommand.NotifyCanExecuteChanged();
        }
    }

    /// <summary>Erreur deja ecrite pour l'operateur, avec le champ sous lequel elle s'affiche.</summary>
    private sealed class ConnectException(string message, ConnectErrorPlace place) : Exception(message)
    {
        public ConnectErrorPlace Place { get; } = place;
    }

    /// <summary>Version du poste refusee par le serveur : ce qu'il faut faire, sans numero de contrat (regle T1).</summary>
    private ConnectException Incompatible()
    {
        string refused = $"Ce poste (version {Services.ClientVersion.Current}) n'est pas compatible avec ce serveur.";
        if (Updates is not { IsInstalled: true } updates)
            return new($"{refused} Mettez à jour le poste : téléchargez sa dernière version (installateur sur le site de téléchargement).", ConnectErrorPlace.Server);
        // Installe : le serveur a le dernier mot, sa version se telecharge et le poste redemarre dessus (ADR-0037).
        _ = updates.RequireUpdate(ClientConfig.DeriveUpdateUrl(_config.UpdateUrl, string.IsNullOrWhiteSpace(ServerUrl) ? _config.ServerUrl : ServerUrl.Trim()));
        return new($"{refused} S'il propose une version plus récente, elle s'installe et le poste redémarre tout seul ; sinon, la personne qui gère le serveur doit mettre le serveur à jour.", ConnectErrorPlace.Server);
    }

    /// <summary>
    /// Une erreur de connexion dite utilement (« messages d'erreur utiles ») : ce qui se passe et quoi faire, sous le champ concerne. Le
    /// refus d'un certificat garde la phrase de la politique du poste, telle quelle ; un refus du serveur est cite.
    /// </summary>
    internal (string Text, ConnectErrorPlace Place) Explain(Exception ex)
    {
        for (var e = ex; e is not null; e = e.InnerException)
            if (e is CertificateRejectedException rejected) return (rejected.Message, ConnectErrorPlace.Server);
        string where = Uri.TryCreate(ServerUrl?.Trim(), UriKind.Absolute, out var u) ? $"{u.Host}:{u.Port}" : (ServerUrl ?? "").Trim();
        return ex switch
        {
            ConnectException c => (c.Message, c.Place),
            ApiException { IsUnauthorized: true } api => ($"{api.Message.TrimEnd('.')} : vérifiez le compte et le mot de passe (un compte désactivé est refusé aussi).", ConnectErrorPlace.Credentials),
            ApiException { Status: System.Net.HttpStatusCode.Forbidden } api => ($"Connexion refusée par le serveur : {api.Message}", ConnectErrorPlace.Credentials),
            ApiException api => ($"Le serveur a répondu une erreur : {api.Message}", ConnectErrorPlace.Server),
            TaskCanceledException or TimeoutException => ($"Serveur injoignable : {where} ne répond pas (délai dépassé). Vérifiez l'adresse, le réseau ou le VPN.", ConnectErrorPlace.Server),
            System.Net.Http.HttpRequestException http => ($"Serveur injoignable : {where} ne répond pas ({http.Message.TrimEnd('.')}). Vérifiez l'adresse, le réseau ou le pare-feu.", ConnectErrorPlace.Server),
            UriFormatException => ("Adresse du serveur illisible : écrivez-la comme https://serveur:8443.", ConnectErrorPlace.Server),
            _ => (ex.Message, ConnectErrorPlace.General),
        };
    }
}
