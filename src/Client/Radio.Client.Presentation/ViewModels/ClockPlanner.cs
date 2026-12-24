using System.Globalization;
using Radio.Client.Presentation.Services;
using Radio.Contracts;

namespace Radio.Client.Presentation.ViewModels;

/// <summary>
/// Nature d'un creneau d'horloge : libelle, abrege, cle de pinceau du theme et explication en francais (menu d'ajout, pastilles, infobulles).
/// <paramref name="Unavailable"/> : pourquoi la nature ne peut pas etre choisie avec ce serveur (entree grisee, cette phrase en infobulle) ; null :
/// disponible.
/// </summary>
public sealed record ClockKindInfo(ClockSlotKind Kind, string Label, string Short, string BrushKey, string Help, string? Unavailable = null)
{
    public bool IsAvailable => Unavailable is null;
    /// <summary>Infobulle de l'entree : la raison quand elle est grisee, sinon l'explication.</summary>
    public string Tip => Unavailable ?? Help;
}

/// <summary>
/// Compteur de temps d'une horloge (comme l'editeur de modeles d'heure de mAirList) : chaque creneau recoit une duree planifiee
/// (element fixe : sa duree ; tirage : moyenne de la categorie, sinon 3:30 ; remplissage : jusqu'a sa borne ; spots : 30 s par spot ;
/// creneau Ecran (liste separee) : la duree cible de l'ecran, sinon 1:30 ;
/// extraits : 8 s par titre), les reperes et les heures fixes / souples deplacent le curseur (trou ou debordement ecrit), et le total
/// se compare a la cible (60 min pour la liste principale, la duree cible de la liste pour un ecran). Pur et sans framework d'interface : testable.
/// Tous les temps ecrits passent par <see cref="TimeText"/> (regle T2) : une position dans l'heure s'ecrit comme une duree depuis le top
/// (« 0:00 », « 15:00 », « 1:00:00 » pour la fin de l'heure).
/// </summary>
public static class ClockPlanner
{
    public const int HourMs = 3_600_000;
    /// <summary>Tirage sans moyenne connue : 3:30.</summary>
    public const int DefaultPickMs = 210_000;
    /// <summary>Element fixe dont la duree n'est pas connue du client (pas de mediatheque) : 30 s.</summary>
    public const int DefaultItemMs = 30_000;
    public const int SpotMs = 30_000;
    public const int DefaultSpots = 4;
    /// <summary>8 s par titre annonce, 3 titres par defaut.</summary>
    public const int HookMs = 8_000;
    public const int DefaultHooks = 3;
    /// <summary>Bloc de sequence dont la sequence n'est pas connue (celle de la grille) : 3 titres.</summary>
    public const int DefaultTemplateItems = 3;
    /// <summary>Tolerance du generateur (regle « tolérance 30 s »).</summary>
    public const int ToleranceMs = 30_000;

