using Radio.Contracts;

namespace Radio.Automation;

/// <summary>Geste d'operateur sur une ligne de la playlist d'antenne, en direct. Skip : « sauter le suivant » (le moteur le marque saute).</summary>
public enum PlaylistEdit { Remove, Move, MakeNext, Skip }

/// <summary>
/// Etat de l'antenne au moment du geste (<see cref="AutomationEngine.EditContext"/>) :
/// <paramref name="OnAirRemaining"/> = temps avant le depart du suivant de la ligne a l'antenne (zero quand l'AUTO lance le suivant tout de
/// suite), null si rien ne part tout seul ; <paramref name="AutoChain"/> = le suivant part tout seul (AUTO lancee, pas en pause) ;
/// <paramref name="IsCommitted"/> = ligne deja engagee par le moteur (<see cref="AutomationEngine.IsCommitted"/>), null = aucune ;
/// <paramref name="HardTimesFire"/> = le moteur tirera les heures fixes (AUTO, ou ASSIST si l'option le dit, une fois l'antenne lancee) ; obligatoire : un
/// appelant qui l'oublierait desactiverait sans le voir les gardes des heures fixes.
/// </summary>
public sealed record PlaylistEditContext(DateTime NowUtc, TimeSpan? OnAirRemaining, bool AutoChain, bool HardTimesFire, Func<long, bool>? IsCommitted = null)
{
    /// <summary>Rien a l'antenne, rien d'engage, aucune heure fixe tiree : seules les regles de la liste s'appliquent (heure fixe, ecran).</summary>
    public static PlaylistEditContext Idle(DateTime nowUtc) => new(nowUtc, null, AutoChain: false, HardTimesFire: false);
}

/// <summary>
/// Verdict d'un geste : <see cref="Refusal"/> = phrase d'operateur (null = permis) ; <see cref="Index"/> = index de destination dans la liste
/// sans la ligne deplacee (comme <see cref="Playlist.Move"/>), eventuellement ramene au bord d'un ecran (<see cref="Snapped"/>, nom de
/// l'ecran). Pour un retrait ou un saut, <see cref="Index"/> vaut -1.
/// </summary>
/// <para><see cref="Moved"/> (insertion seulement) : phrase d'operateur quand l'index demande a ete recale, null sinon.</para>
public readonly record struct PlaylistEditVerdict(string? Refusal, int Index, string? Snapped, string? Moved = null)
{
    public bool Allowed => Refusal is null;
}

/// <summary>
/// Gardes de l'edition en direct de la playlist d'antenne (complement ADR-0008 du 2026-11-15). Regle sans etat :
/// le serveur l'applique aux commandes de la telecommande (<c>AirCommands</c>), le poste a son studio local (<c>LocalAirController</c>).
/// Partage par le serveur et le poste : il ne depend que de <see cref="Playlist"/>, <see cref="PlaylistEntry"/> et
/// du contrat.
/// <list type="number">
/// <item>Une ligne engagee par le moteur (deja partie, armee sur un player en fondu ou a quelques millisecondes de son enchainement), ou dont
/// le depart estime tombe dans moins de <see cref="ImminentGuard"/>, ne se retire, ne se saute ni ne se deplace, et rien ne passe plus
/// devant elle.</item>
/// <item>Une ligne a heure fixe (si le moteur tire les heures fixes) ou souple (si le moteur enchaine tout seul) ne se deplace pas : son
/// heure decide de sa place.</item>
/// <item>Un deplacement qui tomberait au milieu d'un ecran (lignes consecutives du meme <see cref="PlaylistEntry.Screen"/>) est ramene au bord
/// de l'ecran : avant lui en remontant, apres lui en descendant. Recalage, pas refus.</item>
/// <item>Rien ne se glisse juste devant une heure fixe qui part dans moins de <see cref="HardGuard"/>.</item>
/// <item>Insertion d'un operateur (<see cref="EvaluateInsert"/>) : memes gardes, mais l'index est recale vers la fin (apres la ligne qui part,
/// apres l'ecran, apres l'heure fixe imminente) au lieu d'un refus.</item>
/// <item>Voice track pose entre deux lignes (<see cref="BoundInsertRefusal"/>) : memes gardes que l'insertion, mais refus au lieu d'un
/// recalage (la voix est liee a sa voisine).</item>
/// </list>
/// Une heure fixe ne compte que si le moteur la tirera vraiment (<see cref="PlaylistEditContext.HardTimesFire"/>) et qu'elle n'est pas
/// depassee au-dela de sa tolerance (sa duree, au moins 1 s : le moteur la saute alors). Une ligne « Commande » ne prend jamais l'antenne :
/// elle ne decale pas l'estimation de la suite et ne fait pas barriere.
/// </summary>
public static class PlaylistEditRules
{
    /// <summary>Une ligne qui doit partir dans moins de ce delai ne bouge plus (meme garde que « Régénérer la suite »).</summary>
    public static readonly TimeSpan ImminentGuard = LoadedHourRegeneration.ImminentGuard;

