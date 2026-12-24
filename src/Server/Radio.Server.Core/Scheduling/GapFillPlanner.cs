using Radio.Server.Data;

namespace Radio.Server.Core.Scheduling;

/// <summary>
/// Rotation d'une station autour d'un instant (<see cref="SchedulingService.LoadRotationAsync"/>) : catalogue, historique des passages
/// (as-run, log planifie, playlist en attente), regles de la station et des categories, fuseau, horloge et sequence de l'heure.
/// </summary>
public sealed record RotationSnapshot(
    MediaCatalog Catalog,
    SeparationIndex History,
    RotationRules Rules,
    IReadOnlyDictionary<int, CategoryRule> CategoryRules,
    TimeZoneInfo TimeZone,
    Clock? HourClock,
    MusicTemplate? HourTemplate,
    IReadOnlyDictionary<int, MusicTemplate> Templates);

/// <summary>Une source de remplissage : ses candidats, deja filtres (type, categories, duree, lignes en attente), et son nom au journal.</summary>
public sealed class FillSource
{
    private MediaCatalog? _all;

    public FillSource(string label, IReadOnlyList<Candidate> candidates)
    {
        Label = label;
        Candidates = candidates;
    }

    /// <summary>« catégorie COMBLAGES », « musique de l'heure : NOUVEAUTES / ROTATION », « toute la musique ».</summary>
    public string Label { get; }
    public IReadOnlyList<Candidate> Candidates { get; }
    public bool IsEmpty => Candidates.Count == 0;

    /// <summary>Catalogue de toute la source (ordre du moins recemment diffuse), construit une fois.</summary>
    internal MediaCatalog All => _all ??= new MediaCatalog(Candidates);

    /// <summary>Catalogue des seuls candidats d'au moins <paramref name="minMs"/> de temps d'antenne (ceux qui couvrent le reste du trou).</summary>
    internal MediaCatalog Covering(int minMs) => new(Candidates.Where(c => c.AirLengthMs >= minMs));

    public override string ToString() => $"{Label} ({Candidates.Count})";
}

/// <summary>Un element retenu : le candidat, le nom de sa source, le palier d'assouplissement et les regles enfreintes (null = aucune).</summary>
public sealed record FillPick(Candidate Item, string Source, int RelaxLevel, string? Violations);

/// <summary>Suite retenue : les elements dans l'ordre, leur temps d'antenne total, et si le trou demande est couvert.</summary>
public sealed record FillPlan(IReadOnlyList<FillPick> Items, TimeSpan Total, bool Covers)
{
    /// <summary>Les sources effectivement utilisees, dans l'ordre : « catégorie COMBLAGES + toute la musique ».</summary>
    public string SourceLabel => string.Join(" + ", Items.Select(i => i.Source).Distinct());
}

/// <summary>
/// Choix des bouche-trous avant une heure fixe et des elements de secours apres un silence (complements ADR-0011 et ADR-0015 du
/// 2026-09-29). Pur : aucune base. Le tirage est celui de la programmation (<see cref="RotationSelector"/> : separations piste / titre /
/// artiste / album, penalites, paliers d'assouplissement), applique a des sources deja filtrees par l'appelant. Pour un trou : a chaque
/// pas, dans l'ordre des sources, le plus court qui couvre le reste (tirage « au plus pres » de la duree restante parmi les moins
/// penalises), sinon un element de la source (enchainement), jusqu'a couvrir le trou ; le reste de moins de 60 s passe d'abord par les
/// sources courtes (comblages). Le dernier palier (toutes les regles ignorees) n'est accepte que sur la derniere source (mieux qu'un silence).
/// </summary>
public sealed class GapFillPlanner
{
    /// <summary>Un trou (ou un reste de trou) plus court passe d'abord par les categories de comblage courtes.</summary>
    public static readonly TimeSpan ShortGapLimit = TimeSpan.FromSeconds(60);

    /// <summary>Jamais plus d'elements dans une suite (un trou d'une heure de titres de 2 min en demande 30).</summary>
    public const int MaxItems = 40;

    private readonly SeparationIndex _history;
    private readonly RotationRules _rules;
    private readonly IReadOnlyDictionary<int, CategoryRule> _categoryRules;
    private readonly TimeZoneInfo _tz;
    private readonly Random _rng;

    public GapFillPlanner(SeparationIndex history, RotationRules rules, IReadOnlyDictionary<int, CategoryRule>? categoryRules = null, TimeZoneInfo? timeZone = null, Random? rng = null)
    {
        _history = history;
        _rules = rules;
        _categoryRules = categoryRules ?? new Dictionary<int, CategoryRule>();
        _tz = timeZone ?? TimeZoneInfo.Utc;
        _rng = rng ?? Random.Shared;
    }

