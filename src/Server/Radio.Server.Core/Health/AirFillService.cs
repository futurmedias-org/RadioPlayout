using Microsoft.EntityFrameworkCore;
using Microsoft.Extensions.Logging;
using Microsoft.Extensions.Logging.Abstractions;
using Radio.Automation;
using Radio.Contracts;
using Radio.Server.Core.Scheduling;
using Radio.Server.Data;

namespace Radio.Server.Core.Health;

public sealed record AirFillOptions(
    /// <summary>--emergency-category du lancement : l'emporte sur le reglage « emergencyCategory:&lt;STATION&gt; ».</summary>
    int? EmergencyCategoryId = null,
    /// <summary>Temps d'antenne maximal d'un bouche-trou ou d'un element de secours (7 min par defaut) : jamais une emission longue.</summary>
    TimeSpan? MaxItemLength = null,
    /// <summary>Graine du tirage (tests) ; null = aleatoire.</summary>
    int? Seed = null,
    /// <summary>Horloge de la reprise de secours (tests) ; null = DateTime.UtcNow.</summary>
    Func<DateTime>? UtcNow = null)
{
    public TimeSpan MaxItem => MaxItemLength ?? TimeSpan.FromMinutes(7);
}

/// <summary>
/// Reglages serveur des bouche-trous et du secours d'une station, tels qu'en base (codes de categorie) : lus a chaque demande, donc
/// modifiables a chaud (<c>radio-server station set</c>). Codes vides = valeur par defaut (courts : aucun ; longs : musique de l'heure).
/// </summary>
public sealed record AirFillSettings(IReadOnlyList<string> ShortCodes, IReadOnlyList<string> LongCodes, string? EmergencyCode)
{
    public static IReadOnlyList<string> ParseCodes(string? value)
        => (value ?? "").Split(new[] { ',', ';' }, StringSplitOptions.RemoveEmptyEntries | StringSplitOptions.TrimEntries)
            .Distinct(StringComparer.OrdinalIgnoreCase).ToList();

    public static async Task<AirFillSettings> ReadAsync(ServerSettingsStore store, string stationCode, CancellationToken ct = default)
    {
        string shortKey = ServerSettingsStore.FillerShortKey(stationCode), longKey = ServerSettingsStore.FillerLongKey(stationCode), emergencyKey = ServerSettingsStore.EmergencyCategoryKey(stationCode);
        var values = await store.GetManyAsync(new[] { shortKey, longKey, emergencyKey }, ct);
        string? emergency = values.GetValueOrDefault(emergencyKey)?.Trim();
        return new AirFillSettings(ParseCodes(values.GetValueOrDefault(shortKey)), ParseCodes(values.GetValueOrDefault(longKey)), string.IsNullOrEmpty(emergency) ? null : emergency);
    }

    /// <summary>
    /// Categorie hors antenne par convention mAirList : nom ou code qui commence par « &gt; » (corbeille, archives) ou par « Z » suivi
    /// d'un separateur ou d'un second Z (« Z_HORS_DIFFUSION_COMBLAGE », « Z ARCHIVES », « ZZ… ») ; « Zouk » reste diffusable.
    /// Une telle categorie n'est jamais tiree par defaut, seulement si elle est configuree explicitement.
    /// </summary>
    public static bool IsOffAirName(string? s)
    {
        if (string.IsNullOrWhiteSpace(s)) return false;
        var t = s.TrimStart();
        if (t[0] == '>') return true;
        if (t[0] is not ('Z' or 'z')) return false;
        if (t.Length == 1) return true;
        char n = t[1];
        return !char.IsLetter(n) || n is 'Z' or 'z';
    }

    public static bool IsOffAir(Category c) => IsOffAirName(c.Name) || IsOffAirName(c.Code);

