using Radio.Contracts;

namespace Radio.Automation.VoiceTracking;

/// <summary>Voix posee pendant un element, prete a etre rattachee a sa ligne hote, et ce que l'operateur doit savoir (jamais bloquant).</summary>
public sealed record VoiceOverlayPlanResult(VoiceOverlayDto Overlay, IReadOnlyList<string> Warnings);

/// <summary>Reglages de son d'une voix posee pendant un element : baisse de l'hote, temps de descente / remontee, gain de la voix.</summary>
public sealed record VoiceOverlaySound(
    double DuckDb = VoiceOverlayRules.DefaultDuckDb,
    int DuckDownMs = VoiceOverlayRules.DefaultDownMs,
    int DuckUpMs = VoiceOverlayRules.DefaultUpMs,
    double GainDb = 0);

/// <summary>
/// Construit la voix posee PENDANT un element (complement ADR-0014 du 2026-10-01) : rognage des silences de la prise (memes marges que le
/// voice track entre deux elements), decalage dans l'hote = position de l'hote au debut de la prise + rognage de tete, borne a la duree
/// d'antenne de l'hote ; ou a partir d'un fichier importe (pas de rognage). <see cref="Revise"/> recale le decalage (poignee et ±0,1 s
/// de la fenetre) ; <see cref="WithSound"/> change les reglages de son. Logique pure, sans E/S ; tout est borne, rien ne leve pour des
/// donnees incoherentes hormis un hote absent.
/// Regle du debordement : une voix plus longue que ce qui reste de l'hote continue seule apres son depart du suivant ; le suivant n'est
/// pas baisse (il n'a rien demande), un avertissement le dit.
/// </summary>
public static class VoiceOverlayPlanner
{
    public const int MaxTitleLength = VoiceTrackPlanner.MaxTitleLength;

    public static VoiceOverlayPlanResult Build(PlaylistEntry host, RecordingResult recording, int? hostPositionAtRecordStartMs, int fallbackOffsetMs, VoiceOverlaySound sound, VoiceTrackOptions options)
    {
        ArgumentNullException.ThrowIfNull(host);
        ArgumentNullException.ThrowIfNull(recording);
        ArgumentNullException.ThrowIfNull(sound);
        ArgumentNullException.ThrowIfNull(options);
        int duration = Math.Max(0, recording.DurationMs);
        var (cueIn, cueOut, warnings) = VoiceTrackPlanner.Trim(recording, options);
        // La voix devient audible cueIn ms apres le debut de la prise : a hostPos + cueIn dans le fichier de l'hote.
        int offset = hostPositionAtRecordStartMs is { } pos ? (int)Math.Clamp((long)pos + cueIn - host.CueInMs, int.MinValue, int.MaxValue) : fallbackOffsetMs;
        var overlay = new VoiceOverlayDto(null, recording.FilePath, TitleFor(host), duration, cueIn, cueOut, offset);
        overlay = WithSound(overlay, sound);
        return Place(overlay, host, warnings);
    }

    /// <summary>Voix importee depuis un fichier (deja montee) : tout le fichier joue, decalage donne par l'operateur.</summary>
    public static VoiceOverlayPlanResult FromFile(PlaylistEntry host, string filePath, int durationMs, int offsetMs, VoiceOverlaySound sound, string? title = null)
    {
        ArgumentNullException.ThrowIfNull(host);
        ArgumentException.ThrowIfNullOrWhiteSpace(filePath);
        int duration = Math.Max(0, durationMs);
        var overlay = WithSound(new VoiceOverlayDto(null, filePath, string.IsNullOrWhiteSpace(title) ? TitleFor(host) : Truncate(title.Trim(), MaxTitleLength), duration, 0, duration, offsetMs), sound);
        var warnings = new List<string>();
        if (duration <= 0) warnings.Add("Le fichier importé est vide ou illisible : vérifiez-le.");
        return Place(overlay, host, warnings);
    }

    /// <summary>Recale le decalage de la voix dans l'hote (ms depuis son cue-in), borne ; avertissements de placement recalcules, les autres gardes.</summary>
    public static VoiceOverlayPlanResult Revise(VoiceOverlayPlanResult plan, PlaylistEntry host, int offsetMs)
    {
        ArgumentNullException.ThrowIfNull(plan);
        ArgumentNullException.ThrowIfNull(host);
        var stale = PlacementWarnings(plan.Overlay, host);
        var kept = plan.Warnings.Where(w => !stale.Remove(w)).ToList();
        return Place(plan.Overlay with { OffsetMs = offsetMs }, host, kept);
    }

    /// <summary>Change les reglages de son (bornes appliquees) ; le placement ne bouge pas.</summary>
    public static VoiceOverlayDto WithSound(VoiceOverlayDto overlay, VoiceOverlaySound sound)
    {
        ArgumentNullException.ThrowIfNull(overlay);
        ArgumentNullException.ThrowIfNull(sound);
        return VoiceOverlayRules.Normalize(overlay with { DuckDb = sound.DuckDb, DuckDownMs = sound.DuckDownMs, DuckUpMs = sound.DuckUpMs, GainDb = sound.GainDb });
    }

    /// <summary>Bornes du decalage (ms depuis le cue-in de l'hote) : du debut de l'hote au depart du suivant.</summary>
    public static (int Min, int Max) OffsetRange(PlaylistEntry host)
    {
        ArgumentNullException.ThrowIfNull(host);
        return (0, Math.Max(0, host.NextStartMs - host.CueInMs));
    }

    /// <summary>De combien la voix deborde apres le depart du suivant (ms, 0 si elle tient dans l'hote).</summary>
    public static int OverflowMs(VoiceOverlayDto overlay, PlaylistEntry host)
        => Math.Max(0, overlay.OffsetMs + overlay.VoiceMs - OffsetRange(host).Max);

    private static VoiceOverlayPlanResult Place(VoiceOverlayDto overlay, PlaylistEntry host, List<string> warnings)
    {
        var (min, max) = OffsetRange(host);
        var placed = VoiceOverlayRules.Normalize(overlay with { OffsetMs = Math.Clamp(overlay.OffsetMs, min, max) });
        warnings.AddRange(PlacementWarnings(placed, host));
        return new VoiceOverlayPlanResult(placed, warnings);
    }

    private static List<string> PlacementWarnings(VoiceOverlayDto overlay, PlaylistEntry host)
    {
        var warnings = new List<string>();
        int overflow = OverflowMs(overlay, host);
        if (overflow > 0)
            warnings.Add($"La voix dépasse la fin de « {host.Title} » de {FormatSeconds(overflow)} : elle continue seule sur le suivant, qui n'est pas baissé.");
        return warnings;
    }

    private static string TitleFor(PlaylistEntry host) => Truncate($"VT : pendant {host.Title}", MaxTitleLength);

    // Ne coupe jamais une paire de substitution (emoji dans un titre).
    private static string Truncate(string s, int max)
    {
        if (s.Length <= max) return s;
        if (max > 0 && char.IsHighSurrogate(s[max - 1])) max--;
        return s[..max];
    }

    private static string FormatSeconds(int ms) => (ms / 1000.0).ToString("0.0", System.Globalization.CultureInfo.GetCultureInfo("fr-FR")) + " s";
}
