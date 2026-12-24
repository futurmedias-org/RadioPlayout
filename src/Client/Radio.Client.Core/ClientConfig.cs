using System.Text.Json;
using System.Text.Json.Serialization;
using Radio.Audio.Recording;

namespace Radio.Client.Core;

/// <summary>Reglages d'une sortie du poste (un bus : antenne, casque PFL, cartwall).</summary>
public sealed class AudioBusConfig
{
    /// <summary>Identifiant du peripherique (WASAPI : id d'endpoint ; ASIO : « asio:Nom » ; Core Audio : UID) ; null = peripherique par defaut.</summary>
    public string? DeviceId { get; set; }
    /// <summary>
    /// « WasapiShared » (defaut), « WasapiExclusive », « Asio » ou « CoreAudio ». Sous macOS, toute valeur ouvre Core Audio
    /// (<see cref="AudioApiPolicy.Resolve(string?)"/>).
    /// </summary>
    public string Api { get; set; } = "WasapiShared";
    public int LatencyMs { get; set; } = 20;
    /// <summary>
    /// Premier canal du peripherique ou part la stereo du bus : 0 = canaux 1-2 (defaut), 2 = canaux 3-4… Pour les peripheriques
    /// multicanaux (matrice virtuelle, carte Dante, VBAN) ; les autres canaux restent muets.
    /// </summary>
    public int ChannelOffset { get; set; }

    public AudioBusConfig Clone() => new() { DeviceId = DeviceId, Api = Api, LatencyMs = LatencyMs, ChannelOffset = ChannelOffset };
    public bool SameAs(AudioBusConfig other) => DeviceId == other.DeviceId && string.Equals(Api, other.Api, StringComparison.OrdinalIgnoreCase) && LatencyMs == other.LatencyMs
        && ChannelOffset == other.ChannelOffset;
}

/// <summary>
/// Micro du poste (Parametres › Micro et voice tracking) : le meme pour les prises du voice tracking et pour le micro a l'antenne du studio local.
/// </summary>
public sealed class MicrophoneConfig
{
    /// <summary>Niveaux proposes pour le micro a l'antenne, en dB.</summary>
    public const double MinOnAirLevelDb = -30, MaxOnAirLevelDb = 12;

    public string? DeviceId { get; set; }
    public int LatencyMs { get; set; } = 20;
    /// <summary>
    /// Canaux lus sur un peripherique multicanal (Dante AVIO, matrice virtuelle, VBAN) : 0 (defaut) = tous, convertis par le pilote ; 1 = le
    /// canal <see cref="ChannelOffset"/> + 1 en mono, recopie a gauche et a droite ; 2 = la paire <see cref="ChannelOffset"/> + 1 et + 2 en stereo.
    /// </summary>
    public int ChannelCount { get; set; }
    /// <summary>Premier canal lu (0 = canal 1), quand <see cref="ChannelCount"/> vaut 1 ou 2.</summary>
    public int ChannelOffset { get; set; }
    /// <summary>Niveau du micro a l'antenne (studio local), en dB, apres le traitement de la voix : 0 = tel quel.</summary>
    public double OnAirLevelDb { get; set; }

    public MicrophoneConfig Clone() => new() { DeviceId = DeviceId, LatencyMs = LatencyMs, ChannelCount = ChannelCount, ChannelOffset = ChannelOffset, OnAirLevelDb = OnAirLevelDb };
    public bool SameAs(MicrophoneConfig other) => SameInputAs(other) && OnAirLevelDb == other.OnAirLevelDb;

    /// <summary>Meme entree a ouvrir (peripherique, latence, canaux) : sinon le micro se rouvre.</summary>
    public bool SameInputAs(MicrophoneConfig other) => DeviceId == other.DeviceId && LatencyMs == other.LatencyMs
        && EffectiveChannelCount == other.EffectiveChannelCount && (EffectiveChannelCount == 0 || ChannelOffset == other.ChannelOffset);

    /// <summary>Selection reellement appliquee : 0, 1 ou 2 (une valeur hors de la liste revient a « tous les canaux »).</summary>
    [JsonIgnore] public int EffectiveChannelCount => ChannelCount is 1 or 2 ? ChannelCount : 0;