    /// <summary>Reglages des bouche-trous et du secours d'une station, en clair (station set / show, demarrage de run).</summary>
    public static async Task<List<string>> DescribeAsync(Func<RadioDbContext> db, Station st, string? cliEmergency, CancellationToken ct = default)
    {
        var s = await ReadAsync(new ServerSettingsStore(db), st.Code, ct);
        List<Category> cats;
        using (var ctx = db()) cats = await ctx.Categories.AsNoTracking().Where(c => c.StationId == st.Id).ToListAsync(ct);
        string Show(IEnumerable<string> codes) => string.Join(", ", codes.Select(code =>
            cats.FirstOrDefault(c => c.Code.Equals(code, StringComparison.OrdinalIgnoreCase)) is { } c ? $"{c.Code} « {c.Name} »" : $"{code} (INCONNUE : ignoree)"));
        string emergency = cliEmergency is not null ? Show(new[] { cliEmergency }) + " (--emergency-category : l'emporte sur le reglage)"
            : s.EmergencyCode is null ? "aucune categorie (defaut : longs, puis toute la musique)" : Show(new[] { s.EmergencyCode });
        return new List<string>
        {
            $"courts (trou < 60 s) : {(s.ShortCodes.Count == 0 ? "aucun (defaut)" : Show(s.ShortCodes))}  [{ServerSettingsStore.FillerShortKey(st.Code)}]",
            $"longs                : {(s.LongCodes.Count == 0 ? "musique de l'heure (defaut)" : Show(s.LongCodes))}  [{ServerSettingsStore.FillerLongKey(st.Code)}]",
            $"secours              : {emergency}  [{ServerSettingsStore.EmergencyCategoryKey(st.Code)}]",
            "regles               : musique seulement (sauf courts configures), 7 min au plus, rotation de la station, jamais « > » ni « Z_ » sauf configure",
        };
    }
}

/// <summary>
/// Source des bouche-trous avant une heure fixe et de la reprise de secours apres un silence (complements ADR-0011 et ADR-0015 du
/// 2026-09-29). A chaque demande : reglages a chaud, rotation de la station (catalogue, historique, regles : ceux de la generation),
/// playlist en memoire (lignes en attente exclues, passages inscrits), puis <see cref="GapFillPlanner"/> sur des sources filtrees :
///  - courts (reste de moins de 60 s) : « filler.shortCategories » (defaut : aucune ; aucune nature « comblage » n'existe, Category.Kind 4
///    est la pub), tout element non virtuel de ces categories ;
///  - longs : « filler.longCategories », sinon la musique de l'heure (categories musicales des lignes Music du log de l'heure, sinon des
///    creneaux de son horloge et de sa sequence) ; puis la categorie de secours ; puis toute la musique ;
///  - secours : categorie de secours (--emergency-category, sinon « emergencyCategory »), puis les longs, puis toute la musique.
/// Hors categorie courte configuree, uniquement des elements Music ; jamais un element de plus de 7 min (emission), jamais une categorie
/// « &gt; » ou « Z_ » sauf configuree explicitement ; la corbeille, les doublons et les fichiers manquants ne sont pas dans le catalogue.
/// </summary>
public sealed class AirFillService
{
    private readonly int _stationId;
    private readonly string _stationCode;
    private readonly Playlist _playlist;
    private readonly Func<RadioDbContext> _db;
    private readonly AirFillOptions _opt;
    private readonly ILogger _log;
    private readonly Random _rng;
    private readonly SemaphoreSlim _gate = new(1, 1);
    private readonly HashSet<string> _warned = new(StringComparer.OrdinalIgnoreCase);
    private (string Sources, DateTime AtUtc)? _emptyNotice;

    public AirFillService(int stationId, string stationCode, Playlist playlist, Func<RadioDbContext> db, AirFillOptions? options = null, ILogger? log = null)
    {
        _stationId = stationId;
        _stationCode = stationCode;
        _playlist = playlist;
        _db = db;
        _opt = options ?? new AirFillOptions();
        _log = log ?? NullLogger.Instance;
        _rng = _opt.Seed is { } seed ? new Random(seed) : new Random();
    }