    /// <summary>
    /// Les neuf natures de creneau (refonte 2026-10, lot C) : nom et abrege du glossaire (<see cref="Wording.SlotKindName"/>,
    /// <see cref="Wording.SlotKindShort"/>) et une couleur par nature, sans doublon (regle T11) : titre tire bleu (musique), element
    /// fixe or (jingle), bloc de sequence violet, repere ambre (comme ses traits sur la vue de l'heure), remplissage turquoise, spots
    /// bleu clair, extraits a venir gris, ecran rose (pub, comme la bande « ÉCRAN PUB H15 » du LOG) ; depuis le contrat 1.13, voice track
    /// sarcelle (le violet des voix est deja celui du bloc de sequence).
    /// </summary>
    public static readonly IReadOnlyList<ClockKindInfo> Kinds = new[]
    {
        Kind(ClockSlotKind.Pick, "Brush.Type.Music",
            "Un titre choisi dans une catégorie selon les règles de rotation. Durée estimée : moyenne de la catégorie, sinon 3:30."),
        Kind(ClockSlotKind.Item, "Brush.Type.Jingle",
            "Un élément précis de la médiathèque (jingle, indicatif, habillage, flash). Sa durée réelle compte dans l'heure."),
        Kind(ClockSlotKind.Template, "Brush.Mode.Assist",
            "Les catégories du bloc n de la séquence musicale de l'heure (celle de la grille, ou une séquence imposée ici), dans l'ordre, une fois."),
        Kind(ClockSlotKind.Marker, "Brush.Alert",
            "Donne une heure à l'élément suivant : fixe (coupe ce qui précède) ou souple (attend la fin du titre en cours), à l'heure indiquée depuis le top."),
        Kind(ClockSlotKind.Fill, "Brush.Mode.Live",
            "Titres tirés en boucle (catégorie, ou bloc de séquence) jusqu'à la borne « jusqu'à », sinon jusqu'au prochain repère, sinon la fin de l'heure. « Au plus » plafonne le nombre de titres."),
        Kind(ClockSlotKind.AdBreak, "Brush.Info",
            "Les spots réservés par les campagnes pour cette liste, ce jour et cette heure, par priorité décroissante. « Au plus » plafonne le nombre de spots ; estimation 30 s par spot."),
        Kind(ClockSlotKind.AutoHook, "Brush.Type.Bed",
            "Montage des extraits des n prochains titres (3 par défaut, 8 s chacun), rendu par l'automation au préchargement. Le libellé est le titre affiché à l'antenne."),
        Kind(ClockSlotKind.ListInsert, "Brush.Type.Ad",
            "Les lignes de l'écran choisi (Écran pub H15, H45…), généré avec la journée, recopiées ici dans l'heure et groupées sous son nom. Enchaîné : il suit le bloc précédent ; à heure fixe : il part à l'heure dite. Son événement ne l'insère plus une seconde fois. Estimation : durée cible de l'écran."),
        Kind(ClockSlotKind.VoiceTrack, "Brush.Type.News",
            "La place d'une voix enregistrée à l'avance (Programmation › VOICE TRACK), avec sa durée prévue, réservée dans l'heure (20 s par défaut, de 1 s à 10 min). Encore vide quand l'heure est chargée à l'antenne, elle est retirée : une voix manquante ne passe jamais. Liste principale seulement."),
    };

    private static ClockKindInfo Kind(ClockSlotKind kind, string brushKey, string help)
        => new(kind, Wording.SlotKindName(kind), Wording.SlotKindShort(kind), brushKey, help);

    /// <summary>
    /// Creneau « Condition » (contrat 1.30) : hors de <see cref="Kinds"/> (que l'ancien client Windows lie et dont il epingle le compte), il
    /// n'est propose que par <see cref="KindsFor"/>, grise face a un serveur plus ancien. Teinte du mode AUTO, la seule libre parmi les natures.
    /// </summary>
    public static readonly ClockKindInfo Condition = Kind(ClockSlotKind.Condition, "Brush.Mode.Auto",
        "Selon le jour et l'heure, à la minute : le premier cas qui correspond gagne, sinon « Sinon ». Un cas donne un élément fixe, un titre tiré ou rien. "
        + "Jugé à sa position prévue dans l'horloge : une heure souple le juge à sa propre minute.");

    /// <summary>
    /// Les natures proposees par l'editeur (liste du volet, menu d'ajout) : les neuf, puis « Condition », grisee avec sa raison si le serveur ne la
    /// connait pas (<see cref="ClockConditions.TooOldServer"/>) ou si l'horloge est celle d'un ecran (<see cref="ClockConditions.MainListOnly"/>).
    /// </summary>
    public static IReadOnlyList<ClockKindInfo> KindsFor(bool supportsConditions, bool mainList = true)
        => Kinds.Append(!supportsConditions ? Condition with { Unavailable = ClockConditions.TooOldServer }
            : !mainList ? Condition with { Unavailable = ClockConditions.MainListOnly } : Condition).ToList();

    /// <summary>Nature que ce poste ne connait pas (venue d'un serveur plus recent) : lue telle quelle, jamais modifiee ni enregistree.</summary>
    public static bool IsNewer(ClockSlotKind kind) => kind < ClockSlotKind.Pick || kind > ClockSlotKind.Condition;

