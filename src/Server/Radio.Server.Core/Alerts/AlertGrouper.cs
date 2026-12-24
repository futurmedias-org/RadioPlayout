namespace Radio.Server.Core.Alerts;

public enum AlertNoticeKind
{
    /// <summary>Premiere annonce d'un probleme.</summary>
    Opened,
    /// <summary>Probleme deja annonce, toujours la, avec du nouveau (autre sortie touchee, probleme qui oscille, nouveau signalement).</summary>
    Update,
    /// <summary>Fin du probleme.</summary>
    Recovered,
    /// <summary>Fait ponctuel ; <see cref="AlertNotice.Count"/> dit combien depuis le dernier message.</summary>
    Occurred,
}

/// <summary>
/// Un message a envoyer pour (station, evenement). <paramref name="Count"/> : occurrences resumees par ce message ; <paramref name="Duration"/> : duree du
/// probleme (message de fin) ; <paramref name="WasAnnounced"/> : pour une fin, le debut avait fait l'objet d'un message.
/// </summary>
public sealed record AlertNotice(AlertEventDefinition Event, AlertNoticeKind Kind, string? StationCode, IReadOnlyList<string> Details, int Count, DateTime SinceUtc, DateTime AtUtc, TimeSpan? Duration = null, bool WasAnnounced = true);

/// <summary>
/// Anti-spam d'un webhook (ADR-0053), un etat par (station, evenement), sans horloge propre : <see cref="Feed"/> note ce qui arrive, <see cref="Tick"/>
/// rend les messages a envoyer. Regles, avec D le delai de regroupement :
/// <list type="bullet">
/// <item>la premiere annonce part au tour suivant, apres la confirmation du catalogue pour un probleme qui a une fin ; tout ce qui arrive dans le meme
/// tour est dans le meme message (dix sorties qui tombent ensemble font un seul message) ;</item>
/// <item>un probleme bref et isole (sous sa confirmation) n'est jamais annonce, mais <see cref="FlapThreshold"/> repetitions dans D le sont : c'est un
/// probleme qui oscille ;</item>
/// <item>la fin d'un probleme annonce part apres une courte stabilisation (<see cref="MaxStabilization"/>, D au plus) : la fin d'un probleme qui oscille ne
/// part pas a chaque retour ;</item>
/// <item>au plus une annonce (debut, nouveau, faits ponctuels) par D pour une meme cle ; le reste est compte et resume au message suivant.</item>
/// </list>
/// Non thread-safe : appele par la seule boucle du <see cref="AlertHub"/>.
/// </summary>
public sealed class AlertGrouper
{
    public const int FlapThreshold = 3;
    public static readonly TimeSpan MaxStabilization = TimeSpan.FromSeconds(30);
    private const int MaxDetails = 5;
    private static readonly TimeSpan ForgetAfter = TimeSpan.FromDays(1);

    private sealed class Entry
    {
        public required AlertEventDefinition Event;
        public required string? Station;
        /// <summary>Sujets en probleme a l'instant, avec leur detail.</summary>
        public readonly Dictionary<string, string?> Active = new(StringComparer.Ordinal);
        /// <summary>Details des faits ponctuels depuis le dernier message.</summary>
        public readonly List<string> Facts = new();
        /// <summary>Debut de l'episode : premier probleme pas encore clos par un message de fin.</summary>
        public DateTime? EpisodeSince;
        /// <summary>Debut du probleme en cours (au moins un sujet actif).</summary>
        public DateTime? SpellSince;
        /// <summary>Plus aucun sujet actif depuis.</summary>
        public DateTime? ClearSince;
        /// <summary>Plus longue duree d'un probleme termine de l'episode.</summary>
        public TimeSpan Longest;
        /// <summary>Fois ou le probleme a commence dans cet episode (oscillation).</summary>
        public int Spells;
        /// <summary>Signalements (ou faits) pas encore annonces.</summary>
        public int Pending;
        public bool Announced;
        public DateTime? LastSent;
        public string? EndDetail;
        public DateTime LastActivity;

        public void CloseEpisode()
        {
            Active.Clear();
            EpisodeSince = SpellSince = ClearSince = null;
            Longest = TimeSpan.Zero;
            Spells = Pending = 0;
            Announced = false;
            EndDetail = null;
        }
    }

    private readonly Dictionary<(string? Station, string Event), Entry> _entries = new();

    public AlertGrouper(TimeSpan delay) => Delay = delay;

    /// <summary>Delai de regroupement (D) ; modifiable a chaud.</summary>
    public TimeSpan Delay { get; set; }

    private TimeSpan Stabilization => Delay < MaxStabilization ? Delay : MaxStabilization;