    /// <summary>Rien ne se glisse juste devant une heure fixe qui part dans moins de ce delai (meme garde que « Régénérer la suite »).</summary>
    public static readonly TimeSpan HardGuard = TimeSpan.FromSeconds(45);

    /// <summary>Retard tolere d'une heure fixe avant que le moteur la saute (FireHard) : sa duree, au moins 1 s.</summary>
    private static readonly TimeSpan MinLateGrace = TimeSpan.FromSeconds(1);

    /// <summary>Phrase d'une ligne inconnue ou deja partie (celle des commandes d'antenne d'avant les gardes).</summary>
    public const string Gone = "élément introuvable ou déjà joué";

    /// <summary>Raison du refus en francais, ou null si le geste est permis. Pour un deplacement, voir <see cref="Evaluate"/> (recalage).</summary>
    public static string? Refusal(IReadOnlyList<PlaylistEntry> list, long entryId, PlaylistEdit edit, PlaylistEditContext ctx, int toIndex = 0)
        => Evaluate(list, entryId, edit, ctx, toIndex).Refusal;

    /// <summary>
    /// Juge puis applique, sous le verrou de la playlist (aucune autre modification ne s'intercale) : retrait, deplacement ou « jouer ensuite »
    /// a l'index juge. Une ligne inconnue ou deja partie est refusee avec <see cref="Gone"/>. <see cref="PlaylistEdit.Skip"/> est seulement
    /// juge (le saut passe par le moteur).
    /// </summary>
    public static PlaylistEditVerdict Apply(Playlist playlist, long entryId, PlaylistEdit edit, PlaylistEditContext ctx, int toIndex = 0)
    {
        var verdict = playlist.With(list =>
        {
            int at = list.FindIndex(e => e.Id == entryId);
            if (at < 0 || !list[at].IsPending) return new PlaylistEditVerdict(Gone, -1, null);
            var v = Evaluate(list, entryId, edit, ctx, toIndex);
            if (!v.Allowed || edit == PlaylistEdit.Skip) return v;
            var e = list[at];
            list.RemoveAt(at);
            if (edit != PlaylistEdit.Remove) list.Insert(v.Index, e);
            return v;
        });
        if (verdict.Allowed && edit != PlaylistEdit.Skip) playlist.Mutate(_ => { }); // version et evenement Changed, hors verrou
        return verdict;
    }

    /// <summary>
    /// Insertion d'un operateur (complement ADR-0008 du 2026-11-15, gardes de l'insertion) : l'index d'insertion est juge et la ligne inseree
    /// sous le verrou de la playlist (<see cref="Playlist.InsertAt"/>). Jamais de refus : l'index est recale (voir <see cref="EvaluateInsert"/>).
    /// Retourne le verdict et la ligne inseree (identifiant attribue).
    /// </summary>
    public static (PlaylistEditVerdict Verdict, PlaylistEntry Inserted) ApplyInsert(Playlist playlist, PlaylistEntry entry, int toIndex, PlaylistEditContext ctx)
        => ApplyInsert(playlist, entry, _ => toIndex, ctx);

    /// <summary>Comme ci-dessus, l'index demande calcule sur la liste sous le verrou (position « en tête », « ensuite », « à la fin »).</summary>
    public static (PlaylistEditVerdict Verdict, PlaylistEntry Inserted) ApplyInsert(Playlist playlist, PlaylistEntry entry, Func<IReadOnlyList<PlaylistEntry>, int> toIndex, PlaylistEditContext ctx)
    {
        PlaylistEditVerdict verdict = default;
        var inserted = playlist.InsertAt(entry, list => (verdict = EvaluateInsert(list, toIndex(list), ctx)).Index)!;
        return (verdict, inserted);
    }