    /// <summary>A brancher sur <see cref="AutomationEngine.GapFiller"/> : la suite qui couvre le trou, ou null si rien n'est tirable.</summary>
    public async Task<GapFill?> PickGapFillerAsync(GapFillRequest request, CancellationToken ct)
    {
        await _gate.WaitAsync(ct);
        try
        {
            var p = await PrepareAsync(request.GapStartUtc, request.HardTimeUtc, ct);
            var planner = new GapFillPlanner(p.Rotation.History, p.Rotation.Rules, p.Rotation.CategoryRules, p.Rotation.TimeZone, _rng);
            var shortSources = p.Short is null ? Array.Empty<FillSource>() : new[] { p.Short };
            var plan = planner.PlanGap(request.Gap, request.GapStartUtc, shortSources, Ordered(p.Long, p.Emergency, p.AllMusic), p.Previous);
            if (plan.Items.Count == 0)
            {
                _log.LogWarning("Bouche-trou : rien de tirable pour un trou de {Gap} ({Sources})", request.Gap, Describe(p));
                return null;
            }
            var entries = await ToEntriesAsync(plan, null, ct);
            if (!plan.Covers) _log.LogInformation("Bouche-trou partiel : {Total} pour un trou de {Gap} ({Source}) ; le moteur en redemandera", plan.Total, request.Gap, plan.SourceLabel);
            LogRelaxed(plan, "Bouche-trou");
            return entries.Count == 0 ? null : new GapFill(entries, plan.SourceLabel);
        }
        finally { _gate.Release(); }
    }

    /// <summary>Reprise de secours (playlist vide pendant un silence) : <paramref name="count"/> elements en fin de playlist. Retourne le nombre insere.</summary>
    public async Task<int> EmergencyFillAsync(int count, CancellationToken ct)
    {
        await _gate.WaitAsync(ct);
        try
        {
            var now = _opt.UtcNow?.Invoke() ?? DateTime.UtcNow;
            var p = await PrepareAsync(now, null, ct);
            var planner = new GapFillPlanner(p.Rotation.History, p.Rotation.Rules, p.Rotation.CategoryRules, p.Rotation.TimeZone, _rng);
            var plan = planner.PlanEmergency(count, now, Ordered(p.Emergency, p.Long, p.AllMusic), p.Previous);
            if (plan.Items.Count == 0)
            {
                // Une station sans musique reessaie sans fin : une ligne a chaque changement des sources, sinon une par heure.
                string sources = Describe(p);
                bool repeated = _emptyNotice is { } last && last.Sources == sources && now - last.AtUtc < TimeSpan.FromHours(1);
                if (!repeated)
                {
                    _emptyNotice = (sources, now);
                    _log.LogWarning("Secours : rien de tirable ({Sources})", sources);
                }
                return 0;
            }
            _emptyNotice = null;
            var entries = await ToEntriesAsync(plan, "secours : " + plan.SourceLabel, ct);
            _playlist.AppendRange(entries);
            _log.LogInformation("Secours : {N} titre(s) de {Source} ({Titles})", entries.Count, plan.SourceLabel, string.Join(", ", entries.Take(5).Select(e => $"« {e.Artist} - {e.Title} »")));
            LogRelaxed(plan, "Secours");
            return entries.Count;
        }
        finally { _gate.Release(); }
    }

    // ------------------------------------------------------------------ preparation

    private sealed record Prepared(RotationSnapshot Rotation, FillSource? Short, FillSource? Long, FillSource? Emergency, FillSource AllMusic, Candidate? Previous);

