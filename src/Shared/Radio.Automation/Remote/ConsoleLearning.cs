namespace Radio.Automation.Remote;

/// <summary>
/// Signature d'une trame de console : les octets attendus et un masque (0xFF = l'octet doit correspondre, 0x00 = indifferent).
/// Apprise par l'exemple (ADR-0038) : le protocole du RM2200D n'est pas public, on retient la trame vue pendant le geste.
/// </summary>
public sealed class ConsoleSignature : IEquatable<ConsoleSignature>
{
    public ConsoleSignature(byte[] bytes, byte[]? mask = null)
    {
        if (bytes is null || bytes.Length == 0) throw new ArgumentException("Une signature a au moins un octet", nameof(bytes));
        if (mask is not null && mask.Length != bytes.Length) throw new ArgumentException("Le masque a la longueur de la signature", nameof(mask));
        Bytes = (byte[])bytes.Clone();
        Mask = mask is null ? Enumerable.Repeat((byte)0xFF, bytes.Length).ToArray() : (byte[])mask.Clone();
    }

    public byte[] Bytes { get; }
    public byte[] Mask { get; }
    public int Length => Bytes.Length;
    public string Hex => ConsoleHex.Format(Bytes);
    public string CompactHex => ConsoleHex.Compact(Bytes);
    public string MaskHex => ConsoleHex.Compact(Mask);
    public bool IsExact => Mask.All(m => m == 0xFF);

    /// <summary>Trame entiere identique sur les octets masques (blocs de 16).</summary>
    public bool Matches(ReadOnlySpan<byte> frame)
    {
        if (frame.Length != Bytes.Length) return false;
        for (int i = 0; i < Bytes.Length; i++)
            if (((frame[i] ^ Bytes[i]) & Mask[i]) != 0) return false;
        return true;
    }

    /// <summary>Position de la signature dans un tampon (flux brut), a partir de <paramref name="start"/> ; -1 si absente.</summary>
    public int IndexIn(ReadOnlySpan<byte> buffer, int start = 0)
    {
        for (int at = Math.Max(0, start); at + Bytes.Length <= buffer.Length; at++)
            if (Matches(buffer.Slice(at, Bytes.Length))) return at;
        return -1;
    }

    /// <summary>Copie avec un octet remplace (numerotation des faders).</summary>
    public ConsoleSignature WithByte(int index, byte value)
    {
        var b = (byte[])Bytes.Clone();
        b[index] = value;
        return new ConsoleSignature(b, Mask);
    }

    /// <summary>Copie avec un octet rendu indifferent.</summary>
    public ConsoleSignature Ignoring(int index)
    {
        var m = (byte[])Mask.Clone();
        m[index] = 0;
        return new ConsoleSignature(Bytes, m);
    }

    public static ConsoleSignature Parse(string hex, string? maskHex = null)
        => TryParse(hex, maskHex, out var s) ? s : throw new FormatException($"Signature illisible : « {hex} »");

    public static bool TryParse(string? hex, string? maskHex, out ConsoleSignature signature)
    {
        signature = null!;
        if (!ConsoleHex.TryParse(hex, out var bytes)) return false;
        byte[]? mask = null;
        if (!string.IsNullOrWhiteSpace(maskHex))
        {
            if (!ConsoleHex.TryParse(maskHex, out mask) || mask.Length != bytes.Length) return false;
        }
        signature = new ConsoleSignature(bytes, mask);
        return true;
    }

    public bool Equals(ConsoleSignature? other) => other is not null && Bytes.AsSpan().SequenceEqual(other.Bytes) && Mask.AsSpan().SequenceEqual(other.Mask);
    public override bool Equals(object? obj) => Equals(obj as ConsoleSignature);
    public override int GetHashCode()
    {
        var h = new HashCode();
        h.AddBytes(Bytes);
        h.AddBytes(Mask);
        return h.ToHashCode();
    }
    public override string ToString() => IsExact ? Hex : Hex + " / " + MaskHex;
}