    /// <summary>Texte d'un creneau d'une nature plus recente que ce poste.</summary>
    public const string NewerKindHelp = "Ce créneau vient d'une version plus récente du serveur : ce poste ne sait ni le lire ni l'enregistrer. Mettez ce poste à jour pour modifier cette horloge.";

    public static ClockKindInfo Info(ClockSlotKind kind)
        => Kinds.FirstOrDefault(k => k.Kind == kind) ?? (kind == ClockSlotKind.Condition ? Condition
            : new ClockKindInfo(kind, "Créneau d'un type plus récent", "Récent", "Brush.Text.Secondary", NewerKindHelp));

    /// <summary>Choix de timing d'un creneau : 0 enchaine, 1 heure fixe, 2 heure souple.</summary>
    public sealed record TimingChoice(int Value, string Label, string Help);
    public static readonly IReadOnlyList<TimingChoice> Timings = new[]
    {
        new TimingChoice(0, "Enchaîné", "Part à la fin de l'élément précédent."),
        new TimingChoice(1, "Heure fixe", "Part exactement à l'heure dite : ce qui précède est coupé (fondu)."),
        new TimingChoice(2, "Heure souple", "Part au plus tôt à l'heure dite : attend la fin du titre en cours."),
    };
    /// <summary>Lettre du timing sur la vue de l'heure (H fixe, S souple), toujours doublee du mot en infobulle.</summary>
    public static string TimingLetter(int timing) => timing switch { 1 => "H", 2 => "S", _ => "" };
    /// <summary>Mot du timing dans une liste ou une phrase : « fixe », « souple », rien pour un creneau enchaine.</summary>
    public static string TimingWord(int timing) => timing switch { 1 => "fixe", 2 => "souple", _ => "" };

    /// <summary>Palette de couleurs d'horloge proposee en un clic (les valeurs restent libres dans le champ texte).</summary>
    public static readonly IReadOnlyList<string> Palette = new[] { "#4A90E2", "#E8A33D", "#6C5CE7", "#2ECC71", "#E74C3C", "#12A5A0", "#D95F8B", "#C9A227", "#7A8A99", "#8E5BD9", "#00A3E0", "#38B2AC" };

    public enum SegmentType { Slot, Marker, Gap, Overrun }

    /// <summary>Un segment de la vue de l'heure : un creneau, un repere (hauteur nulle), un trou ou un debordement avant une heure fixe.</summary>
    public sealed record Segment(SegmentType Type, int SlotIndex, ClockSlotKind Kind, int StartMs, int EndMs, string Label, string? ColorHex, string BrushKey, bool IsEstimated, int Timing)
    {
        public int LengthMs => Math.Max(0, EndMs - StartMs);
        public string Tooltip => Type switch
        {
            SegmentType.Gap => $"Trou de {Time(LengthMs)} avant {Time(EndMs)} : rien n'est planifié, l'antenne attendrait en silence (ou le générateur signale un trou).",
            SegmentType.Overrun => $"Débordement de {Time(LengthMs)} : ce qui précède dépasse l'heure fixe {Time(StartMs)} et sera coupé.",
            SegmentType.Marker => $"Repère {(Timing == 2 ? "souple" : "fixe")} à {Time(StartMs)}",
            _ => $"{SlotIndex + 1} · {Label} · {Time(StartMs)} → {Time(EndMs)} ({(IsEstimated ? "≈ " : "")}{Time(LengthMs)})",
        };
    }

    /// <summary>Resultat par creneau : debut, fin, duree estimee ou reelle, ecart au repere (trou > 0, debordement &lt; 0).</summary>
    public readonly record struct SlotPlan(int StartMs, int EndMs, bool IsEstimated, int GapMs)
    {
        public int LengthMs => Math.Max(0, EndMs - StartMs);
    }

