using System.Globalization;
using Radio.Contracts;
using Radio.Server.Data;

namespace Radio.Server.Core.Scheduling;

/// <summary>Demande de choix : source, instant (UTC et local), contrainte de duree, element precedent, compteurs de l'heure.</summary>
public sealed record PickRequest(
    PickSource Source,
    DateTime AtUtc,
    DateTime AtLocal,
    int? MaxAirLengthMs = null,
    Candidate? Previous = null,
    IReadOnlyDictionary<int, int>? HourCategoryCounts = null,
    long? ExcludeItemId = null,
    /// <summary>Si renseigne, on choisit dans la fenetre l'element dont le temps d'antenne est le plus proche (au lieu du hasard) : fin de remplissage.</summary>
    int? PreferAirLengthMs = null,
    /// <summary>Dernier titre musical place (l'habillage intercale ne remet pas le flux d'energie a zero). Null = Previous.</summary>
    Candidate? PreviousMusic = null,
    /// <summary>Filtre dur sur le temps d'antenne (ms) : fin de remplissage dans la fenetre de l'heure (null = aucune contrainte).</summary>
    Func<int, bool>? AirLengthOk = null,
    /// <summary>Palier d'assouplissement maximal (null = jusqu'au dernier) : 0 = regles respectees ou rien (tentative de fin exacte).</summary>
    int? MaxRelaxLevel = null,
    /// <summary>Part du bassin ou tirer, du moins recemment diffuse au plus recent (null = tout le bassin) : une fin de remplissage ne reprend pas un titre qui vient de passer parce que sa duree tombe juste.</summary>
    double? OldestShare = null,
    /// <summary>Filtre dur sur l'element (null = aucun) : au tour d'un habillage, une autre source du bloc ne fournit que de l'habillage.</summary>
    Func<Candidate, bool>? Accept = null);

/// <summary>
/// Resultat d'un choix : l'element, le niveau d'assouplissement (0 = budget de penalite normal), la penalite de l'element retenu
/// (0 = toutes les regles respectees), le detail des regles enfreintes en mots d'operateur (<see cref="Violations"/>) et en chiffres
/// (<see cref="Detail"/> : fenetres, penalites), ou l'echec explique (<see cref="Failure"/>, phrase lisible) et sa nature
/// (<see cref="FailureKind"/> : source vide ou aucun candidat). <see cref="Eligible"/> : candidats eligibles au palier retenu.
/// </summary>
public sealed record PickOutcome(Candidate? Item, int RelaxLevel, string? RelaxedRules, string? Failure, int Eligible, double Penalty = 0, string? Violations = null,
    string? Detail = null, ScheduleConflictKind? FailureKind = null)
{
    public bool Success => Item is not null;
}

/// <summary>
/// Selecteur de rotation par penalites (ADR-0027, comme mAirList) : parmi les candidats de la source (filtres durs : dayparts, dates,
/// duree maximale, jamais deux fois le meme element de suite), chaque regle enfreinte coute une penalite graduee (plus le passage
/// precedent est proche, plus elle est forte) ; un candidat est eligible si sa penalite totale tient dans le budget (MaxPenalty de la
/// categorie ou de la station, 0 = regles dures). Si personne ne tient dans le budget, il est eleve par paliers documentes ; chaque
/// palier utilise est remonte comme conflit par l'appelant. Le tirage se fait au hasard parmi les N % les moins penalises puis les
/// moins recemment diffuses. Deterministe a graine egale.
/// </summary>
public sealed class RotationSelector
{
    public const int MaxRelaxLevel = 5;

    private static readonly CultureInfo Fr = CultureInfo.GetCultureInfo("fr-FR");

    private readonly MediaCatalog _catalog;
    private readonly SeparationIndex _history;
    private readonly RotationRules _rules;
    private readonly IReadOnlyDictionary<int, CategoryRule> _categoryRules;
    private readonly Random _rng;
    private readonly List<Scored> _scored = new();
    private readonly List<Scored> _window = new();

    /// <summary>Penalites par regle d'un candidat ; le total sert au tri, le residu (apres les tolerances du palier) a l'eligibilite.</summary>
    private readonly record struct Scored(Candidate Item, double Track, double Title, double Artist, double Album, double Energy, bool Capped, double Budget, int Order)
    {
        public double Penalty => Track + Title + Artist + Album + Energy;
    }

    /// <summary>Une regle enfreinte par un candidat : en mots pour l'operateur, en chiffres pour le detail technique.</summary>
    private readonly record struct Violation(string Human, string Technical);

    public RotationSelector(MediaCatalog catalog, SeparationIndex history, RotationRules rules, IReadOnlyDictionary<int, CategoryRule>? categoryRules = null, Random? rng = null)
    {
        _catalog = catalog;
        _history = history;
        _rules = rules;
        _categoryRules = categoryRules ?? new Dictionary<int, CategoryRule>();
        _rng = rng ?? Random.Shared;
    }

