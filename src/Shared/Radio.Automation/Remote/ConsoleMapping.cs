using System.Globalization;
using System.Text.Json;
using System.Text.Json.Serialization;

namespace Radio.Automation.Remote;

/// <summary>Pilote de console de studio du poste.</summary>
public enum ConsoleDriver
{
    None = 0,
    /// <summary>DHD RM2200D : trames TCP sur le port 2200 (le PC ecoute la console, rien n'est renvoye), decouverte UDP sur 2201.</summary>
    DhdRm2200d = 1,
}

/// <summary>Impulsion (le front actif agit, comme un clic) ou suivi (le front actif demarre, le front relache arrete).</summary>
public enum ConsoleRuleMode { Pulse = 0, Tally = 1 }

/// <summary>Ce que fait le relachement d'un deck suivi (mode Tally) : arret net ou fondu.</summary>
public enum ConsoleReleaseAction { Stop = 0, Fade = 1 }

/// <summary>
/// Ce qui declenche une regle depuis le protocole decode (ADR-0038, complement du 2026-09-24) : le fader a l'antenne (bit 0x4000 de
/// l'etat de la tranche : ouvert et ON), la voie ON (bit 0x2000), une touche par son identifiant, ou — l'ancien mecanisme — une trame
/// apprise par l'exemple (touches non identifiees).
/// </summary>
public enum ConsoleTriggerKind
{
    Learned = 0,
    FaderOnAir = 1,
    FaderOn = 2,
    Key = 3,
}

/// <summary>Action du poste declenchee par une regle de console.</summary>
public enum ConsoleActionKind
{
    DeckAPlay = 0,
    DeckBPlay = 1,
    DeckAPfl = 2,
    DeckBPfl = 3,
    /// <summary>Case du cartwall (CartIndex, 1 = premiere case de la page affichee).</summary>
    Cartwall = 4,
    PlayNext = 5,
    Fade = 6,
    Stop = 7,
    ModeAuto = 8,
    ModeAssist = 9,
    ModeLive = 10,
    /// <summary>Declencheur REST envoye au serveur (cle ServerKey) : les liaisons du serveur font le reste (listes d'actions nommees).</summary>
    ServerTrigger = 11,
}

/// <summary>Une regle : un declencheur (fader a l'antenne, voie ON, touche, ou trame apprise) et l'action du poste.</summary>
public sealed class ConsoleRule
{
    public const int MaxFader = 16;

    public string Id { get; set; } = NewId();
    public string Label { get; set; } = "";
    public bool IsEnabled { get; set; } = true;
    /// <summary>Nature du declencheur ; les nouvelles regles suivent le fader a l'antenne.</summary>
    public ConsoleTriggerKind Trigger { get; set; } = ConsoleTriggerKind.FaderOnAir;
    /// <summary>Trame de l'etat actif (fader ouvert, touche enfoncee), en hexadecimal ; vide = declencheur non appris (regles Learned, ou Key sans identifiant).</summary>
    public string? OnHex { get; set; }
    public string? OnMaskHex { get; set; }
    /// <summary>Trame de l'etat relache (fader ferme, touche relachee) ; vide = la regle n'agit qu'a l'activation.</summary>
    public string? OffHex { get; set; }
    public string? OffMaskHex { get; set; }
    public ConsoleActionKind Action { get; set; } = ConsoleActionKind.DeckAPlay;
    public ConsoleRuleMode Mode { get; set; } = ConsoleRuleMode.Tally;
    public ConsoleReleaseAction Release { get; set; } = ConsoleReleaseAction.Stop;
    /// <summary>Case du cartwall, 1 = premiere case.</summary>
    public int CartIndex { get; set; } = 1;
    /// <summary>Cle du declencheur REST (action ServerTrigger) ; « :off » lui est ajoute au relachement d'une regle suivie.</summary>
    public string? ServerKey { get; set; }
    /// <summary>Numero de fader (1..16) : le fader suivi par les declencheurs FaderOnAir / FaderOn ; informatif pour les autres.</summary>
    public int? Channel { get; set; }
    /// <summary>Identifiant 16 bits de la touche (declencheur Key), rempli par « Écouter la touche ».</summary>
    public int? KeyId { get; set; }