    public sealed record Plan(IReadOnlyList<Segment> Segments, IReadOnlyList<SlotPlan> Slots, int PlannedMs, int TargetMs)
    {
        public static readonly Plan Empty = new(Array.Empty<Segment>(), Array.Empty<SlotPlan>(), 0, HourMs);
        public bool HasTarget => TargetMs > 0;
        public int DeltaMs => PlannedMs - TargetMs;
        public bool IsOver => HasTarget && DeltaMs > ToleranceMs;
        public bool IsUnder => HasTarget && DeltaMs < -ToleranceMs;
        public bool IsOnTime => HasTarget && !IsOver && !IsUnder;
        public bool HasEstimates => Segments.Any(s => s.IsEstimated);
        /// <summary>Total et ecart signe : « 1:00:00 · écart +0:00 », « 20:00 · écart −40:00 » ; sans cible « 2:30 planifié (écran sans durée cible) ».</summary>
        public string BalanceText => !HasTarget ? $"{Time(PlannedMs)} planifié (écran sans durée cible)" : $"{Time(PlannedMs)} · écart {TimeText.Signed(DeltaMs)}";
        /// <summary>Etat (badge, toujours ecrit) : À L'HEURE, MANQUE, DÉBORDE, SANS CIBLE.</summary>
        public string StateLabel => !HasTarget ? "SANS CIBLE" : IsOver ? "DÉBORDE" : IsUnder ? "MANQUE" : "À L'HEURE";
        /// <summary>Etat avec la valeur qui pose probleme : « MANQUE 1:30 », « DÉBORDE 1:40 », sinon l'etat seul.</summary>
        public string StateText => IsOver ? $"DÉBORDE {Time(DeltaMs)}" : IsUnder ? $"MANQUE {Time(-DeltaMs)}" : StateLabel;
    }

    /// <summary>Ce que le client sait en plus des creneaux : durees d'elements fixes, moyennes de categories, couleurs, taille des blocs de sequence.</summary>
    public sealed class Context
    {
        public Func<long, int?>? ItemDuration { get; init; }
        public Func<long, string?>? ItemTitle { get; init; }
        public Func<int, int?>? CategoryAverage { get; init; }
        public Func<int, string?>? CategoryCode { get; init; }
        public Func<int, string?>? CategoryColor { get; init; }
        public Func<int, string?>? TemplateCode { get; init; }
        /// <summary>(sequence, bloc) → nombre de categories du bloc ; null si la sequence n'est pas connue.</summary>
        public Func<int, int, int?>? TemplateBlockCount { get; init; }
        /// <summary>Liste d'ecran → (nom, duree cible) pour un creneau Ecran ; null si la liste n'est pas connue.</summary>
        public Func<int, (string Name, int? TargetMs)?>? ScreenList { get; init; }
        /// <summary>
        /// Creneaux Condition (contrat 1.30) : debut, en heure locale de la station, de l'heure pour laquelle le compteur les juge (apercu de
        /// l'editeur : un jour et une heure) ; null : chacun est compte avec son cas « Sinon ».
        /// </summary>
        public DateTime? ConditionHour { get; init; }
    }

    /// <summary>Jugement d'un creneau Condition pour l'heure d'apercu : position jugee (ms depuis le top) et cas retenu (-1 : aucun).</summary>
    public readonly record struct ConditionVerdict(int OffsetMs, int Branch);

    /// <summary>
    /// Juge les creneaux Condition de l'horloge (<paramref name="ordered"/>, dans l'ordre) comme le serveur : position prevue de chaque creneau
    /// (<see cref="ClockConditions.JudgedOffsetsMs"/>, sur la cible de la liste, a defaut l'heure), puis premier cas qui couvre l'instant
    /// <paramref name="hour"/> + position (<see cref="ClockConditions.Match"/>). Sans heure : le dernier cas (« Sinon »). Null pour les autres natures.
    /// </summary>
    public static ConditionVerdict?[] Judge(IReadOnlyList<ClockSlotDto> ordered, int targetMs, DateTime? hour)
    {
        var result = new ConditionVerdict?[ordered.Count];
        if (!ClockConditions.HasCondition(ordered)) return result;
        var judged = ClockConditions.JudgedOffsetsMs(ordered, JudgingTarget(targetMs));
        for (int i = 0; i < ordered.Count; i++)
        {
            if (ordered[i].Kind != ClockSlotKind.Condition) continue;
            var branches = ordered[i].Branches;
            int branch = hour is { } h ? ClockConditions.Match(branches, h.AddMilliseconds(judged[i])) : (branches?.Count ?? 0) - 1;
            result[i] = new ConditionVerdict(judged[i], branch);
        }
        return result;
    }