    /// <summary>
    /// Ou inserer une ligne a l'index <paramref name="toIndex"/> (compte dans la liste entiere, comme <see cref="Playlist.Insert"/>) :
    /// jamais avant la premiere ligne en attente, puis recale vers la fin, jusqu'a ce que plus rien ne bouge :
    /// <list type="bullet">
    /// <item>juste apres la derniere ligne engagee ou qui part dans moins de 20 s situee a l'index ou apres (rien ne s'insere devant elle) ;</item>
    /// <item>apres l'ecran quand l'index tombe au milieu d'un ecran (un ecran ne se coupe pas ; a son debut, l'index ne bouge pas) ;</item>
    /// <item>juste apres une heure fixe tiree qui part dans moins de 45 s quand l'index tombe juste devant elle.</item>
    /// </list>
    /// Chaque recalage ne fait qu'avancer l'index : la ligne inseree passe apres ce qui part, jamais devant, et rien de ce qui etait la ne
    /// bouge. Le verdict n'est jamais un refus ; <see cref="PlaylistEditVerdict.Moved"/> dit le dernier recalage.
    /// </summary>
    public static PlaylistEditVerdict EvaluateInsert(IReadOnlyList<PlaylistEntry> list, int toIndex, PlaylistEditContext ctx)
    {
        int firstPending = -1;
        for (int i = 0; i < list.Count; i++) if (list[i].IsPending) { firstPending = i; break; }
        if (firstPending < 0) firstPending = list.Count;
        int dest = Math.Clamp(toIndex, firstPending, list.Count);
        var starts = EstimatedStarts(list, ctx);
        string? moved = null, snapped = null;
        bool again = true;
        while (again)
        {
            again = false;
            // Rien devant une ligne qui part : juste apres la derniere ligne protegee a l'index ou apres.
            for (int i = list.Count - 1; i >= dest; i--)
            {
                if (!list[i].IsPending || Protected(list[i], starts, ctx) is not { } why) continue;
                dest = i + 1;
                moved = $"placé après « {list[i].Title} », qui {why}";
                again = true;
                break;
            }
            // Ecran : jamais au milieu, apres lui.
            if (dest > 0 && dest < list.Count && list[dest - 1].Screen is { } screen && list[dest].Screen == screen)
            {
                while (dest < list.Count && list[dest].Screen == screen) dest++;
                moved = $"placé après l'écran « {screen} » : un écran ne se coupe pas";
                snapped = screen;
                again = true;
            }
            // Heure fixe imminente juste apres l'index (une commande ne compte pas) : apres elle.
            for (int i = dest; i < list.Count; i++)
            {
                var x = list[i];
                if (!x.IsPending || x.IsCommand) continue;
                if (x is { Timing: EntryTiming.Hard, HardStartUtc: { } hard } && Fires(x, hard, ctx) && hard - ctx.NowUtc < HardGuard)
                {
                    dest = i + 1;
                    moved = $"placé après l'heure fixe « {x.Title} », qui part dans moins de {(int)HardGuard.TotalSeconds} secondes";
                    again = true;
                }
                break;
            }
        }
        return new(null, dest, snapped, moved);
    }

