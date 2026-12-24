using Radio.Contracts;

namespace Radio.Automation.VoiceTracking;

/// <summary>Insertion d'un plan de voice track dans une playlist en memoire.</summary>
public static class PlaylistVoiceTrackExtensions
{
    /// <summary>
    /// Insere le VT juste apres l'element <paramref name="previousEntryId"/> et applique les marqueurs revises au precedent
    /// (remplace par une copie : les cues d'un PlaylistEntry sont init-only ; Id, statut et horodatages sont conserves).
    /// Une seule modification de la playlist (un seul evenement Changed). Seul un precedent encore Queued est remplace :
    /// un element Loaded est deja reference par un slot de l'AutomationEngine (PlayerItem charge avec ses anciens marqueurs,
    /// statut ecrit sur cette instance) ; le remplacer ferait diverger la playlist du slot (rejeu du precedent, auto-armement).
    /// Precedent Loaded, Playing ou deja joue : marqueurs intacts, VT insere quand meme avec une note. Un plan sans precedent
    /// (PreviousCues null : voix « avant B » ancree sur l'element qui precede B) ne touche pas a l'ancre et n'ajoute aucune note.
    /// Leve si l'ancre n'est plus dans la playlist.
    /// </summary>
    public static PlaylistEntry InsertVoiceTrack(this Playlist playlist, long previousEntryId, VoiceTrackPlanResult plan)
    {
        ArgumentNullException.ThrowIfNull(playlist);
        ArgumentNullException.ThrowIfNull(plan);

        var vt = NewEntry(playlist, plan);
        playlist.Mutate(list =>
        {
            int i = list.FindIndex(e => e.Id == previousEntryId);
            if (i < 0) throw new InvalidOperationException($"L'élément précédent (id {previousEntryId}) n'est plus dans la playlist.");

            var previous = list[i];
            if (plan.PreviousCues is { } revised)
            {
                if (previous.Status == EntryStatus.Queued)
                {
                    list[i] = CopyWith(previous, previous.Id, revised, revised.FadeOutMs ?? previous.FadeOutMs);
                }
                else
                {
                    vt.Note = AppendNote(vt.Note, previous.Status == EntryStatus.Loaded
                        ? "Précédent déjà chargé dans un lecteur : ses marqueurs n'ont pas été modifiés."
                        : "Précédent déjà lancé : ses marqueurs n'ont pas été modifiés.");
                }
            }
            list.Insert(i + 1, vt);
        });
        return vt;
    }

    /// <summary>
    /// Insere le VT juste avant l'element <paramref name="nextEntryId"/> (voix « avant B », sans precedent : le suivant part sous la
    /// voix au segue du VT, ses propres marqueurs ne changent pas). Le suivant doit encore etre en attente : deja charge dans un
    /// lecteur, lance ou joue, il ne peut plus passer apres une voix (le slot de l'automation le tient deja) : exception explicite,
    /// playlist inchangee. Leve aussi si le suivant n'est plus dans la playlist.
    /// </summary>
    public static PlaylistEntry InsertVoiceTrackBefore(this Playlist playlist, long nextEntryId, VoiceTrackPlanResult plan)
    {
        ArgumentNullException.ThrowIfNull(playlist);
        ArgumentNullException.ThrowIfNull(plan);

        var vt = NewEntry(playlist, plan);
        playlist.Mutate(list =>
        {
            int i = list.FindIndex(e => e.Id == nextEntryId);
            if (i < 0) throw new InvalidOperationException($"L'élément suivant (id {nextEntryId}) n'est plus dans la playlist.");
            var next = list[i];
            if (next.Status != EntryStatus.Queued)
                throw new InvalidOperationException($"« {next.Title} » est déjà {(next.Status == EntryStatus.Loaded ? "chargé dans un lecteur" : "lancé")} : le voice track ne peut plus passer avant lui.");
            list.Insert(i, vt);
        });
        return vt;
    }

    private static PlaylistEntry NewEntry(Playlist playlist, VoiceTrackPlanResult plan)
    {
        var source = plan.VoiceTrack;
        long id = source.Id != 0 ? source.Id : playlist.NewId();
        var vt = CopyWith(source, id, source.Cues, source.FadeOutMs);
        vt.Status = EntryStatus.Queued;
        return vt;
    }

    // Copie complete : l'origine (log, insertion a la main), l'heure de log, l'ecran et la voix posee pendant la ligne survivent a la revision
    // des marqueurs (avant le 2026-10-01 elles etaient perdues : un precedent issu du log devenait « autre »).
    private static PlaylistEntry CopyWith(PlaylistEntry e, long id, CuePointsDto cues, int fadeOutMs) => new()
    {
        Id = id,
        MediaItemId = e.MediaItemId,
        Kind = e.Kind,
        Title = e.Title,
        Artist = e.Artist,
        FilePath = e.FilePath,
        DurationMs = e.DurationMs,
        Cues = cues,
        Timing = e.Timing,
        FixedTimeUtc = e.FixedTimeUtc,
        FadeOutMs = fadeOutMs,
        Status = e.Status,
        ScheduledAtUtc = e.ScheduledAtUtc,
        StartedAtUtc = e.StartedAtUtc,
        EndedAtUtc = e.EndedAtUtc,
        Note = e.Note,
        Origin = e.Origin,
        LogHourUtc = e.LogHourUtc,
        Screen = e.Screen,
        Overlay = e.Overlay,
        Duck = e.Duck,
    };

    private static string AppendNote(string? existing, string note) => string.IsNullOrEmpty(existing) ? note : existing + " " + note;
}