    /// <summary>Cible du jugement : celle de la liste, a defaut l'heure (comme le generateur, pour un ecran sans duree cible).</summary>
    public static int JudgingTarget(int targetMs) => targetMs > 0 ? targetMs : HourMs;

    /// <summary>
    /// Le creneau, parti a <paramref name="startMs"/> (depart estime) au lieu de <paramref name="judgedMs"/> (position jugee), changerait-il de cas pour
    /// au moins une des 168 heures de la semaine ? Vrai : le jugement a la position prevue ne dit pas ce que l'oreille entendrait, une heure souple
    /// le corrige.
    /// </summary>
    public static bool CaseShifts(IReadOnlyList<ClockSlotBranchDto>? branches, int judgedMs, int startMs)
    {
        if (branches is null || branches.Count == 0 || judgedMs == startMs) return false;
        var sunday = new DateTime(2024, 1, 7, 0, 0, 0, DateTimeKind.Unspecified); // un dimanche, comme ClockConditions.Hits
        for (int day = 0; day < 7; day++)
            for (int hour = 0; hour < 24; hour++)
            {
                var top = sunday.AddDays(day).AddHours(hour);
                if (ClockConditions.Match(branches, top.AddMilliseconds(judgedMs)) != ClockConditions.Match(branches, top.AddMilliseconds(startMs))) return true;
            }
        return false;
    }

    /// <summary>Ecran sans duree cible connue : 1:30 (ordre de grandeur d'un ecran ordinaire).</summary>
    public const int DefaultScreenMs = 90_000;

    /// <summary>Cible d'une horloge selon sa liste : 60 min pour la principale, la duree cible de l'ecran sinon (0 = pas de cible).</summary>
    public static int TargetFor(LogListDto? list) => list is null || list.IsMain ? HourMs : list.TargetMs is { } t && t > 0 ? t : 0;

    public static Plan Compute(IReadOnlyList<ClockSlotDto> slots, int targetMs, Context? ctx = null)
    {
        ctx ??= new Context();
        var ordered = slots.OrderBy(s => s.Position).ToList();
        // Creneaux Condition : remplaces avant le compte par ce que l'heure d'apercu deroulerait (element fixe, titre tire, ou rien), comme le
        // generateur avant de derouler l'heure. Une horloge sans condition se compte exactement comme avant.
        var verdicts = Judge(ordered, targetMs, ctx.ConditionHour);
        for (int i = 0; i < ordered.Count; i++)
            if (verdicts[i] is { } v) ordered[i] = ClockConditions.Effective(ordered[i], v.Branch);
        var segments = new List<Segment>();
        var plans = new List<SlotPlan>(ordered.Count);
        int cursor = 0;
        for (int i = 0; i < ordered.Count; i++)
        {
            var slot = ordered[i];
            int gap = 0;
            if (slot.Kind == ClockSlotKind.Marker || slot.Timing != 0)
            {
                int timing = slot.Kind == ClockSlotKind.Marker && slot.Timing == 0 ? 1 : slot.Timing;
                int at = Math.Max(0, slot.OffsetMs);
                gap = at - cursor;
                if (gap > 0)
                {
                    segments.Add(new Segment(SegmentType.Gap, i, slot.Kind, cursor, at, $"TROU {Time(gap)}", null, "Brush.Alert", false, timing));
                    cursor = at;
                }
                else if (gap < 0 && timing == 1)
                {
                    segments.Add(new Segment(SegmentType.Overrun, i, slot.Kind, at, cursor, $"DÉBORDE {Time(-gap)}", null, "Brush.OnAir", false, timing));
                    cursor = at;
                }
                // Heure souple en retard : l'element attend la fin du precedent, le curseur ne bouge pas.
                if (slot.Kind == ClockSlotKind.Marker)
                {
                    segments.Add(new Segment(SegmentType.Marker, i, slot.Kind, at, at, $"{TimingLetter(timing)} {Time(at)}", null, Info(ClockSlotKind.Marker).BrushKey, false, timing));
                    plans.Add(new SlotPlan(at, at, false, gap));
                    continue;
                }
            }

            var (length, estimated, label) = Length(slot, ordered, i, cursor, targetMs, ctx);
            string? color = slot.Kind is ClockSlotKind.Pick or ClockSlotKind.Fill && slot.Source.CategoryId is { } cat ? ctx.CategoryColor?.Invoke(cat) : null;
            segments.Add(new Segment(SegmentType.Slot, i, slot.Kind, cursor, cursor + length, label, color, Info(slot.Kind).BrushKey, estimated, slot.Timing));
            plans.Add(new SlotPlan(cursor, cursor + length, estimated, gap));
            cursor += length;
        }
        return new Plan(segments, plans, cursor, targetMs);
    }

