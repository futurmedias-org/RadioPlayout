namespace Radio.Contracts;

/// <summary>Retrait groupe de lignes du log (POST S/log/entries/remove) : les lignes choisies, de une ou plusieurs heures.</summary>
public sealed record LogEntriesRemovalRequest(IReadOnlyList<long> EntryIds);

/// <summary>
/// Une ligne demandee : retiree, ou gardee avec sa raison (<paramref name="Reason"/>, phrase de <see cref="LogBulkRemoval"/> ou refus du serveur pour
/// son heure). <paramref name="HourStartUtc"/> : heure de la ligne (null pour une ligne inconnue du serveur : deja retiree, heure regeneree).
/// </summary>
public sealed record LogEntryRemovalLineDto(long EntryId, DateTime? HourStartUtc, string Artist, string Title, string? Reason = null);

/// <summary>
/// Resultat du retrait groupe : les heures modifiees, a jour (une seule ecriture par heure touchee), les lignes retirees et les lignes gardees avec
/// leur raison. Rien d'autre n'a change : une heure dont aucune ligne ne pouvait partir n'est pas ecrite (ni version, ni audit d'heure).
/// </summary>
public sealed record LogEntriesRemovalDto(IReadOnlyList<LogHourDto> Hours, IReadOnlyList<LogEntryRemovalLineDto> Removed, IReadOnlyList<LogEntryRemovalLineDto> Kept);

/// <summary>
/// Regles et phrases du retrait groupe de lignes du log (complement ADR-0011 du 2026-11-17), communes au serveur, au poste et a sa
/// demonstration. Chaque ligne est jugee seule : une ligne protegee reste, les autres partent. Les memes regles servent a la confirmation du poste
/// (ce qu'il sait) et au serveur (qui tranche, avec son heure).
/// </summary>
public static class LogBulkRemoval
{
    /// <summary>Premier contrat mineur qui connait POST S/log/entries/remove : en dessous, le poste grise le retrait de plusieurs lignes.</summary>
    public const int FirstContractMinor = 32;

    /// <summary>Taille maximale d'une demande (une journee entiere de lignes tient largement).</summary>
    public const int MaxLines = 2000;

    public const string TooOld = "ce serveur est trop ancien pour retirer plusieurs lignes d'un coup (contrat 1.32 requis) : retirez-les une à une, ou mettez-le à jour.";

    // Raisons d'une ligne gardee.
    public const string KeptLoaded = "heure déjà chargée dans la playlist d'antenne";
    public const string KeptScreen = "ligne d'un écran pub (elle se retire avec l'écran ou dans sa liste)";
    public const string KeptVoice = "voix enregistrée (elle se retire seule)";
    public const string KeptPast = "déjà passée";
    public const string KeptUnknown = "introuvable (déjà retirée, ou heure régénérée)";
    public const string KeptServerError = "erreur du serveur pendant l'écriture (réessayez)";
    public const string KeptUncertain = "erreur du serveur, état incertain (relisez l'heure avant de réessayer)";

    /// <summary>
    /// La ligne porte une voix enregistree : voice track (emplacement rempli compris) ou voix posee pendant la ligne. Un emplacement encore vide
    /// (« à enregistrer ») n'en porte pas : il part avec les autres.
    /// </summary>
    public static bool HasRecordedVoice(ItemKind kind, bool isEmptyVoiceSlot, bool hasOverlay)
        => hasOverlay || (kind == ItemKind.Voicetrack && !isEmptyVoiceSlot);

    /// <summary>
    /// Pourquoi la ligne ne part pas, null si elle peut partir. Dans l'ordre : heure chargee, ligne d'un ecran pub integre, ligne deja passee ou
    /// commencee (depart prevu a <paramref name="scheduledAtUtc"/> au plus tard a <paramref name="nowUtc"/>), voix enregistree.
    /// </summary>
    public static string? Refusal(bool hourLoaded, bool inScreen, bool recordedVoice, DateTime scheduledAtUtc, DateTime nowUtc)
    {
        if (hourLoaded) return KeptLoaded;
        if (inScreen) return KeptScreen;
        if (scheduledAtUtc <= nowUtc) return KeptPast;
        if (recordedVoice) return KeptVoice;
        return null;
    }