/// <summary>
/// Declencheur nomme. Appris (Learned) : signature de l'etat actif (« fader ouvert », « touche enfoncee ») et, pour une bascule, celle de
/// l'etat relache. Type (protocole decode) : le fader suivi (bit a l'antenne ou bit ON de son etat) ou l'identifiant de touche ; le front
/// relache n'est signale que si <paramref name="WithRelease"/> (regle suivie).
/// </summary>
public sealed record ConsoleTrigger(string Key, ConsoleSignature? On = null, ConsoleSignature? Off = null, ConsoleTriggerKind Kind = ConsoleTriggerKind.Learned, int? Fader = null, int? KeyId = null, bool WithRelease = true)
{
    public bool IsTyped => Kind != ConsoleTriggerKind.Learned;
    /// <summary>Le declencheur signale aussi le front relache (bascule) : signature de repos apprise, ou declencheur type d'une regle suivie.</summary>
    public bool HasRelease => IsTyped ? WithRelease : Off is not null;

    /// <summary>Fader a l'antenne (bit 0x4000) ou voie ON (bit 0x2000) du fader <paramref name="fader"/>.</summary>
    public static ConsoleTrigger ForFader(string key, int fader, bool onAir, bool withRelease = true)
        => new(key, Kind: onAir ? ConsoleTriggerKind.FaderOnAir : ConsoleTriggerKind.FaderOn, Fader: fader, WithRelease: withRelease);

    /// <summary>Touche par identifiant (appui = actif, relachement = relache).</summary>
    public static ConsoleTrigger ForKey(string key, int keyId, bool withRelease = true)
        => new(key, Kind: ConsoleTriggerKind.Key, KeyId: keyId, WithRelease: withRelease);

    /// <summary>Etat actif / relache porte par un message decode pour ce declencheur ; null si le message ne le concerne pas.</summary>
    public bool? Evaluate(ConsoleMessage message) => Kind switch
    {
        ConsoleTriggerKind.FaderOnAir => message is ConsoleFaderState s && s.Fader == Fader ? s.IsOnAir : null,
        ConsoleTriggerKind.FaderOn => message is ConsoleFaderState s && s.Fader == Fader ? s.IsOn : null,
        ConsoleTriggerKind.Key => message is ConsoleKey k && k.Id == KeyId ? k.Pressed : null,
        _ => null,
    };
}

/// <summary>Front detecte : la cle du declencheur, actif (up) ou relache (down), et l'heure.</summary>
public readonly record struct ConsoleEdge(string Key, bool IsOn, DateTime Utc)
{
    public string Edge => IsOn ? "up" : "down";
}

/// <summary>
/// Reconnaissance des declencheurs a l'antenne. Declencheurs types : chaque trame est decodee (<see cref="ConsoleMessage.Parse(ReadOnlySpan{byte})"/>)
/// et l'etat du fader (a l'antenne, ON) ou de la touche est suivi par declencheur : etat inconnu → un message « a l'antenne » declenche
/// l'activation, un message « ferme » declenche le relachement (un STOP inoffensif) ; ensuite seuls les changements comptent, le meme
/// message ne declenche jamais deux fois. Declencheurs appris : correspondance exacte sur les octets masques (trames) ou recherche de motif
/// dans une fenetre glissante (flux brut). Dans les deux cas : fronts (une transition signalee une fois) et anti-rebond (aucune transition
/// d'une meme cle a moins de 50 ms de la precedente).
/// </summary>
public sealed class ConsoleMatcher
{
    public static readonly TimeSpan DefaultDebounce = TimeSpan.FromMilliseconds(50);
    private const int RawWindow = 1024;
    private readonly object _gate = new();
    private readonly TimeSpan _debounce;
    private readonly ConsoleFraming _framing;
    private readonly Dictionary<string, State> _states = new(StringComparer.Ordinal);
    private ConsoleTrigger[] _triggers = Array.Empty<ConsoleTrigger>();
    private bool _hasLearned;
    private bool _hasTyped;
    private byte[] _window = Array.Empty<byte>();

    private sealed class State
    {
        public bool? IsOn;
        public DateTime? LastTransitionUtc;
    }

    public ConsoleMatcher(IEnumerable<ConsoleTrigger>? triggers = null, ConsoleFraming framing = ConsoleFraming.Dhd, TimeSpan? debounce = null)
    {
        _framing = framing;
        _debounce = debounce ?? DefaultDebounce;
        if (triggers is not null) SetTriggers(triggers);
    }

    public IReadOnlyList<ConsoleTrigger> Triggers => _triggers;

    public void SetTriggers(IEnumerable<ConsoleTrigger> triggers)
    {
        lock (_gate)
        {
            _triggers = triggers.ToArray();
            _hasLearned = _triggers.Any(t => !t.IsTyped && t.On is not null);
            _hasTyped = _triggers.Any(t => t.IsTyped);
            foreach (var key in _states.Keys.ToList()) if (_triggers.All(t => t.Key != key)) _states.Remove(key);
        }
    }