    private static (int Length, bool Estimated, string Label) Length(ClockSlotDto slot, List<ClockSlotDto> ordered, int index, int cursor, int targetMs, Context ctx)
    {
        switch (slot.Kind)
        {
            case ClockSlotKind.Item:
            {
                int? known = slot.MediaItemId is { } id ? ctx.ItemDuration?.Invoke(id) : null;
                string title = slot.Label is { Length: > 0 } il ? il : slot.MediaItemId is { } mid ? ctx.ItemTitle?.Invoke(mid) ?? $"élément #{mid}" : "élément à choisir";
                return (known ?? DefaultItemMs, known is null, title);
            }
            case ClockSlotKind.Pick:
            {
                var (ms, code) = PickMs(slot.Source.CategoryId, ctx);
                return (ms, true, slot.Label is { Length: > 0 } l ? l : code ?? "catégorie à choisir");
            }
            case ClockSlotKind.Template:
            {
                int count = slot.MusicTemplateId is { } t ? ctx.TemplateBlockCount?.Invoke(t, Math.Max(1, slot.Block)) ?? DefaultTemplateItems : DefaultTemplateItems;
                count = Math.Max(1, count);
                string code = slot.MusicTemplateId is { } tid ? ctx.TemplateCode?.Invoke(tid) ?? $"séquence #{tid}" : "séquence de l'heure";
                return (count * DefaultPickMs, true, slot.Label is { Length: > 0 } tl ? tl : $"{code} · bloc {Math.Max(1, slot.Block)} ({count} titres)");
            }
            case ClockSlotKind.Fill:
            {
                int until = slot.FillUntilMs ?? NextTimedOffset(ordered, index) ?? (targetMs > 0 ? targetMs : cursor);
                // Comme le generateur : un ecran a heure fixe juste apres le bloc, plus tard que sa borne, est vise par le bloc (pas de trou devant l'ecran).
                if (slot.FillUntilMs is not null && index + 1 < ordered.Count && ordered[index + 1] is { Kind: ClockSlotKind.ListInsert, Timing: not 0 } screen && screen.OffsetMs > until) until = screen.OffsetMs;
                // Comme le generateur (contrat 1.13) : un remplissage sans borne reserve la duree prevue des emplacements voice track qui le
                // suivent avant le prochain repere (la voix compte dans l'heure, aucun debordement).
                if (slot.FillUntilMs is null) until -= VoiceSlotsAfter(ordered, index);
                int length = Math.Max(0, until - cursor);
                var (pick, code) = PickMs(slot.Source.CategoryId, ctx);
                if (slot.MaxItems is { } max && max > 0) length = Math.Min(length, max * pick);
                string src = code ?? (slot.MusicTemplateId is { } tid ? ctx.TemplateCode?.Invoke(tid) ?? $"séquence #{tid}" : "séquence de l'heure") + $" · bloc {Math.Max(1, slot.Block)}";
                return (length, true, slot.Label is { Length: > 0 } fl ? fl : $"{src} → {Time(until)}");
            }
            case ClockSlotKind.AdBreak:
            {
                int spots = slot.MaxItems is { } m && m > 0 ? m : DefaultSpots;
                return (spots * SpotMs, true, $"{slot.Label ?? "Spots"} (≤ {spots} spots)");
            }
            case ClockSlotKind.AutoHook:
            {
                int n = Math.Clamp(slot.MaxItems ?? DefaultHooks, 1, 10);
                return (n * HookMs, false, $"{slot.Label ?? "Extraits à venir"} ({n} titres)");
            }
            case ClockSlotKind.ListInsert:
            {
                var list = slot.LogListId is { } id ? ctx.ScreenList?.Invoke(id) : null;
                string name = list?.Name ?? slot.Label ?? "écran à choisir";
                return (list?.TargetMs is { } t && t > 0 ? t : DefaultScreenMs, true, name);
            }
            case ClockSlotKind.VoiceTrack:
                // Emplacement voice track (contrat 1.13) : sa duree prevue, comme le generateur la reserve (20 s sans duree).
                return (VoiceSlotRules.Nominal(slot.DurationMs), false, slot.Label is { Length: > 0 } vl ? vl : VoiceSlotRules.PendingTitle);
            case ClockSlotKind.Condition:
                // Reste une condition apres le jugement : cas « rien » (ou aucun cas), le creneau ne place rien a cette heure.
                return (0, false, slot.Label is { Length: > 0 } cl ? $"{cl} : rien" : "condition : rien");
            default:
                return (0, false, slot.Label ?? "");
        }
    }