    /// <summary>Selection ecrite comme sur une console : « Canal 2 », « 1-2 », « tous les canaux ».</summary>
    [JsonIgnore] public string ChannelLabel => InputChannelMap.Label(ChannelOffset, EffectiveChannelCount);

    /// <summary>Parametres d'ouverture de l'entree au format <paramref name="format"/>, canaux choisis compris.</summary>
    public AudioInputSettings ToInputSettings(Radio.Audio.AudioApi api, Radio.Audio.AudioFormat format)
        => new(api, DeviceId, format, Math.Clamp(LatencyMs, 5, 200), EffectiveChannelCount == 0 ? 0 : Math.Max(0, ChannelOffset), EffectiveChannelCount);
}

/// <summary>Traitement de la voix a l'enregistrement (sous-ensemble utile de <see cref="VoiceProcessorSettings"/>) et dossier des prises.</summary>
public sealed class VoiceTrackingConfig
{
    public double HighPassHz { get; set; } = 80;
    public bool GateEnabled { get; set; } = true;
    public double GateThresholdDbfs { get; set; } = -45;
    public bool CompressorEnabled { get; set; } = true;
    public double CompressorThresholdDbfs { get; set; } = -18;
    public double CompressorRatio { get; set; } = 3;
    public double MakeupGainDb { get; set; } = 4;
    public bool LimiterEnabled { get; set; } = true;
    public double LimiterCeilingDbfs { get; set; } = -1;
    /// <summary>Dossier des prises locales ; null = %LocalAppData%\RadioPlayout\vt.</summary>
    public string? TakesDirectory { get; set; }

    public VoiceProcessorSettings ToProcessorSettings() => new(
        HighPassHz: HighPassHz, GateEnabled: GateEnabled, GateThresholdDbfs: GateThresholdDbfs,
        CompressorEnabled: CompressorEnabled, CompressorThresholdDbfs: CompressorThresholdDbfs, CompressorRatio: CompressorRatio, MakeupGainDb: MakeupGainDb,
        LimiterEnabled: LimiterEnabled, LimiterCeilingDbfs: LimiterCeilingDbfs);

    public VoiceTrackingConfig Clone() => (VoiceTrackingConfig)MemberwiseClone();
    public bool SameAs(VoiceTrackingConfig o) => HighPassHz == o.HighPassHz && GateEnabled == o.GateEnabled && GateThresholdDbfs == o.GateThresholdDbfs
        && CompressorEnabled == o.CompressorEnabled && CompressorThresholdDbfs == o.CompressorThresholdDbfs && CompressorRatio == o.CompressorRatio && MakeupGainDb == o.MakeupGainDb
        && LimiterEnabled == o.LimiterEnabled && LimiterCeilingDbfs == o.LimiterCeilingDbfs && TakesDirectory == o.TakesDirectory;
}

/// <summary>
/// Volumes d'ecoute du poste, en pourcents (0 a 100) : ce qu'on entend au casque dans l'editeur de cue, l'editeur de mix et la pre-ecoute.
/// Ils ne changent ni l'antenne ni le gain d'un element. Un fichier d'avant ces cles donne 100 % partout.
/// </summary>
public sealed class ListenVolumeConfig
{
    public const int FullPercent = 100;

    public int CuePercent { get; set; } = FullPercent;
    public int MixPercent { get; set; } = FullPercent;
    public int PflPercent { get; set; } = FullPercent;

    public ListenVolumeConfig Clone() => (ListenVolumeConfig)MemberwiseClone();

    /// <summary>Un fichier edite a la main ne peut pas pousser le casque au-dela de 100 % ni donner un volume negatif.</summary>
    public void Normalize()
    {
        CuePercent = Math.Clamp(CuePercent, 0, FullPercent);
        MixPercent = Math.Clamp(MixPercent, 0, FullPercent);
        PflPercent = Math.Clamp(PflPercent, 0, FullPercent);
    }

    public int Of(ListenChannel channel) => channel switch
    {
        ListenChannel.Cue => CuePercent,
        ListenChannel.Mix => MixPercent,
        _ => PflPercent,
    };

    public void Set(ListenChannel channel, int percent)
    {
        switch (channel)
        {
            case ListenChannel.Cue: CuePercent = percent; break;
            case ListenChannel.Mix: MixPercent = percent; break;
            default: PflPercent = percent; break;
        }
    }
}