    /// <summary>
    /// Voice track pose par un operateur entre deux lignes (complement ADR-0008 du 2026-11-16) : la voix est liee a sa voisine, elle ne se
    /// recale pas comme une insertion, elle est refusee la ou une insertion serait recalee. Raison en francais, ou null si la voix peut etre
    /// posee a l'index <paramref name="toIndex"/> (compte dans la liste entiere, comme <see cref="Playlist.Insert"/>) :
    /// <list type="bullet">
    /// <item>jamais avant la premiere ligne en attente (la voisine est deja passee) ;</item>
    /// <item>jamais devant une ligne engagee ou qui part dans moins de 20 s ;</item>
    /// <item>jamais au milieu d'un ecran ;</item>
    /// <item>jamais juste devant une heure fixe tiree qui part dans moins de 45 s.</item>
    /// </list>
    /// </summary>
    public static string? BoundInsertRefusal(IReadOnlyList<PlaylistEntry> list, int toIndex, PlaylistEditContext ctx)
    {
        int firstPending = -1;
        for (int i = 0; i < list.Count; i++) if (list[i].IsPending) { firstPending = i; break; }
        if (firstPending < 0) firstPending = list.Count;
        if (toIndex < firstPending) return "La ligne voisine est déjà passée : le voice track ne peut plus être posé là.";
        int dest = Math.Min(toIndex, list.Count);
        var starts = EstimatedStarts(list, ctx);
        for (int i = dest; i < list.Count; i++)
            if (list[i].IsPending && Protected(list[i], starts, ctx) is { } why)
                return $"« {list[i].Title} » {why} : plus rien ne peut passer avant lui, le voice track n'est pas posé.";
        if (dest > 0 && dest < list.Count && list[dest - 1].Screen is { } screen && list[dest].Screen == screen)
            return $"Le voice track tomberait au milieu de l'écran « {screen} » : un écran ne se coupe pas.";
        for (int i = dest; i < list.Count; i++)
        {
            var x = list[i];
            if (!x.IsPending || x.IsCommand) continue;
            if (x is { Timing: EntryTiming.Hard, HardStartUtc: { } hard } && Fires(x, hard, ctx) && hard - ctx.NowUtc < HardGuard)
                return $"L'heure fixe « {x.Title} » part dans moins de {(int)HardGuard.TotalSeconds} secondes : plus rien ne peut se glisser juste avant elle.";
            break;
        }
        return null;
    }

    /// <summary>
    /// Juge un geste sur la ligne <paramref name="entryId"/>. <paramref name="toIndex"/> (deplacement seulement) : index voulu dans la liste
    /// sans la ligne deplacee, comme <see cref="Playlist.Move"/>. Une ligne inconnue ou deja terminee n'est pas jugee (verdict permis).
    /// </summary>
    public static PlaylistEditVerdict Evaluate(IReadOnlyList<PlaylistEntry> list, long entryId, PlaylistEdit edit, PlaylistEditContext ctx, int toIndex = 0)
    {
        int at = -1;
        for (int i = 0; i < list.Count; i++) if (list[i].Id == entryId) { at = i; break; }
        if (at < 0 || !list[at].IsPending) return new(null, toIndex, null);
        var entry = list[at];
        var starts = EstimatedStarts(list, ctx);
        bool moves = edit is PlaylistEdit.Move or PlaylistEdit.MakeNext;

        // Liste sans la ligne deplacee : les index de Playlist.Move y sont comptes.
        var rest = new List<PlaylistEntry>(list.Count - 1);
        for (int i = 0; i < list.Count; i++) if (i != at) rest.Add(list[i]);
        int firstPending = rest.FindIndex(x => x.IsPending);
        if (firstPending < 0) firstPending = rest.Count;
        int dest = edit == PlaylistEdit.MakeNext ? firstPending : Math.Clamp(toIndex, firstPending, rest.Count);
        if (moves && dest == at) return new(null, dest, null); // deja a sa place : rien ne bouge, rien a refuser

        if (Protected(entry, starts, ctx) is { } why)
        {
            string verb = edit switch { PlaylistEdit.Remove => "retiré", PlaylistEdit.Skip => "sauté", _ => "déplacé" };
            return new($"« {entry.Title} » {why} : il ne peut plus être {verb}.", -1, null);
        }
        if (!moves) return new(null, -1, null);

        // Heure fixe tiree par le moteur (sinon, en LIVE ou en ASSIST sans tir, « Jouer ensuite » un top puis PLAY NEXT reste le geste
        // habituel) ; heure souple seulement si le moteur enchaine tout seul.
        if (entry.FixedTimeUtc is not null && (entry.Timing == EntryTiming.Hard && ctx.HardTimesFire || entry.Timing == EntryTiming.Soft && ctx.AutoChain))
            return new($"« {entry.Title} » est calé à heure {(entry.Timing == EntryTiming.Hard ? "fixe" : "souple")} : c'est son heure qui décide de sa place, il ne se déplace pas.", -1, null);

        // Ecran : jamais au milieu, ramene au bord (avant en remontant, apres en descendant ; apres si le debut de l'ecran est deja passe).
        string? snapped = null;
        if (dest > 0 && dest < rest.Count && rest[dest - 1].Screen is { } screen && rest[dest].Screen == screen && entry.Screen != screen)
        {
            int start = dest, end = dest;
            while (start > 0 && rest[start - 1].Screen == screen) start--;
            while (end < rest.Count && rest[end].Screen == screen) end++;
            dest = dest <= at && start >= firstPending ? start : end;
            snapped = screen;
        }

        // Rien ne passe devant une ligne engagee ou qui part dans moins de 20 s.
        for (int i = dest; i < rest.Count; i++)
        {
            if (!rest[i].IsPending) continue;
            if (Protected(rest[i], starts, ctx) is { } before)
                return new($"« {rest[i].Title} » {before} : plus rien ne peut passer avant lui.", -1, null);
        }

        // Rien ne se glisse juste devant une heure fixe imminente (entre elle et la ligne qui la precede ; une commande ne compte pas).
        PlaylistEntry? following = null;
        for (int i = dest; i < rest.Count && following is null; i++) if (rest[i].IsPending && !rest[i].IsCommand) following = rest[i];
        if (following is { Timing: EntryTiming.Hard, HardStartUtc: { } hard } && Fires(following, hard, ctx) && hard - ctx.NowUtc < HardGuard)
            return new($"L'heure fixe « {following.Title} » part dans moins de {(int)HardGuard.TotalSeconds} secondes : plus rien ne peut se glisser juste avant elle.", -1, null);

        return new(null, dest, snapped);
    }