    private async Task<Prepared> PrepareAsync(DateTime atUtc, DateTime? hardUtc, CancellationToken ct)
    {
        var settings = await AirFillSettings.ReadAsync(new ServerSettingsStore(_db), _stationCode, ct);
        List<Category> categories;
        using (var db = _db()) categories = await db.Categories.AsNoTracking().Where(c => c.StationId == _stationId).ToListAsync(ct);
        var tree = new CategoryTree(categories);
        var rotation = await new SchedulingService(_db).LoadRotationAsync(_stationId, atUtc, ct);

        // Playlist en memoire (plus fraiche que la base) : lignes en attente exclues, passages inscrits dans l'historique, element precedent.
        var pending = new HashSet<long>();
        long? previousId = null;
        bool beforeHard = true;
        foreach (var e in _playlist.Snapshot())
        {
            if (hardUtc is { } h && e.IsPending && e.Timing == EntryTiming.Hard && e.HardStartUtc == h) beforeHard = false;
            if (e.MediaItemId is not { } id) continue;
            var c = rotation.Catalog.ById(id);
            if (e.IsPending)
            {
                pending.Add(id);
                if (c is not null) rotation.History.Record(c, e.ScheduledAtUtc ?? atUtc);
            }
            else if (e.StartedAtUtc is { } started && c is not null) rotation.History.Record(c, started);
            if (beforeHard && e.Status is not (EntryStatus.Skipped or EntryStatus.Error)) previousId = id;
        }

        var all = rotation.Catalog.Matching(new PickSource()).Where(c => !pending.Contains(c.Id) && c.AirLengthMs > 0 && c.AirLengthMs <= _opt.MaxItem.TotalMilliseconds).ToList();
        static bool Music(Candidate c) => c.Kind == ItemKind.Music;
        static bool Playable(Candidate c) => c.Kind is not (ItemKind.Stream or ItemKind.Command or ItemKind.Hook) && !PlaylistEntry.IsUrlPath(c.FilePath);

        FillSource? Build(string label, IReadOnlyCollection<int> roots, bool explicitly, Func<Candidate, bool> kind)
        {
            if (roots.Count == 0) return null;
            var set = tree.Descendants(roots);
            var explicitSet = explicitly ? roots.ToHashSet() : new HashSet<int>();
            return new FillSource(label, all.Where(c => kind(c) && InSource(c, set, explicitSet, tree)).ToList());
        }

        var shortIds = Resolve(settings.ShortCodes, tree, "filler.shortCategories");
        var shortSource = Build(Label("catégorie", shortIds, tree), shortIds, true, Playable);

        FillSource? longSource;
        var longIds = Resolve(settings.LongCodes, tree, "filler.longCategories");
        if (longIds.Count > 0) longSource = Build(Label("catégorie", longIds, tree), longIds, true, Music);
        else
        {
            var hourIds = await HourMusicCategoriesAsync(rotation, GridResolver.FloorHour(atUtc), tree, ct);
            longSource = Build("musique de l'heure : " + Names(hourIds, tree), hourIds, false, Music);
        }

        int? emergencyId = _opt.EmergencyCategoryId is { } cli && tree.Contains(cli) ? cli
            : settings.EmergencyCode is { } code ? Resolve(new[] { code }, tree, "emergencyCategory").Cast<int?>().FirstOrDefault() : null;
        var emergencySource = emergencyId is { } eid ? Build(Label("catégorie de secours", new[] { eid }, tree), new[] { eid }, true, Music) : null;

        var allMusic = new FillSource("toute la musique", all.Where(c => Music(c) && (c.CategoryId is not { } cid || !tree.IsOffAir(cid, new HashSet<int>()))).ToList());
        var previous = previousId is { } pid ? rotation.Catalog.ById(pid) : null;
        return new Prepared(rotation, shortSource, longSource, emergencySource, allMusic, previous);
    }