    public void Reset()
    {
        lock (_gate) { _states.Clear(); _window = Array.Empty<byte>(); }
    }

    public IReadOnlyList<ConsoleEdge> Feed(ConsoleFrame frame) => Feed(frame.Bytes, frame.Utc);

    public IReadOnlyList<ConsoleEdge> Feed(ReadOnlySpan<byte> bytes, DateTime utc)
    {
        lock (_gate)
        {
            if (_triggers.Length == 0 || bytes.Length == 0) return Array.Empty<ConsoleEdge>();
            var hits = new List<(int Position, ConsoleTrigger Trigger, bool IsOn)>();
            if (_hasLearned)
            {
                if (_framing == ConsoleFraming.Raw) CollectRaw(bytes, hits);
                else CollectBlock(bytes, hits);
            }
            if (_hasTyped) CollectTyped(bytes, hits);
            if (hits.Count == 0) return Array.Empty<ConsoleEdge>();
            hits.Sort((a, b) => a.Position.CompareTo(b.Position));
            var edges = new List<ConsoleEdge>();
            foreach (var (_, trigger, isOn) in hits)
            {
                if (!_states.TryGetValue(trigger.Key, out var state)) _states[trigger.Key] = state = new State();
                bool isToggle = trigger.HasRelease;
                if (isToggle && state.IsOn == isOn) continue; // etat deja connu : pas un front
                if (!isToggle && !isOn) continue; // pas de relachement pour une impulsion
                if (state.LastTransitionUtc is { } last && utc - last < _debounce && utc >= last) continue; // rebond
                state.IsOn = isToggle ? isOn : null;
                state.LastTransitionUtc = utc;
                edges.Add(new ConsoleEdge(trigger.Key, isOn, utc));
            }
            return edges;
        }
    }

    /// <summary>Declencheurs types : la trame decodee donne, pour chaque declencheur concerne, l'etat actif ou relache qu'elle porte.</summary>
    private void CollectTyped(ReadOnlySpan<byte> bytes, List<(int, ConsoleTrigger, bool)> hits)
    {
        if (ConsoleMessage.Parse(bytes) is not { } message || message is ConsoleMeters or ConsoleFaderValue or ConsoleUnknown) return;
        foreach (var t in _triggers)
        {
            if (!t.IsTyped) continue;
            if (t.Evaluate(message) is { } isOn) hits.Add((0, t, isOn));
        }
    }

    private void CollectBlock(ReadOnlySpan<byte> frame, List<(int, ConsoleTrigger, bool)> hits)
    {
        foreach (var t in _triggers)
        {
            if (t.IsTyped || t.On is null) continue;
            if (Hits(t.On, frame)) hits.Add((0, t, true));
            else if (t.Off is not null && Hits(t.Off, frame)) hits.Add((0, t, false));
        }
    }

    /// <summary>Signature de meme longueur : trame entiere ; plus courte (importee d'un flux brut) : cherchee dans la trame.</summary>
    private static bool Hits(ConsoleSignature s, ReadOnlySpan<byte> frame) => s.Length == frame.Length ? s.Matches(frame) : s.Length < frame.Length && s.IndexIn(frame) >= 0;

    private void CollectRaw(ReadOnlySpan<byte> bytes, List<(int, ConsoleTrigger, bool)> hits)
    {
        int oldLength = _window.Length;
        var next = new byte[Math.Min(RawWindow, oldLength + bytes.Length)];
        int keep = next.Length - bytes.Length;
        if (keep > 0) _window.AsSpan(oldLength - keep, keep).CopyTo(next);
        bytes.Slice(Math.Max(0, bytes.Length - next.Length)).CopyTo(next.AsSpan(Math.Max(0, keep)));
        _window = next;
        int newStart = Math.Max(0, keep); // premier octet neuf dans la fenetre
        foreach (var t in _triggers)
        {
            if (t.IsTyped || t.On is null) continue;
            Search(t, t.On, true, newStart, hits);
            if (t.Off is not null) Search(t, t.Off, false, newStart, hits);
        }
    }

    /// <summary>Toutes les occurrences qui se terminent dans les octets neufs (une occurrence chevauchant l'ancien et le neuf compte une fois).</summary>
    private void Search(ConsoleTrigger trigger, ConsoleSignature s, bool isOn, int newStart, List<(int, ConsoleTrigger, bool)> hits)
    {
        int from = Math.Max(0, newStart - s.Length + 1);
        while (true)
        {
            int at = s.IndexIn(_window, from);
            if (at < 0) return;
            hits.Add((at, trigger, isOn));
            from = at + 1;
        }
    }
}