    private static (int Ms, string? Code) PickMs(int? categoryId, Context ctx)
    {
        if (categoryId is not { } cat) return (DefaultPickMs, null);
        int? avg = ctx.CategoryAverage?.Invoke(cat);
        return (avg is { } a && a > 0 ? a : DefaultPickMs, ctx.CategoryCode?.Invoke(cat) ?? $"catégorie #{cat}");
    }

    /// <summary>
    /// Duree prevue des emplacements voice track qui suivent un remplissage, jusqu'au prochain repere, remplissage ou creneau a heure dite
    /// (la reserve du generateur pour cette nature).
    /// </summary>
    public static int VoiceSlotsAfter(IReadOnlyList<ClockSlotDto> ordered, int index)
    {
        int reserve = 0;
        for (int j = index + 1; j < ordered.Count; j++)
        {
            var s = ordered[j];
            if (s.Kind is ClockSlotKind.Marker or ClockSlotKind.Fill || s.Timing != 0) break;
            if (s.Kind == ClockSlotKind.VoiceTrack) reserve += VoiceSlotRules.Nominal(s.DurationMs);
        }
        return reserve;
    }

    /// <summary>Borne d'un remplissage sans « jusqu'à » : le prochain repere ou creneau a heure fixe / souple (meme regle que le generateur).</summary>
    public static int? NextTimedOffset(IReadOnlyList<ClockSlotDto> ordered, int index)
    {
        for (int j = index + 1; j < ordered.Count; j++)
            if (ordered[j].Kind == ClockSlotKind.Marker || ordered[j].Timing != 0) return ordered[j].OffsetMs;
        return null;
    }

    /// <summary>
    /// Resume court d'une horloge pour la liste des horloges et la legende de la grille : « 12 créneaux · à l'heure », « 3 créneaux ·
    /// déborde de 1:32 », « 2 créneaux · ≈ 3:00 » (ecran sans cible) ; le total planifie est dans <see cref="Detail"/>.
    /// </summary>
    public static string Summary(ClockDto clock, LogListDto? list = null, Context? ctx = null)
    {
        if (clock.Slots.Count == 0) return "horloge vide : aucun créneau";
        var plan = Compute(clock.Slots, TargetFor(list ?? ListOf(clock)), ctx);
        // Un repere est un creneau comme un autre (il a son numero dans la liste) : le compte est celui de la liste (« Créneau 3 sur 11 »).
        int n = clock.Slots.Count;
        string state = !plan.HasTarget ? $"{(plan.HasEstimates ? "≈ " : "")}{Time(plan.PlannedMs)}" : plan.IsOver ? $"déborde de {Time(plan.DeltaMs)}" : plan.IsUnder ? $"manque {Time(-plan.DeltaMs)}" : "à l'heure";
        return $"{n} créneau{(n > 1 ? "x" : "")} · {state}";
    }

