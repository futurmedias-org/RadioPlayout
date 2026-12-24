using Radio.Audio;
using Radio.Client.NativeAudio.Interop;

namespace Radio.Client.NativeAudio;

/// <summary>Backend effectivement ouvert par un contexte miniaudio (RA_BACKEND_*).</summary>
public enum NativeAudioBackend
{
    Other = 0,
    /// <summary>Backend null de miniaudio : horloge logicielle, aucun peripherique (tests sans carte son).</summary>
    Null = 1,
    Wasapi = 2,
    CoreAudio = 3,
    PulseAudio = 4,
    Alsa = 5,
    Jack = 6,
}

/// <summary>
/// Un peripherique vu par miniaudio. <see cref="Id"/> : WASAPI = identifiant de point de terminaison MMDevice (le meme que NAudio, les reglages
/// existants restent valides) ; Core Audio = UID du peripherique. Canaux et frequence : format de mixage partage, 0 = inconnu ou non lu.
/// </summary>
public sealed record NativeAudioDevice(string Id, string Name, bool IsDefault, int Channels, int SampleRate);

/// <summary>Chargement et version de la bibliotheque native radioaudio.</summary>
public static class MiniaudioLibrary
{
    /// <summary>
    /// Charge la bibliotheque native (a cote de l'executable) et verifie sa version d'interface. Leve <see cref="DllNotFoundException"/>
    /// si elle manque pour ce systeme, si elle n'est pas de la bonne architecture ou si elle est d'une autre version.
    /// </summary>
    public static void EnsureLoaded()
    {
        int abi;
        try { abi = RadioAudioNative.AbiVersionOf(); }
        catch (DllNotFoundException) { throw; }
        catch (BadImageFormatException ex) { throw new DllNotFoundException("Bibliothèque radioaudio d'une autre architecture : " + ex.Message, ex); }
        catch (EntryPointNotFoundException ex) { throw new DllNotFoundException("Bibliothèque radioaudio incomplète : " + ex.Message, ex); }
        if (abi != RadioAudioNative.AbiVersion)
            throw new DllNotFoundException($"Bibliothèque radioaudio de version d'interface {abi}, {RadioAudioNative.AbiVersion} attendue : reconstruire native/radioaudio.");
    }

    /// <summary>Vrai si la bibliotheque native se charge ; sinon <paramref name="reason"/> dit pourquoi.</summary>
    public static bool IsAvailable(out string? reason)
    {
        try { EnsureLoaded(); reason = null; return true; }
        catch (DllNotFoundException ex) { reason = ex.Message; return false; }
    }

    /// <summary>Version de miniaudio compilee dans la bibliotheque (« 0.11.26 »).</summary>
    public static unsafe string MiniaudioVersion
    {
        get { EnsureLoaded(); return RadioAudioNative.Utf8(RadioAudioNative.MiniaudioVersion()); }
    }
}

/// <summary>
/// Contexte miniaudio : le pilote du systeme (WASAPI sous Windows, Core Audio sous macOS, PulseAudio ou ALSA sous Linux), ou le backend null
/// pour les tests. Un contexte du systeme ne retombe jamais en silence sur le backend null : sans pilote, la construction echoue.
/// Enumeration et ouverture sont serialisees par la bibliotheque native ; jamais appelees depuis un thread audio.
/// </summary>
public sealed unsafe class MiniaudioContext : IDisposable
{
    private nint _handle;
    private readonly HashSet<NativeStream> _streams = new();

    /// <summary>Contexte du pilote du systeme, ou backend null (<paramref name="nullBackend"/>, tests sans carte son).</summary>
    public MiniaudioContext(bool nullBackend = false) : this(nullBackend ? RadioAudioNative.ContextNullBackend : 0) { }

    internal MiniaudioContext(int flags)
    {
        MiniaudioLibrary.EnsureLoaded();
        nint handle;
        int result = RadioAudioNative.ContextCreate(flags, &handle);
        if (result != 0) throw new InvalidOperationException($"Aucun pilote audio utilisable : {RadioAudioNative.Describe(result)}.");
        _handle = handle;
        Backend = (NativeAudioBackend)RadioAudioNative.ContextBackend(handle);
        BackendName = Backend switch
        {
            NativeAudioBackend.Null => "null",
            _ => RadioAudioNative.Utf8(RadioAudioNative.ContextBackendName(handle)),
        };
    }

    /// <summary>Contexte de test : backend null, et toute ouverture en mode exclusif refusee (pour eprouver le repli en partage).</summary>
    internal static MiniaudioContext NullRefusingExclusive() => new(RadioAudioNative.ContextNullBackend | RadioAudioNative.ContextDenyExclusive);