/// <summary>
/// Apprentissage par l'exemple : une periode d'inactivite donne le bruit de fond (trames identiques et familles de trames dont seule
/// la charge varie : mesureurs, battements), puis les trames nouvelles vues pendant le geste sont les candidates. Une bascule s'apprend
/// en deux etapes (ouverture puis fermeture) : les candidates de l'etape precedente deviennent du bruit pour la suivante.
/// </summary>
public sealed class LearnSession
{
    public static readonly TimeSpan DefaultBaselineDuration = TimeSpan.FromSeconds(2);
    /// <summary>Octets d'en-tete qui identifient une famille de trames (identifiant de commande dans un bloc CAN : longueur, 0, id x 4).</summary>
    public const int FamilyPrefixLength = 6;
    private readonly HashSet<string> _noise = new(StringComparer.Ordinal);
    private readonly Dictionary<string, HashSet<string>> _families = new(StringComparer.Ordinal);
    private readonly HashSet<string> _variableFamilies = new(StringComparer.Ordinal);
    private readonly List<ConsoleSignature> _candidates = new();
    private readonly HashSet<string> _candidateKeys = new(StringComparer.Ordinal);

    public LearnSession(ConsoleFraming framing = ConsoleFraming.Dhd, TimeSpan? baselineDuration = null)
    {
        Framing = framing;
        BaselineDuration = baselineDuration ?? DefaultBaselineDuration;
    }

    public ConsoleFraming Framing { get; }
    public TimeSpan BaselineDuration { get; }
    public LearnPhase Phase { get; private set; } = LearnPhase.Idle;
    public DateTime BaselineEndsUtc { get; private set; }
    public int BaselineFrames { get; private set; }
    public int GestureFrames { get; private set; }
    /// <summary>Trames distinctes retenues comme bruit (exactes) et familles a charge variable.</summary>
    public int NoiseCount => _noise.Count + _variableFamilies.Count;
    public int Step { get; private set; }
    /// <summary>Trames recues pendant l'etape qui vient d'etre close (message d'echec : « n trames recues, toutes deja connues »).</summary>
    public int LastStepFrames { get; private set; }
    public DateTime? FirstCandidateUtc { get; private set; }
    public IReadOnlyList<ConsoleSignature> Candidates => _candidates;

    /// <summary>
    /// Bruit connu avant meme la periode d'ecoute : les trames de la derniere minute qui se sont repetees au moins <paramref name="minRepeats"/>
    /// fois (battements) et les familles a charge variable nourries en continu (mesureurs : au moins trois charges distinctes et dix trames).
    /// Un geste isole fait juste avant, ou quelques touches de la meme famille, ne passent pas pour du bruit.
    /// </summary>
    public void SeedBaseline(IEnumerable<ConsoleFrame> recent, int minRepeats = 3)
    {
        var counts = new Dictionary<string, int>(StringComparer.Ordinal);
        var families = new Dictionary<string, (HashSet<string> Payloads, int Total)>(StringComparer.Ordinal);
        foreach (var f in recent)
        {
            string key = f.CompactHex;
            counts[key] = counts.GetValueOrDefault(key) + 1;
            string fam = Family(f.Bytes);
            if (!families.TryGetValue(fam, out var entry)) entry = (new HashSet<string>(StringComparer.Ordinal), 0);
            entry.Payloads.Add(key);
            families[fam] = (entry.Payloads, entry.Total + 1);
        }
        foreach (var (key, n) in counts) if (n >= Math.Max(1, minRepeats)) _noise.Add(key);
        foreach (var (fam, entry) in families) if (entry.Payloads.Count >= 3 && entry.Total >= 10) _variableFamilies.Add(fam);
    }

    public void Start(DateTime utc)
    {
        Phase = LearnPhase.Baseline;
        BaselineEndsUtc = utc + BaselineDuration;
        Step = 1;
    }

    /// <summary>Fin de la periode d'ecoute : les trames suivantes sont celles du geste.</summary>
    public void BeginGesture(DateTime utc)
    {
        Phase = LearnPhase.Gesture;
        FirstCandidateUtc = null;
        _ = utc;
    }