    /// <summary>Total planifie d'une horloge pour une infobulle : « ≈ 1:00:00 planifié pour 1:00:00 », « ≈ 3:07 planifié (sans cible) ».</summary>
    public static string Detail(ClockDto clock, LogListDto? list = null, Context? ctx = null)
    {
        if (clock.Slots.Count == 0) return "aucun créneau : les heures générées avec elle seraient vides";
        var plan = Compute(clock.Slots, TargetFor(list ?? ListOf(clock)), ctx);
        return $"{(plan.HasEstimates ? "≈ " : "")}{Time(plan.PlannedMs)} planifié{(plan.HasTarget ? $" pour {Time(plan.TargetMs)} (écart {TimeText.Signed(plan.DeltaMs)})" : " (écran sans durée cible)")}";
    }

    private static LogListDto? ListOf(ClockDto clock) => clock.LogListId == 0 ? null : new LogListDto(clock.LogListId, clock.StationId, "", "", null, 0);

    // ------------------------------------------------------------------ formats

    /// <summary>Position dans l'heure ou duree, au format unique de <see cref="TimeText.Duration(long)"/> : « 0:00 », « 15:00 », « 1:00:00 ».</summary>
    public static string Time(int ms) => TimeText.Duration(Math.Abs((long)ms));

    /// <summary>
    /// Ancien format « mm:ss » sans passage a l'heure, garde pour les vues d'autres lots qui l'appellent encore (LOG, convertisseur
    /// MsToClock) ; l'editeur d'horloges et la grille ecrivent leurs temps avec <see cref="Time"/> (TimeText).
    /// </summary>
    public static string Clock(int ms)
    {
        ms = Math.Abs(ms);
        int total = (ms + 500) / 1000;
        return $"{total / 60:00}:{total % 60:00}";
    }

    /// <summary>Ancien ecart signe « −01:30 », garde pour compatibilite (voir <see cref="Clock"/>) ; l'editeur utilise <see cref="TimeText.Signed(long)"/>.</summary>
    public static string Signed(int ms) => (ms < 0 ? "−" : "+") + Clock(ms);

    /// <summary>« 12:30 » → 750 000 ms ; « 12 » → 12 minutes ; « 1:02:30 » accepte ; « 45s » → 45 s. Vide = echec.</summary>
    public static bool TryParseClock(string? text, out int ms)
    {
        ms = 0;
        if (string.IsNullOrWhiteSpace(text)) return false;
        string t = text.Trim().Replace(',', '.').Replace('\'', ':').Replace('"', ' ').Trim();
        if (t.EndsWith("s", StringComparison.OrdinalIgnoreCase) && double.TryParse(t[..^1].Trim(), NumberStyles.Float, CultureInfo.InvariantCulture, out double secs))
        {
            if (secs < 0) return false;
            ms = (int)Math.Round(secs * 1000);
            return true;
        }
        var parts = t.Split(':');
        if (parts.Length > 3) return false;
        double[] v = new double[parts.Length];
        for (int i = 0; i < parts.Length; i++)
        {
            if (!double.TryParse(parts[i].Trim(), NumberStyles.Float, CultureInfo.InvariantCulture, out v[i]) || v[i] < 0) return false;
        }
        double total = parts.Length switch
        {
            1 => v[0] * 60,                  // minutes
            2 => v[0] * 60 + v[1],           // mm:ss
            _ => v[0] * 3600 + v[1] * 60 + v[2],
        };
        ms = (int)Math.Round(total * 1000);
        return true;
    }
}