    /// <summary>
    /// Suite qui couvre <paramref name="gap"/> a partir de <paramref name="startUtc"/>. Sources courtes pour un reste de moins de 60 s,
    /// puis sources longues dans l'ordre. S'arrete quand le reste passe sous <paramref name="minimum"/> (3 s par defaut : le moteur
    /// accepte ce silence) ou quand plus rien n'est tirable (suite partielle : le moteur redemandera). Chaque element retenu est inscrit
    /// dans l'historique : la suite respecte ses propres separations.
    /// </summary>
    public FillPlan PlanGap(TimeSpan gap, DateTime startUtc, IReadOnlyList<FillSource> shortSources, IReadOnlyList<FillSource> longSources, Candidate? previous = null, TimeSpan? minimum = null)
    {
        var min = minimum ?? TimeSpan.FromSeconds(3);
        var items = new List<FillPick>();
        var remaining = gap;
        var at = startUtc;
        var prev = previous;
        var shortThenLong = shortSources.Concat(longSources).Where(s => !s.IsEmpty).ToList();
        var longOnly = longSources.Where(s => !s.IsEmpty).ToList();
        while (remaining >= min && items.Count < MaxItems)
        {
            var sources = remaining < ShortGapLimit ? shortThenLong : longOnly;
            var pick = PickCovering(sources, remaining, at, prev);
            if (pick is null) break;
            items.Add(pick);
            _history.Record(pick.Item, at);
            var length = TimeSpan.FromMilliseconds(pick.Item.AirLengthMs);
            remaining -= length;
            at += length;
            prev = pick.Item;
        }
        return new FillPlan(items, TimeSpan.FromMilliseconds(items.Sum(i => (long)i.Item.AirLengthMs)), remaining < min);
    }

    /// <summary>
    /// Elements de secours apres un silence : <paramref name="count"/> tirages dans l'ordre des sources (la premiere qui donne un element
    /// dans les regles), enchaines a partir de <paramref name="startUtc"/>. Moins d'elements si les sources s'epuisent.
    /// </summary>
    public FillPlan PlanEmergency(int count, DateTime startUtc, IReadOnlyList<FillSource> sources, Candidate? previous = null)
    {
        var items = new List<FillPick>();
        var at = startUtc;
        var prev = previous;
        var usable = sources.Where(s => !s.IsEmpty).ToList();
        while (items.Count < Math.Min(count, MaxItems))
        {
            FillPick? pick = null;
            for (int i = 0; i < usable.Count && pick is null; i++) pick = Pick(usable[i], usable[i].All, null, at, prev, lastResort: i == usable.Count - 1);
            if (pick is null) break;
            items.Add(pick);
            _history.Record(pick.Item, at);
            at += TimeSpan.FromMilliseconds(pick.Item.AirLengthMs);
            prev = pick.Item;
        }
        return new FillPlan(items, TimeSpan.FromMilliseconds(items.Sum(i => (long)i.Item.AirLengthMs)), items.Count >= count);
    }

    /// <summary>Premiere source (dans l'ordre) qui donne un element : le plus court qui couvre le reste, sinon un element a enchainer.</summary>
    private FillPick? PickCovering(IReadOnlyList<FillSource> sources, TimeSpan remaining, DateTime at, Candidate? prev)
    {
        int remainingMs = (int)Math.Min(int.MaxValue, Math.Ceiling(remaining.TotalMilliseconds));
        for (int i = 0; i < sources.Count; i++)
        {
            var s = sources[i];
            bool last = i == sources.Count - 1;
            // Au plus juste : parmi ceux qui couvrent le reste, le tirage prend le plus proche de la duree restante (coupe minimale au top).
            if (Pick(s, s.Covering(remainingMs), remainingMs, at, prev, last) is { } covering) return covering;
            // Rien ne couvre (ou rien dans les regles) : un element de la source, le reste sera comble au pas suivant.
            if (Pick(s, s.All, null, at, prev, last) is { } chained) return chained;
        }
        return null;
    }

    private FillPick? Pick(FillSource source, MediaCatalog catalog, int? preferMs, DateTime at, Candidate? prev, bool lastResort)
    {
        if (catalog.Count == 0) return null;
        var selector = new RotationSelector(catalog, _history, _rules, _categoryRules, _rng);
        var local = HourTiming.ToLocal(at, _tz);
        var o = selector.Pick(new PickRequest(new PickSource(), at, local, null, prev, null, null, preferMs, prev));
        if (!o.Success) return null;
        // Toutes les regles ignorees (meme fichier tout juste passe...) : seulement sur la derniere source, plutot qu'un silence.
        if (o.RelaxLevel >= RotationSelector.MaxRelaxLevel && !lastResort) return null;
        return new FillPick(o.Item!, source.Label, o.RelaxLevel, o.Violations);
    }
}