    /// <summary>Motif qui protege une ligne en attente (« est déjà en train de partir… », « part dans moins de 20 secondes »), sinon null.</summary>
    private static string? Protected(PlaylistEntry e, Dictionary<long, DateTime> starts, PlaylistEditContext ctx)
    {
        if (ctx.IsCommitted?.Invoke(e.Id) == true) return "est déjà en train de partir à l'antenne";
        if (starts.TryGetValue(e.Id, out var s) && s - ctx.NowUtc < ImminentGuard) return $"part dans moins de {(int)ImminentGuard.TotalSeconds} secondes";
        return null;
    }

    /// <summary>Vrai si le moteur tirera cette heure fixe : heures fixes actives, et pas depassee au-dela de sa tolerance (sinon il la saute).</summary>
    private static bool Fires(PlaylistEntry e, DateTime hardStart, PlaylistEditContext ctx)
    {
        if (!ctx.HardTimesFire) return false;
        var grace = e.AirLength > MinLateGrace ? e.AirLength : MinLateGrace;
        return ctx.NowUtc - hardStart <= grace;
    }

    /// <summary>
    /// Depart estime des lignes en attente : enchainement depuis la fin de la ligne a l'antenne en AUTO (temps d'antenne de chaque ligne),
    /// heure fixe a son heure quand le moteur la tirera (sautee si elle est trop depassee, ligne ordinaire si les heures fixes ne sont pas
    /// tirees), heure souple au plus tot a son heure. Une commande n'a pas de depart estime et ne decale pas la suite.
    /// </summary>
    private static Dictionary<long, DateTime> EstimatedStarts(IReadOnlyList<PlaylistEntry> list, PlaylistEditContext ctx)
    {
        var starts = new Dictionary<long, DateTime>();
        DateTime? t = ctx.AutoChain && ctx.OnAirRemaining is { } r ? ctx.NowUtc + r : null;
        foreach (var e in list)
        {
            // Une commande ne prend jamais l'antenne : aucun depart a proteger, la suite garde son heure (a heure fixe, elle est executee a
            // son heure ou qu'elle soit dans la liste).
            if (!e.IsPending || e.IsCommand) continue;
            bool hard = e.Timing == EntryTiming.Hard && e.HardStartUtc is not null;
            if (hard && ctx.HardTimesFire && !Fires(e, e.HardStartUtc!.Value, ctx)) continue; // trop en retard : le moteur la saute
            DateTime? start = e.Timing switch
            {
                EntryTiming.Hard when hard && ctx.HardTimesFire => e.HardStartUtc,
                EntryTiming.Soft when e.FixedTimeUtc is { } s => t is { } x ? (x > s ? x : s) : null,
                _ => t,
            };
            if (start is { } st) starts[e.Id] = st;
            t = start is { } go && ctx.AutoChain ? go + e.AirLength : null;
        }
        return starts;
    }
}