/// <summary>
/// Serveur dont le certificat a ete accepte au premier contact (TOFU, ADR-0039) : hote, port, empreinte SHA-256 « AB:CD:… » et date du
/// premier contact. Un certificat reconnu par une autorite publique n'est jamais epingle.
/// </summary>
public sealed class TrustedServerConfig
{
    public string Host { get; set; } = "";
    public int Port { get; set; }
    public string FingerprintSha256 { get; set; } = "";
    public DateTime FirstSeenUtc { get; set; }

    public bool Matches(string host, int port) => Port == port && string.Equals(Host, host, StringComparison.OrdinalIgnoreCase);
}

/// <summary>Place de la fenetre principale, gardee d'une session a l'autre : position en pixels d'ecran, taille hors plein ecran, plein ecran.</summary>
public sealed class WindowPlacementConfig
{
    public int X { get; set; }
    public int Y { get; set; }
    public double Width { get; set; }
    public double Height { get; set; }
    public bool Maximized { get; set; }
}

/// <summary>Un ecran du rail affiche dans sa propre fenetre, et la place de cette fenetre.</summary>
public sealed class DetachedScreenConfig
{
    public string Key { get; set; } = "";
    public WindowPlacementConfig Place { get; set; } = new();
}

/// <summary>
/// Configuration du poste (version 2) : ce qui ne vient pas du serveur. Adresse du serveur, dernier compte et derniere station,
/// mode d'antenne, un peripherique par bus (antenne, PFL, cartwall) et le micro, correspondance de chemins, voice tracking,
/// raccourcis remappes, niveau de journal. Fichier %LocalAppData%\RadioPlayout\client.json ; le mot de passe n'est jamais
/// ecrit, ni aucun jeton (contrat 1.23 : « Rester connecté » garde la session protegee dans session.dat, <see cref="SessionVault"/>). Un fichier de version 1 est migre a la lecture (ancien peripherique unique
/// applique au PFL et au cartwall).
/// </summary>
public sealed class ClientConfig
{
    public const int CurrentVersion = 2;

    public int ConfigVersion { get; set; } = CurrentVersion;
    public string ServerUrl { get; set; } = "";
    public string? LastUser { get; set; }
    /// <summary>Derniere station ouverte sur ce poste : proposee de nouveau a la connexion ; absente du compte, la premiere de <see cref="StationOrder"/>.</summary>
    public string? LastStation { get; set; }
    /// <summary>
    /// Ordre des stations voulu sur ce poste (barre de titre, ecran de connexion, Parametres), par code de station : celles de ce poste d'abord dans cet ordre, une station
    /// inconnue de la liste ensuite, dans l'ordre du serveur (<see cref="StationOrdering"/>). Les codes d'une station absente du compte ouvert restent : elle retrouve sa
    /// place si elle revient (autre compte sur ce poste, station reactivee). Vide = l'ordre du serveur.
    /// </summary>
    public List<string> StationOrder { get; set; } = new();
    /// <summary>
    /// Jeton de la session ouverte, en memoire seulement (contrat 1.23, ADR-0016 complement du 2026-11-07) : il sert a changer d'antenne sans repasser par la connexion. Il ne s'ecrit plus
    /// dans ce fichier : « Rester connecté » garde la session protegee par le systeme (<see cref="SessionVault"/>).
    /// </summary>
    [JsonIgnore] public string? SessionToken { get; set; }
    /// <summary>
    /// Jeton ecrit en clair par un poste anterieur (champ « sessionToken ») : lu une fois pour passer dans le coffre (<see cref="TakeLegacySessionToken"/>), jamais reecrit.
    /// </summary>
    [JsonPropertyName("sessionToken")]
    [JsonIgnore(Condition = JsonIgnoreCondition.WhenWritingNull)]
    public string? LegacySessionToken { get => null; set => _legacySessionToken = value; }
    private string? _legacySessionToken;
    /// <summary>« Rester connecté », coche a la derniere connexion : la case reprend ce choix (une preference, pas un secret).</summary>
    public bool StaySignedIn { get; set; }
    /// <summary>« Remote » (telecommande, defaut) ou « StudioLocal ».</summary>
    public string AirMode { get; set; } = "Remote";
    public string ClientName { get; set; } = Environment.MachineName;
    /// <summary>Prefixe serveur -> prefixe client (lettre reseau) pour lire les fichiers en SMB ; vide = telechargement HTTP.</summary>
    public string? ServerPathPrefix { get; set; }
    public string? ClientPathPrefix { get; set; }
    public long CacheBytes { get; set; } = 2L * 1024 * 1024 * 1024;

