using Radio.Automation;
using Radio.Server.Core.Scheduling;

namespace Radio.Server.Core.Secours;

/// <summary>
/// La playlist du secours le temps d'une coupure : copie de l'instantane (ce qui joue et ce qui est en attente), puis les heures du log pas encore chargees.
/// Heure libre (complement ADR-0011 du 2026-11-17) : la meme regle que le serveur, sans base (<see cref="LogLoader.ApplyFreeHoursOffline"/>) :
/// l'heure qui suit une heure libre qui deborde reprend a sa fin, sur ce qu'elle prevoit a cet instant ; rien ne coupe l'heure libre a son top. Appliquee a la
/// prise d'antenne sur toute la playlist, puis seulement aux heures ajoutees en cours de coupure : une heure deja en place n'est jamais recalee (le secours ne
/// recale rien, comme le serveur hors AUTO). Sans heure libre, rien de plus qu'avant.
/// </summary>
internal sealed class SecoursPlaylist
{
    private readonly HashSet<DateTime> _free = new();
    /// <summary>Heures entierement couvertes par une heure libre : retirees, jamais remises par un nouvel ajout des heures du log.</summary>
    private readonly HashSet<DateTime> _covered = new();

    public Playlist Playlist { get; } = new();

    /// <summary>Copie de l'instantane (le moteur modifie ses lignes), puis les heures a venir, puis la regle de l'heure libre.</summary>
    public void Start(SecoursLive live, SecoursPlan? plan, DateTime nowUtc)
    {
        var lines = live.Lines.Select(l => l.Clone()).ToList();
        Playlist.AppendRange(lines);
        long maxId = lines.Count == 0 ? 0 : lines.Max(l => l.Id);
        while (Playlist.NewId() <= maxId) { } // les heures ajoutees ne reprennent pas l'identifiant d'une ligne
        if (plan?.FreeHours is { } free) _free.UnionWith(free);
        if (plan is not null) Insert(plan.Hours);
        ApplyFree(nowUtc, null);
    }

    /// <summary>Heures du log pas encore dans la playlist (sans effet sur une heure deja la, ni sur une heure qu'une heure libre couvre).</summary>
    public void AddHours(IReadOnlyList<SecoursLogHour> hours, DateTime nowUtc)
    {
        var added = Insert(hours);
        if (added.Count > 0) ApplyFree(nowUtc, added);
    }

    private HashSet<DateTime> Insert(IReadOnlyList<SecoursLogHour> hours)
    {
        var added = new HashSet<DateTime>();
        foreach (var hour in hours)
        {
            if (hour.IsFree) _free.Add(hour.HourStartUtc);
            if (_covered.Contains(hour.HourStartUtc)) continue;
            if (Playlist.InsertHour(hour.HourStartUtc, hour.Entries).Count > 0) added.Add(hour.HourStartUtc);
        }
        return added;
    }

    private void ApplyFree(DateTime nowUtc, IReadOnlySet<DateTime>? only)
    {
        if (_free.Count == 0) return;
        var (covered, changed) = Playlist.With(list => LogLoader.ApplyFreeHoursOffline(list, _free, nowUtc, only));
        _covered.UnionWith(covered);
        if (changed > 0) Playlist.Mutate(_ => { });
    }
}