    /// <summary>Palier d'assouplissement en mots d'operateur (note de la ligne, rapport). Jamais de symbole ni de numero de palier.</summary>
    public static string DescribeLevel(int level) => level switch
    {
        0 => "toutes les règles respectées",
        1 => "deux titres lents de suite acceptés",
        2 => "séparation album ignorée",
        3 => "séparation artiste réduite de moitié",
        4 => "séparations réduites : titre de moitié, artiste au quart",
        _ => "toutes les règles ignorées",
    };

    /// <summary>
    /// Tolerance par regle accordee par palier (les regles les moins graves d'abord, la piste jamais avant le dernier palier) :
    /// ce qui depasse la tolerance de chaque regle doit tenir dans le budget MaxPenalty. Palier 3 = artiste tolere a partir de la
    /// moitie de la fenetre, palier 4 = artiste au quart et titre a la moitie (memes paliers que l'echelle historique).
    /// </summary>
    private double Residual(in Scored s, int level)
    {
        if (level >= MaxRelaxLevel) return 0;
        double energy = level >= 1 ? 0 : s.Energy;
        double album = level >= 2 ? 0 : s.Album;
        double artist = level switch { 3 => Math.Max(0, s.Artist - _rules.ArtistPenalty * 0.5), 4 => Math.Max(0, s.Artist - _rules.ArtistPenalty * 0.75), _ => s.Artist };
        double title = level >= 4 ? Math.Max(0, s.Title - _rules.TitlePenalty * 0.5) : s.Title;
        return s.Track + title + artist + album + energy;
    }

    public PickOutcome Pick(PickRequest req)
    {
        int pool = _catalog.PoolSize(req.Source);
        if (pool == 0) return new PickOutcome(null, 0, null, $"{Capitalize(_catalog.Describe(req.Source))} ne contient aucun titre actif.", 0, Detail: $"source : {req.Source} · bassin 0", FailureKind: ScheduleConflictKind.EmptySource);
        int window = Math.Max(1, (int)Math.Ceiling(pool * Math.Clamp(_rules.RandomWindowPercent, 1, 100) / 100.0));

        // Un passage : filtres durs, penalite de chacun (le catalogue rend les candidats du moins recemment diffuse au plus recent).
        _scored.Clear();
        int hardEligible = 0, order = 0, rank = 0;
        int oldest = req.OldestShare is { } share ? Math.Max(1, (int)Math.Ceiling(pool * Math.Clamp(share, 0, 1))) : int.MaxValue;
        foreach (var c in _catalog.Matching(req.Source))
        {
            if (rank++ >= oldest) break;
            if (!HardOk(c, req)) continue;
            hardEligible++;
            // Jamais le meme element deux fois de suite, quel que soit le palier (sauf bassin a un seul element).
            if (req.Previous is { } prev && prev.Id == c.Id && pool > 1) continue;
            _scored.Add(Score(c, req, order++));
        }

        int maxLevel = Math.Clamp(req.MaxRelaxLevel ?? MaxRelaxLevel, 0, MaxRelaxLevel);
        for (int level = 0; level <= maxLevel; level++)
        {
            _window.Clear();
            foreach (var s in _scored)
            {
                if (s.Capped && level < MaxRelaxLevel) continue; // plafond par heure : ignore seulement au dernier palier
                if (Residual(s, level) > s.Budget + 1e-9) continue;
                _window.Add(s);
            }
            if (_window.Count == 0) continue;
            // Les moins penalises d'abord, puis les moins recemment diffuses ; la fenetre aleatoire porte sur ce debut de liste.
            _window.Sort(static (x, y) => x.Penalty != y.Penalty ? x.Penalty.CompareTo(y.Penalty) : x.Order.CompareTo(y.Order));
            int take = Math.Min(window, _window.Count);
            Scored pick;
            if (req.PreferAirLengthMs is { } prefer)
            {
                pick = _window[0];
                for (int i = 1; i < take; i++) if (Math.Abs(_window[i].Item.AirLengthMs - prefer) < Math.Abs(pick.Item.AirLengthMs - prefer)) pick = _window[i];
            }
            else pick = _window[_rng.Next(take)];
            bool explain = pick.Penalty > 0 || level >= MaxRelaxLevel;
            var violations = explain ? Violations(pick.Item, req) : null;
            string? human = violations is { Count: > 0 } ? JoinFr(violations.Select(v => v.Human)) : explain ? "aucune règle enfreinte" : null;
            string detail = $"palier {level}/{MaxRelaxLevel} · pénalité {pick.Penalty.ToString("0.#", Fr)} · budget {pick.Budget.ToString("0.#", Fr)} · {_window.Count} éligible(s) sur {pool}"
                + (violations is { Count: > 0 } ? " · " + string.Join(", ", violations.Select(v => v.Technical)) : "");
            return new PickOutcome(pick.Item, level, level == 0 ? null : DescribeLevel(level), null, _window.Count, pick.Penalty, human, detail);
        }
        string source = _catalog.Describe(req.Source); // seulement en cas d'echec : rien de calcule sur le chemin chaud
        string why = hardEligible == 0
            ? (req.MaxAirLengthMs is { } max
                ? $"Aucun titre de {source} ne tient dans les {HourTiming.Fmt(TimeSpan.FromMilliseconds(max))} restantes à {req.AtLocal:HH:mm} (masque de diffusion, dates de validité, durée)."
                : $"Aucun titre de {source} n'est diffusable {DayAt(req.AtLocal)} : tous sont exclus par leur masque de diffusion, leurs dates de validité ou un fichier manquant.")
            : req.Previous is { } p && _scored.Count == 0
                ? $"Le seul titre disponible de {source} ({Name(p)}) vient de passer : il ne peut pas repasser deux fois de suite."
                : $"Aucun titre de {source} ne respecte les règles, même toutes ignorées.";
        string technical = $"source : {req.Source} · bassin {pool} · diffusables {hardEligible} · tirage à {req.AtLocal:HH:mm:ss} (heure locale)";
        return new PickOutcome(null, MaxRelaxLevel, null, why, 0, Detail: technical, FailureKind: ScheduleConflictKind.NoCandidate);
    }