    /// <summary>Le declencheur est complet : fader choisi, touche identifiee, ou trame apprise.</summary>
    [JsonIgnore]
    public bool IsLearned => Trigger switch
    {
        ConsoleTriggerKind.FaderOnAir or ConsoleTriggerKind.FaderOn => IsValidFader(Channel),
        ConsoleTriggerKind.Key => KeyId is not null || HasOnSignature,
        _ => HasOnSignature,
    };
    [JsonIgnore] public bool HasOnSignature => !string.IsNullOrWhiteSpace(OnHex);
    [JsonIgnore] public bool HasRelease => !string.IsNullOrWhiteSpace(OffHex);
    [JsonIgnore] public bool IsTyped => Trigger != ConsoleTriggerKind.Learned;
    [JsonIgnore] public ConsoleSignature? OnSignature => ConsoleSignature.TryParse(OnHex, OnMaskHex, out var s) ? s : null;
    [JsonIgnore] public ConsoleSignature? OffSignature => ConsoleSignature.TryParse(OffHex, OffMaskHex, out var s) ? s : null;
    /// <summary>Le front relache a un sens pour cette regle (mode Suivi d'une action qui le connait).</summary>
    [JsonIgnore] public bool ReleaseMatters => Mode == ConsoleRuleMode.Tally && UsesMode(Action);

    public static bool IsValidFader(int? fader) => fader is >= 1 and <= MaxFader;

    /// <summary>Declencheur pour le reconnaisseur ; null tant que la regle n'est pas complete.</summary>
    public ConsoleTrigger? ToTrigger()
    {
        switch (Trigger)
        {
            case ConsoleTriggerKind.FaderOnAir when IsValidFader(Channel):
                return ConsoleTrigger.ForFader(Id, Channel!.Value, onAir: true, ReleaseMatters);
            case ConsoleTriggerKind.FaderOn when IsValidFader(Channel):
                return ConsoleTrigger.ForFader(Id, Channel!.Value, onAir: false, ReleaseMatters);
            case ConsoleTriggerKind.Key when KeyId is { } key:
                return ConsoleTrigger.ForKey(Id, key, ReleaseMatters);
            case ConsoleTriggerKind.Key:
            case ConsoleTriggerKind.Learned:
                return OnSignature is { } on ? new ConsoleTrigger(Id, on, OffSignature) : null;
            default:
                return null;
        }
    }

    public void SetOn(ConsoleSignature? s) { OnHex = s?.CompactHex; OnMaskHex = s is null || s.IsExact ? null : s.MaskHex; }
    public void SetOff(ConsoleSignature? s) { OffHex = s?.CompactHex; OffMaskHex = s is null || s.IsExact ? null : s.MaskHex; }

    public ConsoleRule Clone() => (ConsoleRule)MemberwiseClone();

    public static string NewId() => Guid.NewGuid().ToString("N")[..8];

    /// <summary>Le mode Pulse / Tally a un sens pour cette action.</summary>
    public static bool UsesMode(ConsoleActionKind a) => a is ConsoleActionKind.DeckAPlay or ConsoleActionKind.DeckBPlay or ConsoleActionKind.DeckAPfl or ConsoleActionKind.DeckBPfl or ConsoleActionKind.Cartwall or ConsoleActionKind.ServerTrigger;
    public static bool UsesRelease(ConsoleActionKind a) => a is ConsoleActionKind.DeckAPlay or ConsoleActionKind.DeckBPlay;

    /// <summary>
    /// Action de transport (PLAY d'un deck et son STOP / FADE de relachement, PLAY NEXT, FADE, STOP) : ignoree en AUTO (verrou de transport,
    /// complement ADR-0008 du 2026-10). PFL, cartwall, modes et declencheur serveur restent actifs.
    /// </summary>
    public static bool IsTransport(ConsoleActionKind a) => a is ConsoleActionKind.DeckAPlay or ConsoleActionKind.DeckBPlay or ConsoleActionKind.PlayNext or ConsoleActionKind.Fade or ConsoleActionKind.Stop;
}