    public AudioBusConfig Air { get; set; } = new();
    /// <summary>Carte son propre au player B (studio local) ; null = le player B sort sur le bus antenne comme le player A.</summary>
    public AudioBusConfig? AirB { get; set; }
    public AudioBusConfig Pfl { get; set; } = new();
    public AudioBusConfig Cartwall { get; set; } = new();
    public MicrophoneConfig Microphone { get; set; } = new();
    public VoiceTrackingConfig VoiceTracking { get; set; } = new();
    /// <summary>Volumes d'ecoute (cue, mix, PFL) : se reglent sur les ecrans qui ecoutent et s'enregistrent tout de suite, hors du brouillon des Parametres.</summary>
    public ListenVolumeConfig ListenVolume { get; set; } = new();
    /// <summary>Raccourcis remappes : cle de commande -> geste (« Ctrl+Return », « F10 »…). Absent = valeur par defaut.</summary>
    public Dictionary<string, string> Shortcuts { get; set; } = new(StringComparer.OrdinalIgnoreCase);
    /// <summary>Niveau du journal du poste : Information (defaut), Debug, Warning.</summary>
    public string LogLevel { get; set; } = "Information";
    /// <summary>
    /// Apparence et accessibilite (nouveau poste) : toujours reduire les animations, quel que soit le reglage du systeme. Faux (defaut) = suivre
    /// le systeme (« Afficher les animations » de Windows, RADIO_REDUCED_MOTION). L'ancien client Windows l'ignore.
    /// </summary>
    public bool ReduceMotion { get; set; }
    /// <summary>Place de la fenetre principale ; null tant qu'elle n'a jamais ete fermee (elle s'ouvre alors en plein ecran disponible).</summary>
    public WindowPlacementConfig? MainWindow { get; set; }
    /// <summary>Ecrans detaches a la derniere fermeture (cle de l'ecran, place) : ils se rouvrent dans leur fenetre tant que l'ecran qui les affichait est branche.</summary>
    public List<DetachedScreenConfig> DetachedScreens { get; set; } = new();
    /// <summary>Themes sur mesure enregistres sur ce poste (Parametres › Apparence, ADR-0050) : les valeurs proposees, jamais une palette complete.</summary>
    public List<ThemePresetConfig> ThemePresets { get; set; } = new();
    /// <summary>Theme applique a ce poste (identifiant dans <see cref="ThemePresets"/>) ; null = le theme d'origine.</summary>
    public string? ActiveThemeId { get; set; }
    /// <summary>
    /// Adresse du flux de mise a jour du poste (dossier HTTP Velopack : releases.win.json, paquets, Setup.exe ; ADR-0037) ;
    /// vide = « adresse du serveur + /updates/ », voir <see cref="EffectiveUpdateUrl"/>.
    /// </summary>
    public string? UpdateUrl { get; set; }

    /// <summary>Certificats de serveurs acceptes au premier contact (ADR-0039) ; « Oublier l'empreinte » retire l'entree.</summary>
    public List<TrustedServerConfig> TrustedServers { get; set; } = new();

    /// <summary>Flux de mise a jour reellement utilise : <see cref="UpdateUrl"/> s'il est renseigne, sinon derive du serveur ; null sans serveur configure.</summary>
    [JsonIgnore] public string? EffectiveUpdateUrl => DeriveUpdateUrl(UpdateUrl, ServerUrl);

    /// <summary>Vrai quand l'adresse du serveur est en https (liaison chiffree).</summary>
    [JsonIgnore] public bool IsServerEncrypted => Uri.TryCreate(ServerUrl, UriKind.Absolute, out var u) && u.Scheme == Uri.UriSchemeHttps;

    public TrustedServerConfig? FindTrustedServer(string host, int port) => TrustedServers.FirstOrDefault(t => t.Matches(host, port));