    public void Feed(AlertSignal s)
    {
        var key = (s.StationCode, s.Event.Key);
        if (!_entries.TryGetValue(key, out var e))
        {
            if (s.Phase is AlertPhase.Resolved or AlertPhase.Cancelled) return; // fin sans debut connu ici : rien a dire
            _entries[key] = e = new Entry { Event = s.Event, Station = s.StationCode };
        }
        e.LastActivity = s.AtUtc;
        if (!s.Event.HasEnd)
        {
            if (s.Phase is not (AlertPhase.Occurred or AlertPhase.Problem)) return;
            if (s.Detail is { Length: > 0 } fact && e.Facts.Count < MaxDetails && !e.Facts.Contains(fact)) e.Facts.Add(fact);
            e.Pending++;
            e.EpisodeSince ??= s.AtUtc;
            return;
        }
        switch (s.Phase)
        {
            case AlertPhase.Problem:
                if (e.Active.Count == 0)
                {
                    e.SpellSince = s.AtUtc;
                    e.ClearSince = null;
                    e.EndDetail = null;
                    e.EpisodeSince ??= s.SinceUtc ?? s.AtUtc;
                    e.Spells++;
                }
                e.Active[s.Subject] = s.Detail;
                e.Pending++;
                break;
            case AlertPhase.Resolved:
                if (!e.Active.Remove(s.Subject) || e.Active.Count > 0) return;
                e.ClearSince = s.AtUtc;
                if (e.SpellSince is { } since && s.AtUtc - since > e.Longest) e.Longest = s.AtUtc - since;
                e.SpellSince = null;
                e.EndDetail = s.Detail;
                break;
            case AlertPhase.Cancelled:
                e.Active.Remove(s.Subject);
                if (e.Active.Count == 0) e.CloseEpisode();
                break;
        }
    }

    public IReadOnlyList<AlertNotice> Tick(DateTime nowUtc)
    {
        List<AlertNotice>? notices = null;
        List<(string?, string)>? forgotten = null;
        foreach (var (key, e) in _entries)
        {
            if (Evaluate(e, nowUtc) is { } notice)
            {
                (notices ??= new()).Add(notice);
                e.LastSent = nowUtc;
            }
            else if (e.Active.Count == 0 && e.ClearSince is null && e.Pending == 0 && nowUtc - e.LastActivity > ForgetAfter && (e.LastSent is null || nowUtc - e.LastSent > ForgetAfter))
                (forgotten ??= new()).Add(key);
        }
        if (forgotten is not null) foreach (var key in forgotten) _entries.Remove(key);
        return notices ?? (IReadOnlyList<AlertNotice>)Array.Empty<AlertNotice>();
    }

    private AlertNotice? Evaluate(Entry e, DateTime now)
    {
        bool mayAnnounce = e.LastSent is not { } last || now - last >= Delay;
        if (!e.Event.HasEnd)
        {
            if (e.Pending == 0 || !mayAnnounce) return null;
            var fact = new AlertNotice(e.Event, AlertNoticeKind.Occurred, e.Station, e.Facts.ToList(), e.Pending, e.EpisodeSince ?? now, now);
            e.Facts.Clear();
            e.Pending = 0;
            e.EpisodeSince = null;
            return fact;
        }
        if (e.Active.Count > 0)
        {
            if (!e.Announced)
            {
                bool confirmed = now - e.SpellSince >= e.Event.Confirm || e.Longest >= e.Event.Confirm || e.Spells >= FlapThreshold;
                if (!confirmed || !mayAnnounce) return null;
                e.Announced = true;
                e.Pending = 0;
                return new AlertNotice(e.Event, AlertNoticeKind.Opened, e.Station, Details(e), e.Spells, e.EpisodeSince ?? now, now);
            }
            if (e.Pending == 0 || !mayAnnounce) return null;
            int news = e.Pending;
            e.Pending = 0;
            return new AlertNotice(e.Event, AlertNoticeKind.Update, e.Station, Details(e), news, e.EpisodeSince ?? now, now);
        }
        if (e.ClearSince is not { } clear || now - clear < Stabilization) return null;
        if (!e.Announced && e.Longest < e.Event.Confirm && e.Spells < FlapThreshold)
        {
            // Bref et isole : rien a dire, mais il compte encore si un autre revient dans le delai (probleme qui oscille).
            if (now - e.EpisodeSince >= Delay) e.CloseEpisode();
            return null;
        }
        if (!e.Announced && !mayAnnounce) return null;
        var since = e.EpisodeSince ?? clear;
        var end = new AlertNotice(e.Event, AlertNoticeKind.Recovered, e.Station, e.EndDetail is { Length: > 0 } d ? new[] { d } : Array.Empty<string>(), e.Spells, since, now, clear - since, e.Announced);
        e.CloseEpisode();
        return end;
    }

    private static List<string> Details(Entry e) => e.Active.Values.OfType<string>().Where(d => d.Length > 0).Distinct().Take(MaxDetails).ToList();
}