/// <summary>
/// Configuration de la console du poste : pilote, adresse, decoupage des trames, capture, regles. Fichier
/// %LocalAppData%\RadioPlayout\console.json, importable / exportable tel quel (un poste se duplique en copiant le fichier).
/// Version 2 (2026-09-24) : decoupage DHD par defaut et declencheurs types ; un fichier de version 1 garde ses regles apprises.
/// </summary>
public sealed class ConsoleMapping
{
    public const int CurrentVersion = 2;
    public const int DefaultPort = 2200;
    public const int DiscoveryPort = 2201;

    public int Version { get; set; } = CurrentVersion;
    public ConsoleDriver Driver { get; set; } = ConsoleDriver.None;
    public string Host { get; set; } = "";
    public int Port { get; set; } = DefaultPort;
    public ConsoleFraming Framing { get; set; } = ConsoleFraming.Dhd;
    /// <summary>Capture brute des trames dans %LocalAppData%\RadioPlayout\console\capture-&lt;date&gt;.log (diagnostic, decodage ulterieur).</summary>
    public bool CaptureEnabled { get; set; }
    public List<ConsoleRule> Rules { get; set; } = new();

    [JsonIgnore] public string? StoragePath { get; set; }
    [JsonIgnore] public bool IsConfigured => Driver != ConsoleDriver.None && !string.IsNullOrWhiteSpace(Host);


    public static string DefaultPath => Path.Combine(SettingsDir, "console.json");
    public static string DefaultCaptureDirectory => Path.Combine(SettingsDir, "console");

    /// <summary>Dossier des reglages du poste : RADIO_SETTINGS_DIR s'il est pose (tests, essais), sinon %LocalAppData%\RadioPlayout (voir ClientFolders du client).</summary>
    private static string SettingsDir => Environment.GetEnvironmentVariable("RADIO_SETTINGS_DIR") is { Length: > 0 } dir
        ? Path.GetFullPath(dir.Trim()) : Path.Combine(Environment.GetFolderPath(Environment.SpecialFolder.LocalApplicationData), "RadioPlayout");

    public static ConsoleMapping Load(string? path = null)
    {
        path ??= DefaultPath;
        ConsoleMapping? m = null;
        try { if (File.Exists(path)) m = Parse(File.ReadAllText(path)); }
        catch (Exception) { /* fichier illisible : configuration vide, la fenetre Parametres redemande */ }
        m ??= new ConsoleMapping();
        m.StoragePath = path;
        return m;
    }

    /// <summary>
    /// Lit un fichier ; un fichier de version 1 (avant le decodage du protocole) passe du decoupage « Blocs de 16 » au decoupage DHD et ses
    /// regles, toutes apprises par l'exemple, restent des declencheurs Learned.
    /// </summary>
    public static ConsoleMapping Parse(string json)
    {
        var m = JsonSerializer.Deserialize(json, AutomationFileJson.Default.ConsoleMapping) ?? new ConsoleMapping();
        m.Rules ??= new List<ConsoleRule>();
        m.Host ??= "";
        bool legacy = m.Version < 2;
        foreach (var r in m.Rules)
        {
            if (string.IsNullOrWhiteSpace(r.Id)) r.Id = ConsoleRule.NewId();
            r.Label ??= "";
            if (legacy) r.Trigger = ConsoleTriggerKind.Learned;
        }
        if (legacy && m.Framing == ConsoleFraming.Blocks16) m.Framing = ConsoleFraming.Dhd;
        if (m.Version < CurrentVersion) m.Version = CurrentVersion;
        return m;
    }

    public void Save(string? path = null)
    {
        path ??= StoragePath ?? DefaultPath;
        Directory.CreateDirectory(Path.GetDirectoryName(path)!);
        string tmp = path + ".tmp";
        File.WriteAllText(tmp, ToJson());
        File.Move(tmp, path, overwrite: true);
    }

    public string ToJson() => JsonSerializer.Serialize(this, AutomationFileJson.Default.ConsoleMapping);

    public ConsoleMapping Clone()
    {
        var c = Parse(ToJson());
        c.StoragePath = StoragePath;
        return c;
    }

