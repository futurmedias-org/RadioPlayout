namespace Radio.Automation;

/// <summary>
/// Retention des lignes deja passees dans la playlist d'antenne (retour d'exploitation : « j'ai la playlist depuis
/// minuit ; il faudrait juste l'heure »). La playlist vivante garde l'heure en cours : ses lignes jouees (grisees) puis les lignes
/// a venir, l'heure suivante arrivant vers H:45 par le chargeur. Les lignes jouees des heures precedentes disparaissent au passage de
/// l'heure, et le nombre de lignes jouees gardees dans l'heure est borne (memoire, etat pousse aux postes). L'as-run reste
/// l'historique : rien n'est perdu pour le reporting. Partage par le serveur et le studio local (ADR-0008).
/// </summary>
public static class PlaylistRetention
{
    /// <summary>Nombre maximal de lignes terminees gardees dans la playlist (une heure de radio en compte rarement plus de 25).</summary>
    public const int DefaultMaxPlayed = 40;

    /// <summary>Periode de la purge automatique.</summary>
    public static readonly TimeSpan Period = TimeSpan.FromMinutes(1);

    /// <summary>
    /// Debut (UTC) de l'heure locale en cours dans le fuseau donne : l'instant courant moins ce qui s'est ecoule depuis le
    /// debut de l'heure locale. Independant des heures ambigues ou inexistantes du changement d'heure (on soustrait une duree,
    /// on ne reconvertit pas une heure locale), et juste pour les fuseaux a decalage non entier (Inde : H:30 UTC).
    /// </summary>
    public static DateTime HourStartUtc(DateTime nowUtc, TimeZoneInfo timeZone)
    {
        var utc = DateTime.SpecifyKind(nowUtc, DateTimeKind.Utc);
        var local = TimeZoneInfo.ConvertTimeFromUtc(utc, timeZone);
        var sinceHour = local.TimeOfDay - TimeSpan.FromHours(local.Hour);
        return utc - sinceHour;
    }

    /// <summary>
    /// Applique la regle : retire les lignes terminees dont la fin (sinon le depart, sinon l'heure planifiee) precede
    /// <paramref name="hourStartUtc"/>, puis ne garde que les <paramref name="maxPlayed"/> dernieres lignes terminees.
    /// Une ligne terminee sans aucun horodatage est consideree ancienne. Retourne le nombre de lignes retirees.
    /// </summary>
    public static int Apply(Playlist playlist, DateTime hourStartUtc, int maxPlayed = DefaultMaxPlayed)
    {
        if (maxPlayed < 0) throw new ArgumentOutOfRangeException(nameof(maxPlayed));
        int removed = playlist.RemovePlayed(e => (EndedAt(e) ?? DateTime.MinValue) < hourStartUtc);
        // Plafond : les lignes terminees restantes, dans l'ordre de la playlist (chronologique), on ne garde que la queue.
        var extra = playlist.With(list =>
        {
            var done = list.Where(e => e.IsDone).Select(e => e.Id).ToList();
            return done.Count > maxPlayed ? done.Take(done.Count - maxPlayed).ToHashSet() : null;
        });
        if (extra is not null) removed += playlist.RemovePlayed(e => extra.Contains(e.Id));
        return removed;
    }

    /// <summary>Comme <see cref="Apply(Playlist, DateTime, int)"/>, avec l'heure courante et le fuseau de la station.</summary>
    public static int Apply(Playlist playlist, DateTime nowUtc, TimeZoneInfo timeZone, int maxPlayed = DefaultMaxPlayed)
        => Apply(playlist, HourStartUtc(nowUtc, timeZone), maxPlayed);

    private static DateTime? EndedAt(PlaylistEntry e) => e.EndedAtUtc ?? e.StartedAtUtc ?? e.ScheduledAtUtc ?? e.FixedTimeUtc;
}