    /// <summary>Empreinte du serveur configure (hote et port de <see cref="ServerUrl"/>) ; null en http ou sans premier contact.</summary>
    [JsonIgnore] public TrustedServerConfig? TrustedServerForCurrentUrl => Uri.TryCreate(ServerUrl, UriKind.Absolute, out var u) && u.Scheme == Uri.UriSchemeHttps ? FindTrustedServer(u.Host, u.Port) : null;

    /// <summary>Enregistre (ou remplace) l'empreinte de hote:port.</summary>
    public TrustedServerConfig Trust(string host, int port, string fingerprint, DateTime firstSeenUtc)
    {
        TrustedServers.RemoveAll(t => t.Matches(host, port));
        var entry = new TrustedServerConfig { Host = host.Trim().ToLowerInvariant(), Port = port, FingerprintSha256 = NormalizeFingerprint(fingerprint), FirstSeenUtc = firstSeenUtc };
        TrustedServers.Add(entry);
        return entry;
    }

    /// <summary>« Oublier l'empreinte » : vrai si une entree existait.</summary>
    public bool ForgetTrustedServer(string host, int port) => TrustedServers.RemoveAll(t => t.Matches(host, port)) > 0;

    /// <summary>Empreinte au format canonique : hexadecimal majuscule, octets separes par « : ».</summary>
    public static string NormalizeFingerprint(string fingerprint)
    {
        string hex = new(fingerprint.Where(Uri.IsHexDigit).ToArray());
        hex = hex.ToUpperInvariant();
        if (hex.Length != 64) return fingerprint.Trim().ToUpperInvariant();
        return string.Join(':', Enumerable.Range(0, 32).Select(i => hex.Substring(i * 2, 2)));
    }

    /// <summary>Vrai pour une empreinte SHA-256 « AB:CD:… » (32 octets).</summary>
    public static bool IsFingerprint(string? fingerprint) => fingerprint is not null && System.Text.RegularExpressions.Regex.IsMatch(fingerprint, "^([0-9A-F]{2}:){31}[0-9A-F]{2}$");

    /// <summary>Regle de derivation, partagee avec la fenetre Parametres : adresse explicite prioritaire, sinon serveur + « /updates/ » ; toujours terminee par « / ».</summary>
    public static string? DeriveUpdateUrl(string? updateUrl, string? serverUrl)
    {
        if (!string.IsNullOrWhiteSpace(updateUrl)) return updateUrl.Trim().TrimEnd('/') + "/";
        if (!IsHttpUrl(serverUrl)) return null;
        return serverUrl!.Trim().TrimEnd('/') + "/updates/";
    }

    private static bool IsHttpUrl(string? url) => Uri.TryCreate(url, UriKind.Absolute, out var u) && (u.Scheme == "http" || u.Scheme == "https");

    // Champs de la version 1, lus pour la migration seulement (jamais reecrits une fois migres).
    [JsonIgnore(Condition = JsonIgnoreCondition.WhenWritingNull)] public string? AudioDeviceId { get; set; }
    [JsonIgnore(Condition = JsonIgnoreCondition.WhenWritingNull)] public string? AudioApi { get; set; }

    /// <summary>Fichier d'ou vient la configuration (et ou elle se sauve) ; null = emplacement par defaut.</summary>
    [JsonIgnore] public string? StoragePath { get; set; }

    [JsonIgnore] public bool HasServer => Uri.TryCreate(ServerUrl, UriKind.Absolute, out var u) && (u.Scheme == "http" || u.Scheme == "https");

    [JsonIgnore] public PathMapping? Mapping => string.IsNullOrEmpty(ServerPathPrefix) || string.IsNullOrEmpty(ClientPathPrefix) ? null : new PathMapping(ServerPathPrefix, ClientPathPrefix);


    public static string DefaultPath => ClientFolders.PathOf("client.json");

    public static ClientConfig Load(string? path = null)
    {
        path ??= DefaultPath;
        ClientConfig? cfg = null;
        try
        {
            if (File.Exists(path)) cfg = Parse(File.ReadAllText(path));
        }
        catch (Exception) { /* fichier corrompu : configuration vide, l'ecran de connexion redemande */ }
        cfg ??= new ClientConfig();
        cfg.StoragePath = path;
        return cfg;
    }