    /// <summary>Une trame recue ; vrai si elle est retenue comme candidate (phase du geste, trame nouvelle).</summary>
    public bool Feed(ConsoleFrame frame)
    {
        string key = frame.CompactHex;
        string fam = Family(frame.Bytes);
        switch (Phase)
        {
            case LearnPhase.Baseline:
                BaselineFrames++;
                _noise.Add(key);
                if (!_families.TryGetValue(fam, out var set)) _families[fam] = set = new HashSet<string>(StringComparer.Ordinal);
                set.Add(key);
                if (set.Count >= 2) _variableFamilies.Add(fam);
                return false;
            case LearnPhase.Gesture:
                GestureFrames++;
                if (IsNoise(frame.Bytes) || _candidateKeys.Contains(key)) return false;
                _candidateKeys.Add(key);
                _candidates.Add(new ConsoleSignature(frame.Bytes));
                FirstCandidateUtc ??= frame.Utc;
                return true;
            default:
                return false;
        }
    }

    /// <summary>Trame connue, famille a charge variable, ou — protocole decode — mesureurs et valeurs de fader, qui ne sont jamais un geste.</summary>
    public bool IsNoise(ReadOnlySpan<byte> bytes)
        => _noise.Contains(ConsoleHex.Compact(bytes)) || _variableFamilies.Contains(Family(bytes))
           || (Framing == ConsoleFraming.Dhd && ConsoleMessage.Parse(bytes) is ConsoleMeters or ConsoleFaderValue);

    /// <summary>
    /// Clot l'etape : retourne les candidates (ordre d'apparition) et les range dans le bruit pour l'etape suivante (l'etat « ouvert »
    /// repete par la console ne doit pas passer pour la fermeture).
    /// </summary>
    public IReadOnlyList<ConsoleSignature> NextStep()
    {
        var result = _candidates.ToList();
        foreach (var c in result) _noise.Add(c.CompactHex);
        _candidates.Clear();
        _candidateKeys.Clear();
        FirstCandidateUtc = null;
        LastStepFrames = GestureFrames;
        GestureFrames = 0;
        Step++;
        return result;
    }

    public void Finish() => Phase = LearnPhase.Finished;

    private static string Family(ReadOnlySpan<byte> bytes) => ConsoleHex.Compact(bytes.Length <= FamilyPrefixLength ? bytes : bytes.Slice(0, FamilyPrefixLength));
}

public enum LearnPhase { Idle = 0, Baseline = 1, Gesture = 2, Finished = 3 }

/// <summary>Octet qui porte le numero de voie, deduit de deux faders consecutifs.</summary>
public sealed record ChannelField(int ByteIndex, int Step, int BaseValue)
{
    /// <summary>Valeur de l'octet pour la voie <paramref name="channel"/> (1 = la premiere apprise) ; null hors de 0..255.</summary>
    public int? ValueFor(int channel)
    {
        int v = BaseValue + (channel - 1) * Step;
        return v is >= 0 and <= 255 ? v : null;
    }
}

/// <summary>Numerotation des faders : les trames des faders 1 et 2 ne doivent differer que par un octet ; l'ecart est le pas.</summary>
public static class ChannelInference
{
    public static ChannelField? Detect(ConsoleSignature first, ConsoleSignature second)
    {
        if (first.Length != second.Length) return null;
        int index = -1;
        for (int i = 0; i < first.Length; i++)
        {
            if (first.Mask[i] == 0 || second.Mask[i] == 0) continue;
            if (first.Bytes[i] == second.Bytes[i]) continue;
            if (index >= 0) return null; // deux octets differents : rien de sur
            index = i;
        }
        if (index < 0) return null;
        return new ChannelField(index, second.Bytes[index] - first.Bytes[index], first.Bytes[index]);
    }

    /// <summary>Signature proposee pour une voie ; null si l'octet sortirait de 0..255.</summary>
    public static ConsoleSignature? Propose(ConsoleSignature first, ChannelField field, int channel)
        => field.ValueFor(channel) is { } v ? first.WithByte(field.ByteIndex, (byte)v) : null;

    public static IReadOnlyList<(int Channel, ConsoleSignature Signature)> ProposeAll(ConsoleSignature first, ChannelField field, int fromChannel = 3, int toChannel = 16)
    {
        var list = new List<(int, ConsoleSignature)>();
        for (int c = fromChannel; c <= toChannel; c++)
        {
            var s = Propose(first, field, c);
            if (s is null) break;
            list.Add((c, s));
        }
        return list;
    }
}
