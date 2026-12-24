using Radio.Audio;
using Radio.Client.Core;
using Radio.Client.Core.Settings;

namespace Radio.Client.Presentation.Settings;

/// <summary>
/// Sorties audio du poste vues par les Paramètres : rouvrir un bus sur un autre peripherique et jouer un bip de test. Le client les fournit
/// (Avalonia : AudioHost, par le moteur audio commun, sans rien de propre a Windows dans l'interface) ; sans elles, tout s'applique au
/// prochain lancement.
/// </summary>
public interface IPosteAudioOutputs
{
    /// <summary>Aucune carte son ouverte (horloge logicielle) : rien ne s'entend, un changement de sortie attend le prochain lancement.</summary>
    bool IsSoftware { get; }
    /// <summary>Rouvre le bus (PFL, cartwall) sur la sortie donnee ; rend le nom du peripherique ouvert, leve en cas d'echec (l'ancienne sortie est rouverte).</summary>
    string Reopen(BusKind bus, AudioBusConfig settings);
    /// <summary>Bip court sur le bus avec la sortie donnee (ouverte le temps du test si elle differe) ; null si tout va bien, sinon la raison.</summary>
    Task<string?> TestAsync(BusKind bus, AudioBusConfig settings, CancellationToken ct = default);
}

/// <summary>Aucun peripherique enumere (tests, poste sans audio) : les listes ne proposent que « par défaut ».</summary>
public sealed class EmptyAudioDeviceCatalog : IAudioDeviceCatalog
{
    public IReadOnlyList<AudioDeviceInfo> Outputs() => Array.Empty<AudioDeviceInfo>();
    public IReadOnlyList<Radio.Audio.Recording.AudioInputDeviceInfo> Inputs() => Array.Empty<Radio.Audio.Recording.AudioInputDeviceInfo>();
}

/// <summary>
/// Application des Paramètres du nouveau poste au poste en marche (meme contrat que celui de l'ancien client Windows) : PFL et cartwall rouverts a chaud quand
/// une carte son est ouverte ; l'antenne jamais quand ce poste la tient en studio local (refus ecrit), sinon a la prochaine ouverture du studio
/// local ; micro et traitement de la voix a la prochaine prise (et tout de suite pour le micro a l'antenne, rouvert au besoin) ; raccourcis et animations tout de suite ; serveur et nom du poste a la
/// prochaine connexion. Rien de ce qui ne peut pas s'appliquer a chaud ne casse l'antenne.
/// </summary>
public sealed class PosteSettingsApplier : ISettingsApplier
{
    private readonly Func<bool> _airHeld;
    private readonly IPosteAudioOutputs? _outputs;
    private readonly Action<IReadOnlyDictionary<string, string>>? _applyShortcuts;
    private readonly Action? _voiceChanged;
    private readonly Action<bool>? _applyMotion;
    private readonly Func<ClientConfig, string?>? _liveMicChanged;

    /// <param name="liveMicChanged">Micro a l'antenne de la session (studio local, demonstration) : applique les reglages et rend la phrase ; null = aucun micro ouvert par la session.</param>
    public PosteSettingsApplier(Func<bool> airHeld, IPosteAudioOutputs? outputs = null, Action<IReadOnlyDictionary<string, string>>? applyShortcuts = null,
        Action? voiceChanged = null, Action<bool>? applyMotion = null, Func<ClientConfig, string?>? liveMicChanged = null)
    {
        _airHeld = airHeld;
        _outputs = outputs;
        _applyShortcuts = applyShortcuts;
        _voiceChanged = voiceChanged;
        _applyMotion = applyMotion;
        _liveMicChanged = liveMicChanged;
    }

    public bool IsAirHeld => _airHeld();

    private static string Label(BusKind kind) => kind switch
    {
        BusKind.Air => "Antenne (player A)",
        BusKind.AirB => "Player B",
        BusKind.Pfl => "Pré-écoute (PFL)",
        _ => "Cartoucheur",
    };