    private static bool HardOk(Candidate c, PickRequest req)
    {
        if (c.IsMissing) return false;
        if (req.ExcludeItemId == c.Id) return false;
        if (req.MaxAirLengthMs is { } max && c.AirLengthMs > max) return false;
        if (req.AirLengthOk is { } ok && !ok(c.AirLengthMs)) return false;
        if (req.Accept is { } accept && !accept(c)) return false;
        return c.IsAvailableAt(req.AtLocal);
    }

    private CategoryRule? RuleFor(Candidate c) => c.CategoryId is { } cid ? _categoryRules.GetValueOrDefault(cid) : null;

    /// <summary>Budget de penalite d'un candidat : MaxPenalty de sa categorie, sinon celui de la station (0 = regles dures).</summary>
    private double BudgetFor(Candidate c) => Math.Max(0, RuleFor(c)?.MaxPenalty ?? _rules.MaxPenalty);

    /// <summary>Fenetres de separation d'un candidat (minutes), surcharges de categorie comprises : piste, titre, artiste, album.</summary>
    private (double Track, double Title, double Artist, double Album) Windows(Candidate c)
    {
        var r = RuleFor(c);
        return (r?.TrackSeparationMin ?? _rules.TrackSeparationMin, r?.TitleSeparationMin ?? _rules.TitleSeparationMin, r?.ArtistSeparationMin ?? _rules.ArtistSeparationMin, r?.AlbumSeparationMin ?? _rules.AlbumSeparationMin);
    }

    /// <summary>Penalite graduee d'une separation : pleine si le passage est colle, nulle a la limite de la fenetre.</summary>
    private double Graded(string key, DateTime atUtc, double windowMin, int penalty)
    {
        if (windowMin <= 0 || penalty <= 0 || string.IsNullOrEmpty(key)) return 0;
        if (_history.NearestDistance(key, atUtc) is not { } d) return 0;
        double w = windowMin * 60_000, dist = d.TotalMilliseconds;
        return dist >= w ? 0 : penalty * (w - dist) / w;
    }

    /// <summary>Penalites par regle d'un candidat a cet instant et plafond par heure atteint (filtre a part, ignore seulement au dernier palier).</summary>
    private Scored Score(Candidate c, PickRequest req, int order)
    {
        var (track, title, artist, album) = Windows(c);
        double energy = _rules.NoConsecutiveSlow && (req.PreviousMusic ?? req.Previous) is { } prev && prev.IsSlow(_rules.SlowEnergyMax) && c.IsSlow(_rules.SlowEnergyMax) ? _rules.EnergyPenalty : 0;
        bool capped = RuleFor(c)?.MaxPerHour is { } maxPerHour && req.HourCategoryCounts is { } counts && counts.GetValueOrDefault(c.CategoryId!.Value) >= maxPerHour;
        return new Scored(c,
            Graded(SeparationIndex.ItemKey(c.Id), req.AtUtc, track, _rules.TrackPenalty),
            Graded(SeparationIndex.TitleKey(c.TitleKey), req.AtUtc, title, _rules.TitlePenalty),
            Graded(SeparationIndex.ArtistKey(c.ArtistKey), req.AtUtc, artist, _rules.ArtistPenalty),
            Graded(SeparationIndex.AlbumKey(c.AlbumKey), req.AtUtc, album, _rules.AlbumPenalty),
            energy, capped, BudgetFor(c), order);
    }