    /// <summary>
    /// Categories musicales de l'heure : celles des lignes Music du log principal de l'heure (et des lignes de la playlist venues de cette
    /// heure), sinon celles des creneaux de son horloge (source propre, sequence du creneau ou de la case de grille). Jamais une categorie
    /// d'une autre nature, ni hors antenne (« &gt; », « Z_ »).
    /// </summary>
    private async Task<List<int>> HourMusicCategoriesAsync(RotationSnapshot rotation, DateTime hourUtc, CategoryTree tree, CancellationToken ct)
    {
        var found = new HashSet<int>();
        List<long> logged;
        using (var db = _db())
            logged = await db.LogEntries.AsNoTracking()
                .Where(e => e.StationId == _stationId && e.MediaItemId != null && e.Kind == ItemKind.Music && e.LogHour!.LogListId == 0 && e.LogHour.HourStartUtc == hourUtc)
                .Select(e => e.MediaItemId!.Value).ToListAsync(ct);
        logged.AddRange(_playlist.Snapshot().Where(e => e.LogHourUtc == hourUtc && e.Kind == ItemKind.Music && e.MediaItemId is not null).Select(e => e.MediaItemId!.Value));
        foreach (var id in logged) if (rotation.Catalog.ById(id)?.CategoryId is { } cid) found.Add(cid);
        if (found.Count == 0 && rotation.HourClock is { } clock)
        {
            foreach (var slot in clock.Slots)
            {
                if (slot.Kind is not (ClockSlotKind.Pick or ClockSlotKind.Fill or ClockSlotKind.Template)) continue;
                if (slot.Source.CategoryId is { } own) found.Add(own);
                var template = slot.MusicTemplateId is { } tid ? rotation.Templates.GetValueOrDefault(tid)
                    : slot.Kind == ClockSlotKind.Template || slot.Source.IsEmpty ? rotation.HourTemplate : null;
                if (template is not null)
                    foreach (var ts in LogGenerator.BlockSlots(template, slot.Block)) if (ts.Source.CategoryId is { } tc) found.Add(tc);
            }
        }
        return found.Where(id => tree.Get(id) is { Kind: ItemKind.Music } && !tree.IsOffAir(id, new HashSet<int>())).OrderBy(id => id).ToList();
    }

    /// <summary>
    /// Un titre est dans une source de bouche-trou ou de secours par sa categorie principale (chemin d'avant), ou par une categorie secondaire
    /// a condition que sa categorie principale ne soit pas hors antenne (« &gt; », « Z_ ») : un titre range a l'ecart n'en ressort
    /// pas parce qu'il a ete ajoute ailleurs, sauf si sa categorie principale est elle-meme choisie explicitement.
    /// </summary>
    private static bool InSource(Candidate c, HashSet<int> set, HashSet<int> explicitSet, CategoryTree tree)
    {
        if (c.CategoryId is not { } cid) return false;
        if (set.Contains(cid) && !tree.IsOffAir(cid, explicitSet)) return true;
        if (c.SecondaryCategoryIds.Length == 0 || tree.IsOffAir(cid, explicitSet)) return false;
        foreach (int sc in c.SecondaryCategoryIds) if (set.Contains(sc) && !tree.IsOffAir(sc, explicitSet)) return true;
        return false;
    }

    /// <summary>Codes configures -> identifiants (sans tenir compte de la casse) ; un code inconnu est signale une fois et ignore.</summary>
    private List<int> Resolve(IEnumerable<string> codes, CategoryTree tree, string key)
    {
        var ids = new List<int>();
        foreach (var code in codes)
        {
            if (tree.ByCode(code) is { } c) { if (!ids.Contains(c.Id)) ids.Add(c.Id); continue; }
            lock (_warned)
                if (_warned.Add(key + "=" + code))
                    _log.LogWarning("Reglage {Key}:{Station} : categorie « {Code} » inconnue, ignoree", key, _stationCode, code);
        }
        return ids;
    }

    private static FillSource[] Ordered(params FillSource?[] sources)
    {
        // Une meme liste de candidats (longs = secours, par exemple) n'est tentee qu'une fois.
        var list = new List<FillSource>();
        foreach (var s in sources)
            if (s is not null && !list.Any(x => x.Candidates.Count == s.Candidates.Count && x.Candidates.Select(c => c.Id).SequenceEqual(s.Candidates.Select(c => c.Id)))) list.Add(s);
        return list.ToArray();
    }

    private static string Label(string what, IReadOnlyCollection<int> ids, CategoryTree tree)
        => (ids.Count > 1 ? what.Replace("catégorie", "catégories") : what) + " " + Names(ids, tree);