    public Task<SettingsApplyResult> ApplyAsync(ClientConfig previous, ClientConfig next, CancellationToken ct = default)
    {
        var messages = new List<string>();
        bool restart = false;
        if (!previous.Air.SameAs(next.Air))
        {
            if (IsAirHeld) return Task.FromResult(new SettingsApplyResult(false, new[] { "Ce poste tient l'antenne : rendez la main au serveur avant de changer la sortie antenne." }, false));
            messages.Add("Antenne : prise en compte à la prochaine ouverture du studio local");
        }
        bool airBChanged = (previous.AirB is null) != (next.AirB is null) || (previous.AirB is { } pb && next.AirB is { } nb && !pb.SameAs(nb));
        if (airBChanged)
        {
            restart = true;
            messages.Add(next.AirB is null ? "Player B : de nouveau sur la carte du player A au prochain lancement" : "Player B : carte son dédiée prise en compte au prochain lancement");
        }
        foreach (var (kind, before, after) in new[] { (BusKind.Pfl, previous.Pfl, next.Pfl), (BusKind.Cartwall, previous.Cartwall, next.Cartwall) })
        {
            if (before.SameAs(after)) continue;
            if (_outputs is null || _outputs.IsSoftware) { restart = true; messages.Add($"{Label(kind)} : prise en compte au prochain lancement"); continue; }
            try { messages.Add($"{Label(kind)} : sortie rouverte sur « {_outputs.Reopen(kind, after)} »"); }
            catch (Exception ex) { restart = true; messages.Add($"{Label(kind)} : impossible à chaud ({ex.Message}) ; prise en compte au prochain lancement"); }
        }
        if (!previous.VoiceTracking.SameAs(next.VoiceTracking) || !previous.Microphone.SameAs(next.Microphone))
        {
            _voiceChanged?.Invoke();
            messages.Add("Micro et traitement de la voix : pris en compte à la prochaine prise");
            // Micro a l'antenne : niveau et traitement tout de suite, peripherique ou canal en rouvrant l'entree ; sans micro dans la session
            // (telecommande, pas de session), a la prochaine ouverture du studio local.
            messages.Add(_liveMicChanged?.Invoke(next) ?? "Micro à l'antenne : pris en compte à la prochaine ouverture du studio local");
        }
        if (!SameShortcuts(previous.Shortcuts, next.Shortcuts))
        {
            _applyShortcuts?.Invoke(Shortcuts.ShortcutCatalog.Resolve(next.Shortcuts));
            messages.Add("Raccourcis appliqués");
        }
        if (previous.ReduceMotion != next.ReduceMotion)
        {
            _applyMotion?.Invoke(next.ReduceMotion);
            messages.Add(next.ReduceMotion ? "Animations réduites" : "Animations : selon le système");
        }
        if (previous.ServerUrl != next.ServerUrl || previous.ClientName != next.ClientName || previous.AirMode != next.AirMode) messages.Add("Serveur et nom du poste : à la prochaine connexion");
        return Task.FromResult(new SettingsApplyResult(true, messages, restart));
    }

    private static bool SameShortcuts(IReadOnlyDictionary<string, string> a, IReadOnlyDictionary<string, string> b)
    {
        var ra = Shortcuts.ShortcutCatalog.Resolve(a);
        var rb = Shortcuts.ShortcutCatalog.Resolve(b);
        return ra.All(kv => rb.TryGetValue(kv.Key, out var v) && Shortcuts.ShortcutCatalog.SameGesture(kv.Value, v));
    }

    public async Task<string?> TestBusAsync(BusKind bus, AudioBusConfig settings, CancellationToken ct = default)
    {
        if (bus is BusKind.Air or BusKind.AirB)
        {
            if (IsAirHeld) return "ce poste tient l'antenne : pas de bip à l'antenne";
            return "bus d'antenne ouvert seulement en studio local : testez-le depuis le studio local";
        }
        if (_outputs is null) return "aucune sortie audio pilotable dans ce poste";
        if (_outputs.IsSoftware) return "audio logiciel : aucune carte son ouverte sur ce poste, rien ne s'entend (vérifiez la sortie choisie, puis relancez le poste)";
        return await _outputs.TestAsync(bus, settings, ct);
    }
}