    /// <summary>Lit une configuration (v1 ou v2) et la migre a la version courante.</summary>
    public static ClientConfig Parse(string json)
    {
        var cfg = JsonSerializer.Deserialize(json, ClientFileJson.Default.ClientConfig) ?? new ClientConfig();
        cfg.Migrate();
        return cfg;
    }

    /// <summary>v1 -> v2 : le peripherique unique devient celui du PFL et du cartwall ; l'antenne reste sur le peripherique par defaut.</summary>
    public void Migrate()
    {
        Air ??= new AudioBusConfig();
        Pfl ??= new AudioBusConfig();
        Cartwall ??= new AudioBusConfig();
        Microphone ??= new MicrophoneConfig();
        VoiceTracking ??= new VoiceTrackingConfig();
        ListenVolume ??= new ListenVolumeConfig();
        ListenVolume.Normalize();
        // Un fichier v1 n'a pas de configVersion (la valeur par defaut est donc la courante) : la presence des anciens champs fait foi.
        bool legacy = !string.IsNullOrEmpty(AudioDeviceId) || !string.IsNullOrEmpty(AudioApi);
        if (ConfigVersion < 2 || legacy)
        {
            if (legacy)
            {
                string api = string.IsNullOrEmpty(AudioApi) ? "WasapiShared" : AudioApi!;
                Pfl = new AudioBusConfig { DeviceId = AudioDeviceId, Api = api, LatencyMs = 20 };
                Cartwall = new AudioBusConfig { DeviceId = AudioDeviceId, Api = api, LatencyMs = 20 };
            }
            ConfigVersion = 2;
        }
        AudioDeviceId = null;
        AudioApi = null;
        Shortcuts = Shortcuts is null ? new Dictionary<string, string>(StringComparer.OrdinalIgnoreCase) : new Dictionary<string, string>(Shortcuts, StringComparer.OrdinalIgnoreCase);
        TrustedServers ??= new List<TrustedServerConfig>();
        ThemePresets ??= new List<ThemePresetConfig>();
        StationOrder = StationOrdering.Clean(StationOrder);
    }

    public void Save(string? path = null)
    {
        path ??= StoragePath ?? DefaultPath;
        Directory.CreateDirectory(Path.GetDirectoryName(path)!);
        string tmp = path + ".tmp";
        File.WriteAllText(tmp, JsonSerializer.Serialize(this, ClientFileJson.Default.ClientConfig));
        File.Move(tmp, path, overwrite: true);
    }

    /// <summary>
    /// Jeton de session neuf (renouvellement glissant, reconnexion, code du telephone) : il remplace celui de la session ouverte, en memoire. Ceux qui gardent la session
    /// (« Rester connecté » face a un serveur anterieur a 1.23) l'apprennent par <see cref="SessionTokenRenewed"/> ; rien ne s'ecrit en clair.
    /// </summary>
    public void RememberSessionToken(string? token)
    {
        SessionToken = token;
        if (token is not null) SessionTokenRenewed?.Invoke(token);
    }

    /// <summary>Jeton de la session ouverte remplace (renouvellement, reconnexion) : le coffre d'une session gardee par son jeton porteur le suit.</summary>
    public event Action<string>? SessionTokenRenewed;

    /// <summary>Jeton laisse en clair dans client.json par un poste anterieur : rendu une fois (pour le coffre), puis oublie, et le fichier se reecrit sans lui.</summary>
    public string? TakeLegacySessionToken()
    {
        string? token = _legacySessionToken;
        _legacySessionToken = null;
        return string.IsNullOrEmpty(token) ? null : token;
    }

    public string ToJson() => JsonSerializer.Serialize(this, ClientFileJson.Default.ClientConfig);

    /// <summary>Copie profonde (brouillon d'edition).</summary>
    public ClientConfig Clone()
    {
        var c = Parse(ToJson());
        c.StoragePath = StoragePath;
        return c;
    }