    public NativeAudioBackend Backend { get; }

    /// <summary>Nom du pilote selon miniaudio (« WASAPI », « Core Audio », « null »).</summary>
    public string BackendName { get; }

    /// <summary>Pilote d'un systeme reel (pas le backend null de test).</summary>
    public bool IsSystemDriver => Backend != NativeAudioBackend.Null;

    /// <summary>Valeur de <see cref="AudioApi"/> du mode partage de ce pilote (WASAPI partage, Core Audio ; Null pour les autres).</summary>
    public AudioApi SharedApi => Backend switch
    {
        NativeAudioBackend.Wasapi => AudioApi.WasapiShared,
        NativeAudioBackend.CoreAudio => AudioApi.CoreAudio,
        _ => AudioApi.Null,
    };

    internal nint Handle
    {
        get
        {
            ObjectDisposedException.ThrowIf(_handle == 0, this);
            return _handle;
        }
    }

    /// <summary>Peripheriques d'un sens ; <paramref name="withFormat"/> lit aussi le format de mixage de chacun (un peu plus long).</summary>
    public IReadOnlyList<NativeAudioDevice> Devices(bool capture, bool withFormat = false)
    {
        int capacity = 32;
        while (true)
        {
            var buffer = new RaDeviceInfo[capacity];
            int total;
            fixed (RaDeviceInfo* items = buffer)
            {
                int result = RadioAudioNative.Enumerate(Handle, capture ? RadioAudioNative.KindCapture : RadioAudioNative.KindPlayback, withFormat ? 1 : 0, items, capacity, &total);
                if (result != 0) throw new InvalidOperationException($"Énumération des {(capture ? "entrées" : "sorties")} impossible : {RadioAudioNative.Describe(result)}.");
                if (total <= capacity)
                {
                    var list = new List<NativeAudioDevice>(total);
                    for (int i = 0; i < total; i++)
                    {
                        RaDeviceInfo* d = items + i;
                        list.Add(new NativeAudioDevice(RadioAudioNative.Utf8(d->Id), RadioAudioNative.Utf8(d->Name), d->IsDefault != 0, d->Channels, d->SampleRate));
                    }
                    return list;
                }
            }
            capacity = total; // la liste a grandi entre-temps : on relit avec un tableau assez grand
        }
    }

    /// <summary>
    /// Format de mixage partage d'un peripherique (null = celui par defaut) : WASAPI = GetMixFormat, Core Audio = frequence nominale. Canaux
    /// ou frequence a 0 = inconnus (backend null). Leve si le peripherique est absent.
    /// </summary>
    public (int Channels, int SampleRate) MixFormat(bool capture, string? deviceId)
    {
        int channels, rate;
        int result = RadioAudioNative.MixFormat(Handle, capture ? RadioAudioNative.KindCapture : RadioAudioNative.KindPlayback, deviceId, &channels, &rate);
        if (result != 0)
        {
            string which = deviceId is null ? (capture ? "de l'entrée par défaut" : "de la sortie par défaut") : $"de « {deviceId} »";
            throw new InvalidOperationException($"Format de mixage {which} illisible : {RadioAudioNative.Describe(result)}.");
        }
        return (channels, rate);
    }

    /// <summary>
    /// Identifiant a ouvrir : null = peripherique par defaut ; sinon l'identifiant exact, ou a defaut le premier peripherique dont le nom
    /// contient le texte (meme regle que NAudio) ; leve s'il n'y en a aucun.
    /// </summary>
    public string? ResolveId(bool capture, string? idOrName)
    {
        if (string.IsNullOrWhiteSpace(idOrName)) return null;
        var all = Devices(capture);
        var exact = all.FirstOrDefault(d => string.Equals(d.Id, idOrName, StringComparison.OrdinalIgnoreCase));
        if (exact is not null) return exact.Id;
        var byName = all.FirstOrDefault(d => d.Name.Contains(idOrName, StringComparison.OrdinalIgnoreCase));
        return byName?.Id ?? throw new ArgumentException(capture
            ? $"Périphérique d'entrée introuvable : « {idOrName} »."
            : $"Périphérique de sortie introuvable : « {idOrName} ».");
    }

    internal void Track(NativeStream stream) { lock (_streams) _streams.Add(stream); }
    internal void Untrack(NativeStream stream) { lock (_streams) _streams.Remove(stream); }

    /// <summary>Ferme les flux encore ouverts, puis le contexte.</summary>
    public void Dispose()
    {
        if (_handle == 0) return;
        NativeStream[] open;
        lock (_streams) open = _streams.ToArray();
        foreach (var s in open) s.Dispose();
        RadioAudioNative.ContextDestroy(_handle);
        _handle = 0;
    }
}