    /// <summary>Regles enfreintes par un candidat a cet instant, dans l'ordre piste, titre, artiste, album, energie, plafond.</summary>
    private List<Violation> Violations(Candidate c, PickRequest req)
    {
        var (track, title, artist, album) = Windows(c);
        var parts = new List<Violation>();
        void Add(string human, string technical, string key, double windowMin, int penalty)
        {
            if (windowMin <= 0 || penalty <= 0 || string.IsNullOrEmpty(key) || _history.NearestOffset(key, req.AtUtc) is not { } off) return;
            double distMin = Math.Abs(off.TotalMinutes);
            if (distMin >= windowMin) return;
            string when = off > TimeSpan.Zero ? $"{Minutes(distMin)} plus tard" : $"il y a {Minutes(distMin)}";
            parts.Add(new Violation($"{human} {when} (minimum {Minutes(windowMin)})",
                $"{technical} à {Math.Round(distMin)} min (fenêtre {windowMin:0} min, pénalité {(penalty * (windowMin - distMin) / windowMin).ToString("0", Fr)})"));
        }
        Add("même fichier", "piste", SeparationIndex.ItemKey(c.Id), track, _rules.TrackPenalty);
        Add("même titre", "titre", SeparationIndex.TitleKey(c.TitleKey), title, _rules.TitlePenalty);
        Add("même artiste", "artiste", SeparationIndex.ArtistKey(c.ArtistKey), artist, _rules.ArtistPenalty);
        Add("même album", "album", SeparationIndex.AlbumKey(c.AlbumKey), album, _rules.AlbumPenalty);
        if (_rules.NoConsecutiveSlow && (req.PreviousMusic ?? req.Previous) is { } prev && prev.IsSlow(_rules.SlowEnergyMax) && c.IsSlow(_rules.SlowEnergyMax))
            parts.Add(new Violation("deux titres lents de suite", $"deux lents de suite (pénalité {_rules.EnergyPenalty})"));
        if (RuleFor(c)?.MaxPerHour is { } maxPerHour && req.HourCategoryCounts is { } counts && counts.GetValueOrDefault(c.CategoryId!.Value) >= maxPerHour)
            parts.Add(new Violation($"plafond de {maxPerHour} par heure déjà atteint", $"plafond de {maxPerHour} par heure atteint"));
        return parts;
    }

    /// <summary>
    /// Regles enfreintes par un candidat, en mots d'operateur : « même artiste il y a 34 min (minimum 1 h) », « même titre 20 min plus tard
    /// (minimum 3 h) », « deux titres lents de suite », « plafond de 2 par heure déjà atteint ». Rapport de generation, note de la ligne.
    /// </summary>
    public string Explain(Candidate c, PickRequest req)
    {
        var v = Violations(c, req);
        return v.Count == 0 ? "aucune règle enfreinte" : JoinFr(v.Select(x => x.Human));
    }

    /// <summary>Les memes regles en chiffres (fenetres et penalites) : detail technique du conflit, infobulle, support.</summary>
    public string ExplainDetail(Candidate c, PickRequest req)
    {
        var v = Violations(c, req);
        return v.Count == 0 ? "aucune règle enfreinte" : string.Join(", ", v.Select(x => x.Technical));
    }

    /// <summary>Minutes en mots : « 34 min », « 1 h », « 1 h 30 », « moins d'une minute ».</summary>
    public static string Minutes(double minutes)
    {
        int m = (int)Math.Round(minutes);
        if (m < 1) return "moins d'une minute";
        if (m < 60) return $"{m} min";
        int h = m / 60, rest = m % 60;
        return rest == 0 ? $"{h} h" : $"{h} h {rest:00}";
    }

    /// <summary>« a, b et c » : enumeration a la francaise.</summary>
    public static string JoinFr(IEnumerable<string> items)
    {
        var list = items.ToList();
        return list.Count switch { 0 => "", 1 => list[0], _ => string.Join(", ", list.Take(list.Count - 1)) + " et " + list[^1] };
    }

    /// <summary>« le lundi à 12:34 » en heure locale de la station.</summary>
    public static string DayAt(DateTime local) => $"le {local.ToString("dddd", Fr)} à {local:HH:mm}";

    /// <summary>« Artiste - Titre », ou le titre seul pour l'habillage sans artiste.</summary>
    public static string Name(Candidate c) => string.IsNullOrWhiteSpace(c.Artist) ? c.Title : $"{c.Artist} - {c.Title}";

    /// <summary>Premiere lettre en majuscule (debut de phrase).</summary>
    public static string Capitalize(string s) => s.Length == 0 ? s : char.ToUpperInvariant(s[0]) + s[1..];
}