    /// <summary>Regles de coherence ; chaque message est affichable tel quel. Vide = valide.</summary>
    public IReadOnlyList<string> Validate()
    {
        var errors = new List<string>();
        if (!string.IsNullOrWhiteSpace(ServerUrl) && !HasServer) errors.Add("Adresse du serveur invalide : attendu http://hote:port ou https://…");
        if (!string.IsNullOrWhiteSpace(UpdateUrl) && !IsHttpUrl(UpdateUrl)) errors.Add("Adresse des mises à jour invalide : attendu http://hote:port/updates/ (ou vide pour la déduire du serveur)");
        if (string.IsNullOrWhiteSpace(ClientName)) errors.Add("Le nom du poste est obligatoire");
        if (AirMode is not ("Remote" or "StudioLocal")) errors.Add("Mode d'antenne inconnu : Remote ou StudioLocal");
        var buses = new List<(string, AudioBusConfig)> { ("antenne", Air), ("PFL", Pfl), ("cartwall", Cartwall) };
        if (AirB is not null) buses.Add(("player B", AirB));
        foreach (var (name, bus) in buses)
        {
            if (bus.LatencyMs is < 5 or > 200) errors.Add($"Latence {name} : entre 5 et 200 ms");
            if (!Enum.TryParse<Radio.Audio.AudioApi>(bus.Api, true, out var api) || !Enum.IsDefined(api) || api == Radio.Audio.AudioApi.Null)
                errors.Add($"API audio {name} inconnue : WasapiShared, WasapiExclusive, Asio ou CoreAudio");
            else if (bus.DeviceId is { } id && id.StartsWith("asio:", StringComparison.OrdinalIgnoreCase) != (api == Radio.Audio.AudioApi.Asio))
                errors.Add($"Périphérique {name} : un pilote ASIO demande l'API Asio (et inversement)");
        }
        if (Microphone.LatencyMs is < 5 or > 200) errors.Add("Latence micro : entre 5 et 200 ms");
        if (Microphone.ChannelCount is < 0 or > 2) errors.Add("Canal du micro : tous, un canal ou une paire");
        if (Microphone.ChannelOffset is < 0 or > 255) errors.Add("Canal du micro : entre 1 et 256");
        if (!double.IsFinite(Microphone.OnAirLevelDb) || Microphone.OnAirLevelDb < MicrophoneConfig.MinOnAirLevelDb || Microphone.OnAirLevelDb > MicrophoneConfig.MaxOnAirLevelDb)
            errors.Add($"Niveau du micro à l'antenne : entre {MicrophoneConfig.MinOnAirLevelDb:0} et +{MicrophoneConfig.MaxOnAirLevelDb:0} dB");
        if (CacheBytes < 100L * 1024 * 1024) errors.Add("Cache local : au moins 100 Mo");
        if (string.IsNullOrEmpty(ServerPathPrefix) != string.IsNullOrEmpty(ClientPathPrefix)) errors.Add("Correspondance de chemins : renseigner les deux préfixes, ou aucun");
        var vt = VoiceTracking;
        if (vt.HighPassHz is < 0 or > 300) errors.Add("Voice tracking : coupe-bas entre 0 (aucun) et 300 Hz");
        if (vt.GateThresholdDbfs is < -80 or > 0) errors.Add("Voice tracking : seuil de gate entre -80 et 0 dBFS");
        if (vt.CompressorThresholdDbfs is < -40 or > 0) errors.Add("Voice tracking : seuil de compression entre -40 et 0 dBFS");
        if (vt.CompressorRatio is < 1 or > 20) errors.Add("Voice tracking : ratio entre 1 et 20");
        if (vt.MakeupGainDb is < 0 or > 24) errors.Add("Voice tracking : gain de rattrapage entre 0 et 24 dB");
        if (vt.LimiterCeilingDbfs is < -6 or > 0) errors.Add("Voice tracking : plafond du limiteur entre -6 et 0 dBFS");
        if (LogLevel is not ("Information" or "Debug" or "Warning")) errors.Add("Niveau de journal : Information, Debug ou Warning");
        foreach (var kv in Shortcuts) if (string.IsNullOrWhiteSpace(kv.Value)) errors.Add($"Raccourci vide pour « {kv.Key} »");
        foreach (var t in TrustedServers)
        {
            if (string.IsNullOrWhiteSpace(t.Host) || t.Port is < 1 or > 65535) errors.Add("Certificat épinglé : hôte et port (1 à 65535) obligatoires");
            else if (!IsFingerprint(t.FingerprintSha256)) errors.Add($"Certificat épinglé pour « {t.Host}:{t.Port} » : empreinte SHA-256 attendue sous la forme AB:CD:… (32 octets)");
        }
        return errors;
    }
}