    /// <summary>Meme connexion (pilote, adresse, port, decoupage) : un changement impose de reconnecter.</summary>
    public bool SameLinkAs(ConsoleMapping other)
        => Driver == other.Driver && string.Equals(Host.Trim(), other.Host.Trim(), StringComparison.OrdinalIgnoreCase) && Port == other.Port && Framing == other.Framing;

    /// <summary>Declencheurs des regles actives et completes.</summary>
    public IEnumerable<ConsoleTrigger> Triggers() => Rules.Where(r => r.IsEnabled).Select(r => r.ToTrigger()).Where(t => t is not null)!;

    /// <summary>Regles de coherence ; chaque message est affichable tel quel. Vide = valide.</summary>
    public IReadOnlyList<string> Validate()
    {
        var errors = new List<string>();
        if (Driver != ConsoleDriver.None)
        {
            if (string.IsNullOrWhiteSpace(Host)) errors.Add("Console : l'adresse IP de la console est obligatoire (visible dans RM2200D.exe)");
            else if (Uri.CheckHostName(Host.Trim()) == UriHostNameType.Unknown) errors.Add($"Console : adresse « {Host} » illisible (attendu une adresse IP ou un nom d'hôte)");
        }
        if (Port is < 1 or > 65535) errors.Add("Console : port entre 1 et 65535 (2200 pour le RM2200D)");
        var ids = new HashSet<string>(StringComparer.Ordinal);
        foreach (var r in Rules)
        {
            string name = string.IsNullOrWhiteSpace(r.Label) ? "(sans libellé)" : r.Label;
            if (!ids.Add(r.Id)) errors.Add($"Console : règle « {name} » en double (identifiant {r.Id})");
            if (!string.IsNullOrWhiteSpace(r.OnHex) && !ConsoleSignature.TryParse(r.OnHex, r.OnMaskHex, out _)) errors.Add($"Console : trame d'activation illisible pour « {name} »");
            if (!string.IsNullOrWhiteSpace(r.OffHex) && !ConsoleSignature.TryParse(r.OffHex, r.OffMaskHex, out _)) errors.Add($"Console : trame de relâchement illisible pour « {name} »");
            if (r.Action == ConsoleActionKind.Cartwall && r.CartIndex is < 1 or > 96) errors.Add($"Console : « {name} » : numéro de case du cartwall entre 1 et 96");
            if (r.Action == ConsoleActionKind.ServerTrigger && string.IsNullOrWhiteSpace(r.ServerKey)) errors.Add($"Console : « {name} » : la clé du déclencheur serveur est obligatoire");
            switch (r.Trigger)
            {
                case ConsoleTriggerKind.FaderOnAir:
                case ConsoleTriggerKind.FaderOn:
                    if (!ConsoleRule.IsValidFader(r.Channel)) errors.Add($"Console : « {name} » : le déclencheur « {ConsoleLabels.Trigger(r.Trigger)} » demande un numéro de fader entre 1 et 16 (bouton Écouter)");
                    break;
                case ConsoleTriggerKind.Key:
                    if (r.KeyId is null && !r.HasOnSignature) errors.Add($"Console : « {name} » : le déclencheur « Touche » demande l'identifiant de la touche (bouton Écouter la touche)");
                    if (r.KeyId is < 0 or > 0xFFFF) errors.Add($"Console : « {name} » : identifiant de touche entre 0x0000 et 0xFFFF");
                    if (r.Channel is < 1 or > 64) errors.Add($"Console : « {name} » : numéro de fader entre 1 et 64");
                    break;
                default:
                    if (r.Channel is < 1 or > 64) errors.Add($"Console : « {name} » : numéro de fader entre 1 et 64");
                    break;
            }
        }
        return errors;
    }
}

/// <summary>Libelles francais des choix de la console (partages par la fenetre Parametres, le journal et la puce d'etat).</summary>
public static class ConsoleLabels
{
    public static string Driver(ConsoleDriver d) => d switch { ConsoleDriver.DhdRm2200d => "DHD RM2200D", _ => "Aucune" };

    public static string Framing(ConsoleFraming f) => f switch
    {
        ConsoleFraming.Raw => "Flux brut (sans découpage)",
        ConsoleFraming.Blocks16 => "Blocs de 16 octets (ancien)",
        _ => "DHD (FD + longueur, recommandé)",
    };