    private static string Names(IReadOnlyCollection<int> ids, CategoryTree tree)
    {
        var names = ids.Take(4).Select(id => tree.Get(id) is { } c ? (string.IsNullOrWhiteSpace(c.Name) ? c.Code : c.Name.Trim()) : "n° " + id).ToList();
        return string.Join(" / ", names) + (ids.Count > 4 ? " / …" : "");
    }

    private static string Describe(Prepared p)
        => string.Join(" ; ", new[] { p.Short, p.Long, p.Emergency, p.AllMusic }.Where(s => s is not null).Select(s => $"{s!.Label} : {s.Candidates.Count} candidat(s)"));

    private void LogRelaxed(FillPlan plan, string what)
    {
        foreach (var i in plan.Items.Where(i => i.RelaxLevel > 0))
            _log.LogWarning("{What} : {Item} tiré avec {Relax} ({Why})", what, RotationSelector.Name(i.Item), RotationSelector.DescribeLevel(i.RelaxLevel), i.Violations ?? "aucune règle enfreinte");
    }

    /// <summary>Elements de playlist des candidats retenus, dans l'ordre (fiches relues : marqueurs, gain et fondus a jour).</summary>
    private async Task<List<PlaylistEntry>> ToEntriesAsync(FillPlan plan, string? note, CancellationToken ct)
    {
        var ids = plan.Items.Select(i => i.Item.Id).Distinct().ToList();
        Dictionary<long, MediaItem> items;
        using (var db = _db()) items = await db.MediaItems.AsNoTracking().Where(m => ids.Contains(m.Id) && m.StationId == _stationId).ToDictionaryAsync(m => m.Id, ct);
        var entries = new List<PlaylistEntry>(plan.Items.Count);
        foreach (var pick in plan.Items)
        {
            if (!items.TryGetValue(pick.Item.Id, out var m) || m.IsMissing || !m.IsEnabled) continue;
            var entry = PlaylistStore.FromMedia(m);
            entry.Note = note ?? "bouche-trou";
            entries.Add(entry);
        }
        return entries;
    }

    /// <summary>Categories d'une station : codes, sous-categories, remontee vers les parents (hors antenne, configuration explicite).</summary>
    private sealed class CategoryTree
    {
        private readonly Dictionary<int, Category> _byId;
        private readonly ILookup<int?, Category> _children;

        public CategoryTree(IReadOnlyList<Category> categories)
        {
            _byId = categories.ToDictionary(c => c.Id);
            _children = categories.ToLookup(c => c.ParentId);
        }

        public bool Contains(int id) => _byId.ContainsKey(id);
        public Category? Get(int id) => _byId.GetValueOrDefault(id);

        public Category? ByCode(string code)
            => _byId.Values.FirstOrDefault(c => string.Equals(c.Code, code, StringComparison.Ordinal))
               ?? _byId.Values.FirstOrDefault(c => string.Equals(c.Code, code, StringComparison.OrdinalIgnoreCase));

        public HashSet<int> Descendants(IEnumerable<int> roots)
        {
            var set = new HashSet<int>();
            var stack = new Stack<int>(roots);
            while (stack.Count > 0)
            {
                int id = stack.Pop();
                if (!set.Add(id)) continue;
                foreach (var child in _children[id]) stack.Push(child.Id);
            }
            return set;
        }

        /// <summary>Hors antenne : la categorie ou un parent porte un nom « &gt; » / « Z_ », sauf si l'un d'eux est configure explicitement.</summary>
        public bool IsOffAir(int id, IReadOnlySet<int> explicitIds)
        {
            bool offAir = false;
            var seen = new HashSet<int>();
            int? cur = id;
            while (cur is { } c && seen.Add(c) && _byId.TryGetValue(c, out var cat))
            {
                if (explicitIds.Contains(c)) return false;
                if (AirFillSettings.IsOffAir(cat)) offAir = true;
                cur = cat.ParentId;
            }
            return offAir;
        }
    }
}