    /// <summary><see cref="Refusal(bool, bool, bool, DateTime, DateTime)"/> d'une ligne lue par le poste (<paramref name="hourState"/> 1 = chargee).</summary>
    public static string? Refusal(LogEntryDto line, int hourState, DateTime nowUtc)
        => Refusal(hourState == 1, line.ScreenListId is not null, HasRecordedVoice(line.Kind, line.IsEmptyVoiceSlot, line.Overlay is not null), line.ScheduledAtUtc, nowUtc);

    /// <summary>« 14:00 », « 14:00 et 15:00 », « 14:00, 15:00 et 16:00 ».</summary>
    public static string Hours(IReadOnlyList<string> hourLabels)
        => hourLabels.Count <= 1 ? hourLabels.FirstOrDefault() ?? "" : string.Join(", ", hourLabels.Take(hourLabels.Count - 1)) + " et " + hourLabels[^1];

    /// <summary>« Retirer 5 lignes de l'heure 14:00 ? », « Retirer 7 lignes des heures 14:00 et 15:00 ? ».</summary>
    public static string Question(int count, IReadOnlyList<string> hourLabels)
    {
        string lines = count == 1 ? "1 ligne" : $"{count} lignes";
        return hourLabels.Count <= 1 ? $"Retirer {lines} de l'heure {Hours(hourLabels)} ?" : $"Retirer {lines} des heures {Hours(hourLabels)} ?";
    }

    /// <summary>Lignes nommees dans une confirmation, au plus, par heure et pour les lignes gardees.</summary>
    public const int Shown = 4;

    /// <summary>« « A », « B », « C », « D » et 2 autres ».</summary>
    public static string Names(IReadOnlyList<string> labels)
    {
        var shown = labels.Take(Shown).Select(l => $"« {l} »").ToList();
        int more = labels.Count - shown.Count;
        return string.Join(", ", shown) + (more switch { 0 => "", 1 => " et 1 autre", _ => $" et {more} autres" });
    }

    /// <summary>
    /// Le detail de la confirmation : ce qui part, heure par heure (<paramref name="removed"/> : libelle de l'heure, libelles des lignes), ce qui
    /// reste et pourquoi (<paramref name="kept"/> : libelle de l'heure, libelle de la ligne, raison).
    /// </summary>
    public static string Detail(IReadOnlyList<(string Hour, IReadOnlyList<string> Lines)> removed, IReadOnlyList<(string Hour, string Line, string Reason)> kept)
    {
        var parts = new List<string>();
        int count = removed.Sum(r => r.Lines.Count);
        string hours = removed.Count(r => r.Lines.Count > 0) > 1 ? ", une écriture par heure" : "";
        parts.Add((count == 1 ? "La ligne quitte le log." : $"Elles quittent le log{hours}.")
            + " Dans l'heure, les lignes qui suivent partent plus tôt, jusqu'à la prochaine heure fixe ; une heure fixe portée par une ligne retirée passe à la ligne suivante.");
        parts.Add(string.Join(" ; ", removed.Select(r => $"{r.Hour} : {Names(r.Lines)}")) + ".");
        if (kept.Count > 0) parts.Add(KeptSentence(kept));
        return string.Join(" ", parts);
    }

    /// <summary>
    /// « 3 lignes ne seront pas retirées. Ligne d'un écran pub (elle se retire avec l'écran ou dans sa liste) : « E » (14:00), « F » (14:00). Déjà
    /// passée : « G » (13:00). » : regroupees par raison, dans l'ordre de leur premiere ligne, chaque ligne avec son heure.
    /// </summary>
    public static string KeptSentence(IReadOnlyList<(string Hour, string Line, string Reason)> kept, bool done = false)
    {
        string verb = done ? (kept.Count == 1 ? "n'a pas été retirée" : "n'ont pas été retirées") : (kept.Count == 1 ? "ne sera pas retirée" : "ne seront pas retirées");
        var parts = new List<string> { $"{(kept.Count == 1 ? "1 ligne" : $"{kept.Count} lignes")} {verb}." };
        foreach (var group in kept.GroupBy(k => k.Reason))
        {
            var named = group.Take(Shown).Select(k => $"« {k.Line} »" + (k.Hour.Length > 0 ? $" ({k.Hour})" : "")).ToList();
            int more = group.Count() - named.Count;
            string reason = group.Key.Length == 0 ? group.Key : char.ToUpperInvariant(group.Key[0]) + group.Key[1..];
            parts.Add($"{reason} : {string.Join(", ", named)}{(more switch { 0 => "", 1 => " et 1 autre", _ => $" et {more} autres" })}.");
        }
        return string.Join(" ", parts);
    }
}
