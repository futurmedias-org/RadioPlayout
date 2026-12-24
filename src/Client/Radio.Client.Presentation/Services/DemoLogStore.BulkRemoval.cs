using Radio.Client.Core;
using Radio.Contracts;

namespace Radio.Client.Presentation.Services;

// Retrait groupe de lignes du log (contrat 1.32) : memes regles que le serveur (LogBulkRemoval), une ecriture par heure touchee.
public sealed partial class DemoLogStore
{
    /// <summary>La demonstration se comporte comme un serveur 1.32 ; faux : comme un serveur plus ancien (retrait de plusieurs lignes grise, jamais appele).</summary>
    public bool BulkRemoval { get; set; } = true;
    /// <summary>Appels du retrait groupe.</summary>
    public int BulkRemovalCalls { get; private set; }
    /// <summary>Lignes demandees au dernier appel.</summary>
    public IReadOnlyList<long> LastBulkRemoval { get; private set; } = Array.Empty<long>();
    /// <summary>Tests : la reponse du prochain appel se perd (<see cref="LogRemovalUnknownException"/>) ; vrai = apres avoir retire, faux = avant.</summary>
    public bool? LoseNextBulkAnswer { get; set; }
    /// <summary>Heure du « serveur » pour les lignes passees ; null = maintenant.</summary>
    public Func<DateTime>? BulkNow { get; set; }

    public bool SupportsBulkRemoval => BulkRemoval;

    public Task<LogEntriesRemovalDto> RemoveEntriesAsync(int stationId, IReadOnlyList<long> entryIds, CancellationToken ct = default)
    {
        if (!BulkRemoval) throw new NotSupportedException(LogBulkRemoval.TooOld);
        BulkRemovalCalls++;
        LastBulkRemoval = entryIds.ToList();
        var lose = LoseNextBulkAnswer;
        LoseNextBulkAnswer = null;
        if (lose == false) throw new LogRemovalUnknownException();
        var ids = entryIds.Distinct().ToList();
        if (ids.Count == 0) throw new ArgumentException("Aucune ligne à retirer.");
        var now = BulkNow?.Invoke() ?? DateTime.UtcNow;
        var removed = new List<LogEntryRemovalLineDto>();
        var kept = new List<LogEntryRemovalLineDto>();
        var hours = new List<LogHourDto>();
        // Liste principale et listes des ecrans pub (selecteur LISTE), comme le serveur.
        var where = new Dictionary<long, (int List, DateTime Hour)>();
        foreach (var h in _hours.Values) foreach (var e in h.Entries) if (ids.Contains(e.Id)) where[e.Id] = (LogListDto.MainId, h.HourStartUtc);
        foreach (var (key, h) in _listHours) foreach (var e in h.Entries) if (ids.Contains(e.Id)) where[e.Id] = key;
        foreach (long id in ids.Where(i => !where.ContainsKey(i))) kept.Add(new LogEntryRemovalLineDto(id, null, "", "", LogBulkRemoval.KeptUnknown));
        foreach (var group in where.GroupBy(w => w.Value).OrderBy(g => g.Key.Hour).ThenBy(g => g.Key.List))
        {
            var hour = group.Key.List == LogListDto.MainId ? _hours[group.Key.Hour] : _listHours[group.Key];
            var entries = hour.Entries.OrderBy(e => e.Position).ToList();
            int before = entries.Count;
            foreach (var e in entries.Where(e => group.Any(g => g.Key == e.Id)).ToList())
            {
                if (LogBulkRemoval.Refusal(e, hour.State, now) is { } reason) { kept.Add(new LogEntryRemovalLineDto(e.Id, hour.HourStartUtc, e.Artist, e.Title, reason)); continue; }
                int index = entries.FindIndex(x => x.Id == e.Id);
                entries.RemoveAt(index);
                if (e.Timing != 0 && index < entries.Count && entries[index].Timing == 0) entries[index] = entries[index] with { Timing = e.Timing, FixedTimeUtc = e.FixedTimeUtc };
                removed.Add(new LogEntryRemovalLineDto(e.Id, hour.HourStartUtc, e.Artist, e.Title));
            }
            if (entries.Count == before) continue;
            var goneHere = removed.Where(r => group.Any(g => g.Key == r.EntryId)).ToList();
            var edited = hour with
            {
                Entries = entries.Select((x, i) => x with { Position = i }).ToList(),
                IsManuallyEdited = true,
                Version = hour.Version + 1,
                EditedBy = CurrentUser,
                EditedAtUtc = DateTime.UtcNow,
            };
            if (group.Key.List == LogListDto.MainId) edited = Store(Retime(edited));
            else
            {
                // Ecran retouche dans sa liste : ses copies dans l'heure principale suivent, comme sur le serveur.
                _listHours[group.Key] = edited;
                if (_hours.TryGetValue(group.Key.Hour, out var main) && main.Entries.Any(x => x.ScreenListId == group.Key.List))
                    Store(Retime(main with { Entries = main.Entries.Where(x => x.ScreenListId != group.Key.List || !goneHere.Any(r => r.Title == x.Title && r.Artist == x.Artist)).ToList() }));
            }
            hours.Add(edited);
        }
        var order = ids.Select((id, i) => (id, i)).ToDictionary(x => x.id, x => x.i);
        removed.Sort((a, b) => order[a.EntryId].CompareTo(order[b.EntryId]));
        kept.Sort((a, b) => order[a.EntryId].CompareTo(order[b.EntryId]));
        if (lose == true) throw new LogRemovalUnknownException();
        return Task.FromResult(new LogEntriesRemovalDto(hours, removed, kept));
    }
}
