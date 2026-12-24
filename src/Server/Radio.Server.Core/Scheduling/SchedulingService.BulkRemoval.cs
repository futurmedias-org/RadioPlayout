using Microsoft.EntityFrameworkCore;
using Microsoft.Extensions.Logging;
using Radio.Contracts;
using Radio.Server.Data;

namespace Radio.Server.Core.Scheduling;

// ------------------------------------------------------------------
// Retrait groupe de lignes du log (contrat 1.32, complement ADR-0011 du 2026-11-17)
// ------------------------------------------------------------------
public sealed partial class SchedulingService
{
    /// <summary>Une heure dont aucune ligne demandee ne peut partir : la modification est abandonnee avant toute ecriture.</summary>
    private sealed class NothingToRemoveException : Exception { }

    /// <summary>
    /// Retire d'un coup les lignes <paramref name="entryIds"/> (une ou plusieurs heures, une meme liste ou non). Chaque ligne est jugee seule avec
    /// <see cref="LogBulkRemoval.Refusal(bool, bool, bool, DateTime, DateTime)"/> a <paramref name="nowUtc"/> : heure chargee, ligne d'un ecran pub
    /// integre, ligne deja passee ou commencee, voix enregistree. Les lignes protegees restent, les autres partent, avec les regles de « Retirer »
    /// (<see cref="RemoveLine"/> : heure fixe reportee sur la suivante, marqueurs rendus au precedent d'un emplacement voice track rempli).
    /// Une ecriture par heure touchee (transaction de l'heure : version, auteur, poste, conflits recalcules, comme toute edition) ; une heure dont rien
    /// ne part n'est pas ecrite. Les heures se font l'une apres l'autre, sans s'arreter si le poste coupe : la reponse perdue, le poste relit.
    /// Rend les heures modifiees a jour, les lignes retirees et les lignes gardees avec leur raison (refus du serveur pour toute une heure compris).
    /// ArgumentException : demande vide ou trop grande.
    /// </summary>
    public async Task<LogEntriesRemovalDto> RemoveEntriesAsync(int stationId, IReadOnlyCollection<long> entryIds, DateTime nowUtc, string? editedBy = null, string? editedFrom = null,
        CancellationToken ct = default)
    {
        var ids = entryIds.Distinct().ToList();
        if (ids.Count == 0) throw new ArgumentException("Aucune ligne à retirer.");
        if (ids.Count > LogBulkRemoval.MaxLines) throw new ArgumentException($"Trop de lignes d'un coup ({ids.Count}) : {LogBulkRemoval.MaxLines} au plus.");

        var removed = new List<LogEntryRemovalLineDto>();
        var kept = new List<LogEntryRemovalLineDto>();
        var hours = new List<LogHourDto>();
        List<(long Id, long HourId, DateTime Hour, int ListId, int State, string Artist, string Title)> rows;
        using (var db = _db())
        {
            rows = new();
            foreach (var chunk in ids.Chunk(500))
            {
                var part = chunk.ToList();
                var found = await db.LogEntries.AsNoTracking().Where(e => e.StationId == stationId && part.Contains(e.Id))
                    .Select(e => new { e.Id, e.LogHourId, e.LogHour!.HourStartUtc, e.LogHour.LogListId, e.LogHour.State, e.Artist, e.Title }).ToListAsync(ct);
                rows.AddRange(found.Select(f => (f.Id, f.LogHourId, f.HourStartUtc, f.LogListId, f.State, f.Artist ?? "", f.Title ?? "")));
            }
        }
        var known = rows.Select(r => r.Id).ToHashSet();
        foreach (long id in ids.Where(i => !known.Contains(i))) kept.Add(new LogEntryRemovalLineDto(id, null, "", "", LogBulkRemoval.KeptUnknown));

        // A partir d'ici, plus d'arret sur demande du poste : chaque heure est ecrite en entier ou pas du tout, et le bilan reste juste.
        foreach (var group in rows.GroupBy(r => (r.HourId, r.Hour, r.ListId)).OrderBy(g => g.Key.Hour).ThenBy(g => g.Key.ListId))
        {
            var (hourId, hourStart, listId) = group.Key;
            var wanted = group.ToDictionary(r => r.Id);
            LogEntryRemovalLineDto Line(long id, string? reason) => new(id, hourStart, wanted[id].Artist, wanted[id].Title, reason);
            if (group.First().State == 1)
            {
                kept.AddRange(wanted.Keys.Select(id => Line(id, LogBulkRemoval.KeptLoaded)));
                continue;
            }
            // Une panne (base verrouillee, ecriture concurrente d'un autre poste, erreur apres l'ecriture) ne coupe pas la demande : l'heure est relue,
            // rejouee une fois si rien n'y a ete ecrit, puis classee ligne par ligne d'apres ce que la base contient vraiment.
            for (int attempt = 1; ; attempt++)
            {
                var gone = new List<LogEntryRemovalLineDto>();
                var stay = new List<LogEntryRemovalLineDto>();
                (int Version, string? By, DateTime At)? mark = null;
                try
                {
                    var dto = await EditAsync(stationId, null, hourStart, async (db, ctx, hour, list, _) =>
                    {
                        gone.Clear(); stay.Clear();
                        mark = (hour.Version, hour.EditedBy, hour.EditedAtUtc ?? default); // ce que cet essai ecrira dans l'heure
                        if (BulkHourHook is { } early) await early(hourStart, attempt, false);
                        // Dans l'ordre de l'heure : une heure fixe reportee sur une ligne elle-meme retiree passe a la suivante.
                        foreach (var id in wanted.Keys.OrderBy(id => list.FindIndex(e => e.RowId == id)))
                        {
                            int index = list.FindIndex(e => e.RowId == id);
                            if (index < 0) { stay.Add(Line(id, LogBulkRemoval.KeptUnknown)); continue; }
                            var e = list[index];
                            bool voice = LogBulkRemoval.HasRecordedVoice(e.Kind, e.VoiceSlotMs is not null && e.MediaItemId is null, e.Overlay is not null);
                            if (LogBulkRemoval.Refusal(false, e.ScreenListId is not null, voice, e.ScheduledAtUtc, nowUtc) is { } reason)
                            {
                                stay.Add(new LogEntryRemovalLineDto(id, hourStart, e.Artist, e.Title, reason));
                                continue;
                            }
                            RemoveLine(list, index);
                            gone.Add(new LogEntryRemovalLineDto(id, hourStart, e.Artist, e.Title));
                        }
                        if (gone.Count == 0) throw new NothingToRemoveException(); // rien n'est ecrit : ni version, ni auteur
                        if (BulkHourHook is { } hook) await hook(hourStart, attempt, true);
                    }, listId, CancellationToken.None, editedBy, editedFrom);
                    hours.Add(dto);
                    removed.AddRange(gone);
                    kept.AddRange(stay);
                    break;
                }
                catch (NothingToRemoveException)
                {
                    kept.AddRange(stay);
                    break;
                }
                catch (Exception ex) when (ex is InvalidOperationException or ArgumentException)
                {
                    // Refus de l'heure entiere (chargee entre-temps, disparue) : rien n'y a ete ecrit.
                    string reason = ex.Message;
                    using (var db = _db())
                        if (await db.LogHours.AsNoTracking().AnyAsync(h => h.Id == hourId && h.State == 1, CancellationToken.None)) reason = LogBulkRemoval.KeptLoaded;
                    kept.AddRange(wanted.Keys.Select(id => Line(id, reason)));
                    break;
                }
                catch (Exception ex)
                {
                    _log.LogWarning(ex, "Retrait groupé : heure {Hour:u} (liste {List}), essai {Attempt} en échec", hourStart, listId, attempt);
                    // Notre ecriture a-t-elle eu lieu ? L'heure relue le dit (version, auteur et instant que cet essai a poses), jamais l'absence des
                    // lignes : un autre poste a pu retirer l'une d'elles pendant ce retrait.
                    bool written;
                    HashSet<long> present;
                    try
                    {
                        using var db = _db();
                        var row = await db.LogHours.AsNoTracking().Where(h => h.Id == hourId).Select(h => new { h.Version, h.EditedBy, h.EditedAtUtc }).FirstOrDefaultAsync(CancellationToken.None);
                        written = mark is { } m && row is not null && row.Version == m.Version && row.EditedBy == m.By
                                  && row.EditedAtUtc is { } at && Math.Abs((at - m.At).TotalMilliseconds) < 1;
                        var asked = wanted.Keys.ToList();
                        present = (await db.LogEntries.AsNoTracking().Where(e => asked.Contains(e.Id)).Select(e => e.Id).ToListAsync(CancellationToken.None)).ToHashSet();
                    }
                    catch (Exception reread)
                    {
                        // Ni ecriture sure ni relecture : le poste relira l'heure, jamais « refusée ».
                        _log.LogWarning(reread, "Retrait groupé : heure {Hour:u} non relue après la panne", hourStart);
                        kept.AddRange(wanted.Keys.Select(id => Line(id, LogBulkRemoval.KeptUncertain)));
                        break;
                    }
                    if (!written && attempt == 1) continue; // rien d'ecrit par nous : rejouee une fois depuis la base relue (autre poste, verrou passager)
                    // Chaque ligne demandee est classee, meme si la panne est arrivee avant le tri (lecture de l'heure, contexte de tirage).
                    var goneIds = gone.ToDictionary(g => g.EntryId);
                    foreach (var id in wanted.Keys)
                    {
                        if (stay.FirstOrDefault(s => s.EntryId == id) is { } s) kept.Add(s);
                        else if (written && goneIds.TryGetValue(id, out var g) && !present.Contains(id)) removed.Add(g);
                        else if (!present.Contains(id)) kept.Add(Line(id, LogBulkRemoval.KeptUnknown)); // retiree par un autre poste
                        else kept.Add(Line(id, LogBulkRemoval.KeptServerError));
                    }
                    if (written)
                    {
                        try { if (await GetHourAsync(stationId, hourStart, listId, CancellationToken.None) is { } now) hours.Add(now); }
                        catch (Exception reread) { _log.LogWarning(reread, "Retrait groupé : heure {Hour:u} écrite mais non relue", hourStart); } // le poste relira
                    }
                    break;
                }
            }
        }
        // Les lignes gardees dans l'ordre de la demande : le poste les nomme comme l'operateur les a choisies.
        var order = ids.Select((id, i) => (id, i)).ToDictionary(x => x.id, x => x.i);
        removed.Sort((a, b) => order[a.EntryId].CompareTo(order[b.EntryId]));
        kept.Sort((a, b) => order[a.EntryId].CompareTo(order[b.EntryId]));
        _log.LogInformation("Retrait groupé par {By} : {Removed} ligne(s) retirée(s) dans {Hours} heure(s), {Kept} gardée(s)", editedBy ?? "opérateur", removed.Count, hours.Count, kept.Count);
        return new LogEntriesRemovalDto(hours, removed, kept);
    }

    /// <summary>Tests : appele dans la modification de chaque heure, avant le tri des lignes (dernier argument faux) puis juste avant l'ecriture (vrai) ; une exception y simule une panne.</summary>
    internal Func<DateTime, int, bool, Task>? BulkHourHook { get; set; }
}