    public static string Mode(ConsoleRuleMode m) => m switch { ConsoleRuleMode.Tally => "Suivi", _ => "Impulsion" };

    public static string Release(ConsoleReleaseAction r) => r switch { ConsoleReleaseAction.Fade => "FADE", _ => "STOP" };

    public static string Trigger(ConsoleTriggerKind k) => k switch
    {
        ConsoleTriggerKind.FaderOnAir => "Fader à l'antenne (ouvert et ON)",
        ConsoleTriggerKind.FaderOn => "Touche ON du fader",
        ConsoleTriggerKind.Key => "Touche (à écouter)",
        _ => "Trame apprise (ancien)",
    };

    /// <summary>« 0x000F ».</summary>
    public static string KeyId(int id) => "0x" + id.ToString("X4", CultureInfo.InvariantCulture);

    /// <summary>
    /// Colonne DÉCLENCHEUR d'une regle : « Fader 2 à l'antenne », « Fader 2 ON », « Touche ON du fader 2 », « Touche 0x0123 »,
    /// « – fader à choisir », « – touche à écouter » ; regles apprises : « ✓ appris (2 états) », « ✓ appris », « – à apprendre ».
    /// </summary>
    public static string TriggerText(ConsoleRule r)
    {
        switch (r.Trigger)
        {
            case ConsoleTriggerKind.FaderOnAir:
                return ConsoleRule.IsValidFader(r.Channel) ? $"Fader {r.Channel} à l'antenne" : "– fader à choisir";
            case ConsoleTriggerKind.FaderOn:
                return ConsoleRule.IsValidFader(r.Channel) ? $"Fader {r.Channel} ON" : "– fader à choisir";
            case ConsoleTriggerKind.Key:
                if (r.KeyId is { } id) return ConsoleKey.StripOf((ushort)id) is { Offset: ConsoleKey.OnKeyOffset } strip ? $"Touche ON du fader {strip.Fader}" : $"Touche {KeyId(id)}";
                return r.HasOnSignature ? LearnedText(r) : "– touche à écouter";
            default:
                return LearnedText(r);
        }
    }

    private static string LearnedText(ConsoleRule r) => !r.HasOnSignature ? "– à apprendre" : r.HasRelease ? "✓ appris (2 états)" : "✓ appris";

    public static string Action(ConsoleActionKind a) => a switch
    {
        ConsoleActionKind.DeckAPlay => "Deck A : PLAY",
        ConsoleActionKind.DeckBPlay => "Deck B : PLAY",
        ConsoleActionKind.DeckAPfl => "Deck A : PFL",
        ConsoleActionKind.DeckBPfl => "Deck B : PFL",
        ConsoleActionKind.Cartwall => "Cartwall : case",
        ConsoleActionKind.PlayNext => "PLAY NEXT",
        ConsoleActionKind.Fade => "FADE",
        ConsoleActionKind.Stop => "STOP",
        ConsoleActionKind.ModeAuto => "Mode AUTO",
        ConsoleActionKind.ModeAssist => "Mode ASSIST",
        ConsoleActionKind.ModeLive => "Mode LIVE",
        ConsoleActionKind.ServerTrigger => "Déclencheur serveur",
        _ => a.ToString(),
    };

    /// <summary>Phrase complete d'une regle : « Deck A : PLAY (suivi, STOP à la fermeture) », « Cartwall : case 3 (impulsion) ».</summary>
    public static string Describe(ConsoleRule r)
    {
        string action = r.Action switch
        {
            ConsoleActionKind.Cartwall => $"Cartwall : case {r.CartIndex}",
            ConsoleActionKind.ServerTrigger => $"Déclencheur serveur « {r.ServerKey} »",
            _ => Action(r.Action),
        };
        if (!ConsoleRule.UsesMode(r.Action)) return action;
        if (r.Mode == ConsoleRuleMode.Pulse) return action + " (impulsion)";
        return ConsoleRule.UsesRelease(r.Action) ? $"{action} (suivi, {Release(r.Release)} à la fermeture)" : action + " (suivi)";
    }
}
