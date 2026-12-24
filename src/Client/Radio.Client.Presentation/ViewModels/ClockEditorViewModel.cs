using System.Collections.ObjectModel;
using System.ComponentModel;
using System.Text.RegularExpressions;
using CommunityToolkit.Mvvm.ComponentModel;
using CommunityToolkit.Mvvm.Input;
using Radio.Client.Core;
using Radio.Client.Presentation.Services;
using Radio.Client.Presentation.Shortcuts;
using Radio.Contracts;

namespace Radio.Client.Presentation.ViewModels;

/// <summary>
/// Un creneau d'horloge. Il se lit dans la liste (une ligne : depart, nature, libelle et source, heure dite, duree, fin, ecart : refonte
/// « lire avant d'editer », regle T8) et s'edite dans le volet de droite (nature, source, libelle, timing, heure, borne de remplissage,
/// plafond, bloc). Porte aussi le resultat du compteur de temps (debut, fin, duree planifiee, trou / debordement). Le choix d'un
/// element fixe se fait par une recherche en ligne dans le volet.
/// </summary>
public sealed partial class ClockSlotViewModel : ObservableObject
{
    private static readonly PickSourceDto NoSource = new(null, null, null, null, null, null, null, null);
    private static readonly HashSet<string> Editable = new() { nameof(Kind), nameof(Label), nameof(Category), nameof(Template), nameof(MediaItemId), nameof(OffsetMs), nameof(Timing), nameof(FillUntilMs), nameof(MaxItems), nameof(Block), nameof(ScreenList), nameof(DurationMs), nameof(Branches) };
    /// <summary>Ce dont dependent les textes de lecture (ligne de la liste, en-tete du volet) : un changement les reecrit.</summary>
    private static readonly HashSet<string> ReadingInputs = new() { nameof(Kind), nameof(Label), nameof(Category), nameof(Template), nameof(MediaItemId), nameof(MediaTitle), nameof(OffsetMs), nameof(Timing), nameof(FillUntilMs), nameof(MaxItems), nameof(Block), nameof(ScreenList), nameof(DurationMs), nameof(GapMs), nameof(Index), nameof(Branches), nameof(JudgedMs), nameof(HasDrift) };
    private CancellationTokenSource? _searchCts;

    public ClockSlotViewModel(ClockSlotDto dto, CategoryDto? category, SequenceChoice template, LogListDto? screenList = null)
    {
        Id = dto.Id;
        Source = dto.Source;
        _kind = dto.Kind;
        _label = dto.Label ?? "";
        _category = category;
        _template = template;
        _mediaItemId = dto.MediaItemId;
        _offsetMs = dto.OffsetMs;
        _timing = dto.Timing;
        _fillUntilMs = dto.FillUntilMs;
        _maxItems = dto.MaxItems;
        _block = Math.Max(1, dto.Block);
        _screenList = screenList;
        ScreenListId = dto.LogListId;
        _durationMs = dto.DurationMs;
        LoadBranches(dto);
    }

    /// <summary>Identifiant serveur (0 : nouveau creneau ou copie).</summary>
    public int Id { get; }
    /// <summary>Source complete du DTO : les filtres (annees, energie…) sont conserves tant que la categorie ne change pas.</summary>
    public PickSourceDto Source { get; private set; }
    /// <summary>Un champ editable a change (nom de la propriete) : l'editeur marque l'horloge modifiee et recompte le temps.</summary>
    public event Action<ClockSlotViewModel, string>? Edited;
    /// <summary>Recherche d'elements de la mediatheque pour un creneau fixe (fournie par l'editeur ; null = pas de mediatheque).</summary>
    public Func<string, CancellationToken, Task<IReadOnlyList<MediaItemDto>>>? ItemSearcher { get => _itemSearcher; set { _itemSearcher = value; foreach (var b in Branches) b.Picker.Searcher = value; } }
    private Func<string, CancellationToken, Task<IReadOnlyList<MediaItemDto>>>? _itemSearcher;
    public int SearchDelayMs { get => _searchDelayMs; set { _searchDelayMs = value; foreach (var b in Branches) b.Picker.DelayMs = value; } }
    private int _searchDelayMs = 250;
    /// <summary>Derniere recherche lancee (les tests l'attendent).</summary>
    public Task? SearchTask { get; private set; }

    [ObservableProperty][NotifyPropertyChangedFor(nameof(KindInfo), nameof(KindChoice), nameof(KindLabel), nameof(KindShort), nameof(KindHelp), nameof(BrushKey), nameof(ColorHex), nameof(ShowsSource), nameof(ShowsTemplate), nameof(ShowsItem), nameof(ShowsOffset), nameof(ShowsFillUntil), nameof(ShowsMaxItems), nameof(ShowsBlock), nameof(ShowsList), nameof(ShowsDuration), nameof(ShowsChained), nameof(IsMarker), nameof(MaxItemsUnit), nameof(PlannedText), nameof(RangeText), nameof(EndText), nameof(ShowsBranches), nameof(IsNewerKind), nameof(IsEditable), nameof(ShowsConditionPill))] private ClockSlotKind _kind;
    [ObservableProperty] private string _label = "";
    [ObservableProperty][NotifyPropertyChangedFor(nameof(ColorHex), nameof(CategoryChoice), nameof(CategoryButtonText))] private CategoryDto? _category;
    [ObservableProperty][NotifyPropertyChangedFor(nameof(TemplateChoice))] private SequenceChoice _template;
    [ObservableProperty][NotifyPropertyChangedFor(nameof(ItemText), nameof(HasItem))] private long? _mediaItemId;
    [ObservableProperty][NotifyPropertyChangedFor(nameof(ItemText))] private string _mediaTitle = "";
    [ObservableProperty] private int? _mediaDurationMs;
    [ObservableProperty][NotifyPropertyChangedFor(nameof(OffsetText))] private int _offsetMs;
    [ObservableProperty][NotifyPropertyChangedFor(nameof(ShowsOffset), nameof(TimingLetter), nameof(IsChained), nameof(IsHard), nameof(IsSoft))] private int _timing;
    [ObservableProperty][NotifyPropertyChangedFor(nameof(FillUntilText))] private int? _fillUntilMs;
    [ObservableProperty][NotifyPropertyChangedFor(nameof(MaxItemsText))] private int? _maxItems;
    [ObservableProperty][NotifyPropertyChangedFor(nameof(BlockText))] private int _block = 1;
    /// <summary>Creneau Ecran : la liste separee dont l'heure est recopiee ici (PUB15, PUB45…) ; null tant qu'elle n'est pas choisie.</summary>
    [ObservableProperty][NotifyPropertyChangedFor(nameof(ScreenListText), nameof(ScreenListChoice))] private LogListDto? _screenList;
    /// <summary>Identifiant de liste du DTO, garde meme si la liste n'est pas (encore) connue du poste : rien n'est perdu a l'enregistrement.</summary>
    public int? ScreenListId { get; private set; }
    public string ScreenListText => ScreenList?.Name ?? (ScreenListId is { } id ? $"liste #{id}" : "Choisir l'écran…");
    /// <summary>Creneau Voice track (contrat 1.13) : duree prevue de la voix, null = 20 s (<see cref="VoiceSlotRules.DefaultNominalMs"/>).</summary>
    [ObservableProperty][NotifyPropertyChangedFor(nameof(DurationText), nameof(DurationHint))] private int? _durationMs;

    // Resultat du compteur de temps (ClockPlanner)
    [ObservableProperty][NotifyPropertyChangedFor(nameof(StartText), nameof(RangeText), nameof(DriftText))] private int _startMs;
    [ObservableProperty][NotifyPropertyChangedFor(nameof(RangeText), nameof(EndText))] private int _endMs;
    [ObservableProperty][NotifyPropertyChangedFor(nameof(PlannedText))] private int _plannedMs;
    [ObservableProperty][NotifyPropertyChangedFor(nameof(PlannedText))] private bool _isEstimated;
    [ObservableProperty][NotifyPropertyChangedFor(nameof(GapText), nameof(HasGap), nameof(IsOverrun))] private int _gapMs;
    [ObservableProperty][NotifyPropertyChangedFor(nameof(Number))] private int _index;
    /// <summary>Liseret d'insertion pendant un glisser-deposer (au-dessus de cette rangee) : ancien client Windows ; le poste Avalonia pose un ornement (ListRowDrag).</summary>
    [ObservableProperty] private bool _isDropTarget;

    // Choix d'un element fixe, en ligne dans le volet
    [ObservableProperty] private bool _isPickingItem;
    [ObservableProperty] private string _itemSearch = "";
    [ObservableProperty] private string _itemSearchStatus = "";
    public ObservableCollection<MediaItemDto> ItemResults { get; } = new();

    public ClockKindInfo KindInfo => ClockPlanner.Info(Kind);
    /// <summary>
    /// Nature choisie dans une liste (poste Avalonia) : l'entree de <see cref="ClockSlotChoices.Kinds"/>, ecrite et relue. Une entree grisee (« Condition »
    /// face a un serveur ancien), un null venu de la liste, ou un creneau d'une nature plus recente que ce poste : rien ne change.
    /// </summary>
    /// <summary>La liste des natures a ete refaite (horloge passee a un ecran, serveur relu) : la liste du volet relit la nature.</summary>
    internal void RefreshKindChoice() => OnPropertyChanged(nameof(KindChoice));
    public ClockKindInfo KindChoice
    {
        get => Choices.Kinds.FirstOrDefault(k => k.Kind == Kind) ?? KindInfo;
        set
        {
            if (value is null || IsNewerKind) return;
            if (value.IsAvailable) Kind = value.Kind;
            else OnPropertyChanged(nameof(KindChoice));
        }
    }

    // Choix du volet (poste Avalonia). Ces listes deroulantes n'ont pas d'entree « aucune » : un null qui en vient (liste videe ou relue, vue
    // detachee au changement d'ecran) n'est jamais une decision de l'operateur et ne touche pas au creneau.
    /// <summary>Categorie choisie dans la liste du volet ; un null venu de la liste est ignore.</summary>
    public CategoryDto? CategoryChoice { get => Category; set { if (value is not null) Category = value; } }
    /// <summary>Sequence choisie dans la liste du volet (« Aucune séquence » est une entree, jamais null) ; un null venu de la liste est ignore.</summary>
    public SequenceChoice? TemplateChoice { get => Template; set { if (value is not null) Template = value; } }
    /// <summary>Ecran (liste separee) choisi dans la liste du volet ; un null venu de la liste est ignore.</summary>
    public LogListDto? ScreenListChoice { get => ScreenList; set { if (value is not null) ScreenList = value; } }
    /// <summary>
    /// Listes de choix du volet (categories, sequences, ecrans) : celles de l'editeur, partagees par ses creneaux. Le volet les lit sur le creneau
    /// qu'il affiche, comme sa selection : la liste et le choix partent ensemble quand la vue se detache.
    /// </summary>
    public ClockSlotChoices Choices
    {
        get => _choices;
        init
        {
            _choices = value;
            foreach (var b in Branches) BindBranch(b);
        }
    }
    private readonly ClockSlotChoices _choices = new();

    private CategoryTreePickerViewModel? _categoryPicker;
    /// <summary>
    /// Choix de la categorie d'un « titre tiré » ou d'un remplissage : l'arbre des categories avec recherche, relu dans
    /// <see cref="Choices"/> a chaque ouverture. Il ne rend jamais « aucune » : la categorie ne se perd pas quand la vue se detache.
    /// </summary>
    public CategoryTreePickerViewModel CategoryPicker => _categoryPicker ??= CategoryTreePickerViewModel.ForChoice(() => Choices.Categories, () => Category, c => CategoryChoice = c);
    /// <summary>Ce que montre le bouton du choix : « HIT · Genres › Hits », ou l'invitation a choisir.</summary>
    public string CategoryButtonText => CategoryTreePickerViewModel.ChoiceText(Category, Choices.Categories);
    public string KindLabel => KindInfo.Label;
    public string KindShort => KindInfo.Short;
    public string KindHelp => KindInfo.Help;
    public string BrushKey => KindInfo.BrushKey;
    /// <summary>Couleur de la categorie pour un tirage ou un remplissage sur categorie ; sinon null (la vue prend la couleur de la nature).</summary>
    public string? ColorHex => Kind is ClockSlotKind.Pick or ClockSlotKind.Fill ? Category?.Color : null;
    public bool IsMarker => Kind == ClockSlotKind.Marker;
    public bool ShowsSource => Kind is ClockSlotKind.Pick or ClockSlotKind.Fill;
    public bool ShowsTemplate => Kind is ClockSlotKind.Template or ClockSlotKind.Fill;
    public bool ShowsItem => Kind == ClockSlotKind.Item;
    public bool ShowsOffset => Kind == ClockSlotKind.Marker || Timing != 0;
    public bool ShowsFillUntil => Kind == ClockSlotKind.Fill;
    public bool ShowsMaxItems => Kind is ClockSlotKind.Fill or ClockSlotKind.AdBreak or ClockSlotKind.AutoHook;
    public bool ShowsBlock => Kind is ClockSlotKind.Template or ClockSlotKind.Fill;
    /// <summary>Creneau Ecran : choix de la liste (PUB15, PUB45…).</summary>
    public bool ShowsList => Kind == ClockSlotKind.ListInsert;
    /// <summary>Creneau Voice track : duree prevue de la voix (m:ss, vide = 20 s).</summary>
    public bool ShowsDuration => Kind == ClockSlotKind.VoiceTrack;
    /// <summary>« Enchaîné » n'a pas de sens pour un repere (il donne toujours une heure).</summary>
    public bool ShowsChained => Kind != ClockSlotKind.Marker;
    /// <summary>Unite du plafond dans le volet : « titres », « spots ».</summary>
    public string MaxItemsUnit => Kind == ClockSlotKind.AdBreak ? "spots" : "titres";
    public bool HasItem => MediaItemId is not null;
    public string TimingLetter => ClockPlanner.TimingLetter(Timing);
    public int Number => Index + 1;

    // ------------------------------------------------------------------ creneau Condition (contrat 1.30)

    /// <summary>Cas du creneau Condition, dans l'ordre ; le dernier est toujours « Sinon ». Gardes si la nature change, renvoyes seulement pour une condition.</summary>
    public ObservableCollection<ClockBranchViewModel> Branches { get; } = new();
    public bool ShowsBranches => Kind == ClockSlotKind.Condition;
    /// <summary>Nature inconnue de ce poste (serveur plus recent) : lue telle quelle, jamais modifiee ni enregistree.</summary>
    public bool IsNewerKind => ClockPlanner.IsNewer(Kind);
    public bool IsEditable => !IsNewerKind;
    public bool CanAddBranch => Branches.Count < ClockConditions.MaxBranches;
    /// <summary>Position jugee du creneau (ms depuis le top), posee par l'editeur a chaque recompte.</summary>
    [ObservableProperty][NotifyPropertyChangedFor(nameof(JudgedText), nameof(DriftText))] private int _judgedMs;
    /// <summary>Depart estime assez loin de la position jugee pour changer de cas a au moins une heure de la semaine (creneau enchaine).</summary>
    [ObservableProperty][NotifyPropertyChangedFor(nameof(DriftText), nameof(ConditionTone))] private bool _hasDrift;
    /// <summary>Un cas (pas « Sinon ») ne s'applique a aucune heure de la semaine.</summary>
    [ObservableProperty][NotifyPropertyChangedFor(nameof(ConditionTone))] private bool _hasUnreachedCase;
    /// <summary>« jugé à +30:00 » : la position prevue du creneau, a laquelle ses cas sont compares.</summary>
    public string JudgedText => $"jugé à {ClockConditions.Offset(JudgedMs)}";
    /// <summary>« prévu vers 40:30, jugé à 30:00 : donnez-lui une heure souple » ; vide sans ecart qui compte.</summary>
    public string DriftText => HasDrift ? $"prévu vers {ClockPlanner.Time(StartMs)}, jugé à {ClockPlanner.Time(JudgedMs)} : donnez-lui une heure souple" : "";
    public bool ShowsConditionPill => Kind == ClockSlotKind.Condition;
    /// <summary>Ton de la pastille « jugé à » de la ligne : ambre si un cas n'est jamais atteint ou si le depart estime change de cas.</summary>
    public string ConditionTone => HasDrift || HasUnreachedCase ? "warning" : "neutral";
    /// <summary>
    /// Ligne de la liste d'un creneau Condition : « lun–ven 06:30–09:15 : Jingle A · sinon : rien » ; au-dela de deux cas avant « Sinon »,
    /// « + n autres ».
    /// </summary>
    public string ConditionText
    {
        get
        {
            if (Branches.Count == 0) return "aucun cas";
            var cases = Branches.Where(b => !b.IsOtherwise).ToList();
            var parts = cases.Take(2).Select(b => b.Description).ToList();
            if (cases.Count > 2) parts.Add($"+ {cases.Count - 2} autre{(cases.Count - 2 > 1 ? "s" : "")}");
            if (Branches[^1] is { IsOtherwise: true } otherwise) parts.Add($"sinon : {otherwise.ContentText}");
            return string.Join(" · ", parts);
        }
    }

    private void LoadBranches(ClockSlotDto dto)
    {
        if (dto.Kind != ClockSlotKind.Condition) return;
        var list = ClockConditions.Normalize(dto.Branches);
        if (list.Count == 0) list = new[] { ClockConditions.Otherwise() }; // donnee abimee : au moins « Sinon », a completer
        for (int i = 0; i < list.Count; i++) AttachBranch(new ClockBranchViewModel(list[i], i == list.Count - 1, null), Branches.Count);
    }

    /// <summary>
    /// Cas d'un creneau qui devient une condition : « lun–ven 06:00–10:00 : élément à choisir », puis « Sinon : rien » (la question de l'issue :
    /// « s'il est de telle heure à telle heure je fais ça, sinon rien »).
    /// </summary>
    private void SeedBranches()
    {
        if (Branches.Count > 0) return;
        var seed = DefaultBranches();
        for (int i = 0; i < seed.Count; i++) AttachBranch(new ClockBranchViewModel(seed[i], i == seed.Count - 1, null), i);
    }

    /// <summary>Cas d'un nouveau creneau Condition : du lundi au vendredi de 06:00 a 10:00, un element fixe a choisir ; sinon rien.</summary>
    public static IReadOnlyList<ClockSlotBranchDto> DefaultBranches()
        => new[] { new ClockSlotBranchDto(0b0111110, 6 * 60, 10 * 60, ClockSlotKind.Item, null, null), ClockConditions.Otherwise() };

    private void AttachBranch(ClockBranchViewModel branch, int at)
    {
        branch.Edited += OnBranchEdited;
        BindBranch(branch);
        Branches.Insert(at, branch);
        ReindexBranches();
    }

    /// <summary>Le cas recoit les listes de choix et la recherche du creneau ; sa categorie est retrouvee dans la liste par son identifiant.</summary>
    private void BindBranch(ClockBranchViewModel b)
    {
        b.Choices = Choices;
        b.Picker.Searcher = ItemSearcher;
        b.Picker.DelayMs = SearchDelayMs;
        if (b.Category is null && b.Source?.CategoryId is { } id && Choices.Categories.FirstOrDefault(c => c.Id == id) is { } category) b.Category = category;
    }

    private void ReindexBranches()
    {
        for (int i = 0; i < Branches.Count; i++)
        {
            Branches[i].Index = i;
            Branches[i].CanMoveUp = !Branches[i].IsOtherwise && i > 0;
            Branches[i].CanMoveDown = !Branches[i].IsOtherwise && i + 1 < Branches.Count && !Branches[i + 1].IsOtherwise;
        }
        OnPropertyChanged(nameof(CanAddBranch));
    }

    private void OnBranchEdited(ClockBranchViewModel branch, string property) => OnPropertyChanged(nameof(Branches));

    /// <summary>« Ajouter un cas » : un cas de plus juste avant « Sinon » (lun–ven 06:00–10:00, rien), 12 cas au plus.</summary>
    [RelayCommand]
    private void AddBranch()
    {
        if (!CanAddBranch) return;
        int at = Branches.Count > 0 && Branches[^1].IsOtherwise ? Branches.Count - 1 : Branches.Count;
        AttachBranch(new ClockBranchViewModel(new ClockSlotBranchDto(0b0111110, 6 * 60, 10 * 60, null, null, null), false, null), at);
        OnPropertyChanged(nameof(Branches));
    }

    /// <summary>« Dupliquer le cas » : une copie juste apres lui (deux plages pour le meme contenu = deux cas).</summary>
    [RelayCommand]
    private void DuplicateBranch(ClockBranchViewModel? branch)
    {
        if (branch is null || branch.IsOtherwise || !CanAddBranch || Branches.IndexOf(branch) is var i && i < 0) return;
        AttachBranch(branch.Copy(), i + 1);
        OnPropertyChanged(nameof(Branches));
    }

    [RelayCommand]
    private void RemoveBranch(ClockBranchViewModel? branch)
    {
        if (branch is null || branch.IsOtherwise || !Branches.Contains(branch)) return;
        branch.Edited -= OnBranchEdited;
        Branches.Remove(branch);
        ReindexBranches();
        OnPropertyChanged(nameof(Branches));
    }

    [RelayCommand]
    private void MoveBranchUp(ClockBranchViewModel? branch) => MoveBranch(branch, -1);

    [RelayCommand]
    private void MoveBranchDown(ClockBranchViewModel? branch) => MoveBranch(branch, +1);

    /// <summary>Monte ou descend un cas d'un rang ; « Sinon » reste le dernier, toujours.</summary>
    public void MoveBranch(ClockBranchViewModel? branch, int delta)
    {
        if (branch is null || branch.IsOtherwise) return;
        int from = Branches.IndexOf(branch), to = from + delta;
        if (from < 0 || to < 0 || to >= Branches.Count || Branches[to].IsOtherwise) return;
        Branches.Move(from, to);
        ReindexBranches();
        OnPropertyChanged(nameof(Branches));
    }

    /// <summary>Resultat du jugement pose par l'editeur : position jugee, heures atteintes par cas, cas de l'apercu, ecart du depart estime.</summary>
    public void ApplyCondition(int judgedMs, IReadOnlyList<int> hits, int previewed, bool drift)
    {
        JudgedMs = judgedMs;
        for (int i = 0; i < Branches.Count; i++)
        {
            Branches[i].JudgedMs = judgedMs;
            Branches[i].Hits = i < hits.Count ? hits[i] : -1;
            Branches[i].IsPreviewed = i == previewed;
        }
        HasUnreachedCase = Branches.Any(b => b.IsNeverReached);
        HasDrift = drift;
    }

    // Timing en trois boutons a bascule (volet) : un seul vrai a la fois
    public bool IsChained { get => Timing == 0; set { if (value && ShowsChained) Timing = 0; else OnPropertyChanged(nameof(IsChained)); } }
    public bool IsHard { get => Timing == 1 || (IsMarker && Timing == 0); set { if (value) Timing = 1; else OnPropertyChanged(nameof(IsHard)); } }
    public bool IsSoft { get => Timing == 2; set { if (value) Timing = 2; else OnPropertyChanged(nameof(IsSoft)); } }

    // ------------------------------------------------------------------ lecture (une ligne de la liste)

    /// <summary>Depart dans l'heure : « 0:00 », « 15:00 » (une position se lit comme une duree depuis le top).</summary>
    public string StartText => ClockPlanner.Time(StartMs);
    /// <summary>Fin planifiee ; vide pour un repere.</summary>
    public string EndText => IsMarker ? "" : ClockPlanner.Time(EndMs);
    public string RangeText => IsMarker ? ClockPlanner.Time(StartMs) : $"{ClockPlanner.Time(StartMs)} → {ClockPlanner.Time(EndMs)}";
    public string PlannedText => IsMarker ? "" : (IsEstimated ? "≈ " : "") + ClockPlanner.Time(PlannedMs);
    public bool HasGap => GapMs != 0;
    /// <summary>L'ecart est un debordement qui coupe (heure fixe en retard) ; sinon un trou ou une attente.</summary>
    public bool IsOverrun => GapMs < 0 && EffectiveTiming == 1;
    /// <summary>Ecart au repere ecrit : « trou 0:45 » (rien avant l'heure fixe), « déborde 0:20 » (coupe), « retard 0:20 » (heure souple : attend).</summary>
    public string GapText => GapMs > 0 ? $"trou {ClockPlanner.Time(GapMs)}" : GapMs < 0 ? (IsOverrun ? $"déborde {ClockPlanner.Time(-GapMs)}" : $"retard {ClockPlanner.Time(-GapMs)}") : "";
    /// <summary>Timing effectif : un repere sans timing est fixe.</summary>
    private int EffectiveTiming => IsMarker && Timing == 0 ? 1 : Timing;
    /// <summary>Heure dite ecrite : « fixe 15:00 », « souple 30:00 » ; vide pour un creneau enchaine.</summary>
    public string TimingText => ShowsOffset ? $"{ClockPlanner.TimingWord(EffectiveTiming)} {ClockPlanner.Time(OffsetMs)}" : "";
    public string ItemText => MediaItemId is null ? "Choisir un élément…" : MediaTitle.Length > 0 ? MediaTitle : $"élément #{MediaItemId}";

    /// <summary>
    /// Libelle de la ligne, jamais vide : le libelle saisi, sinon ce que fait le creneau (« Remplissage jusqu'à 15:00 », « Écran pub H15 »,
    /// « Bloc 2 », la categorie tiree, l'element fixe). Ecrit en entier dans la liste.
    /// </summary>
    public string Headline
    {
        get
        {
            if (Label.Trim().Length > 0) return Label.Trim();
            return Kind switch
            {
                ClockSlotKind.Pick => Category?.Name is { Length: > 0 } n ? n : "Catégorie à choisir",
                ClockSlotKind.Item => MediaItemId is null ? "Élément à choisir" : ItemText,
                ClockSlotKind.Template => $"Bloc {Block}",
                ClockSlotKind.Marker => EffectiveTiming == 2 ? "Repère souple" : "Repère fixe",
                ClockSlotKind.Fill => "Remplissage " + FillBound,
                ClockSlotKind.AdBreak => "Spots des campagnes",
                ClockSlotKind.AutoHook => "Extraits à venir",
                ClockSlotKind.ListInsert => ScreenList?.Name ?? (ScreenListId is { } id ? $"Écran de la liste #{id}" : "Écran à choisir"),
                ClockSlotKind.VoiceTrack => VoiceSlotRules.PendingTitle,
                ClockSlotKind.Condition => "Selon l'heure",
                _ => KindLabel,
            };
        }
    }

    /// <summary>Precision lue apres le libelle (secondaire) : la categorie, la sequence et le bloc, l'element, le plafond, la liste de l'ecran.</summary>
    public string SourceText
    {
        get
        {
            bool labelled = Label.Trim().Length > 0;
            string max = MaxItems is { } m ? $" · {m} {MaxItemsUnit} au plus" : "";
            return Kind switch
            {
                ClockSlotKind.Pick => Category is { } c ? $"{c.Code} · {c.Name}" : "",
                ClockSlotKind.Item => labelled && MediaItemId is not null ? ItemText : "",
                ClockSlotKind.Template => $"{SequenceText} · bloc {Block}",
                ClockSlotKind.Marker => EffectiveTiming == 2 ? "attend la fin du titre en cours" : "coupe ce qui précède",
                ClockSlotKind.Fill => (Category is { } fc ? $"{fc.Code} · {fc.Name}" : $"{SequenceText} · bloc {Block}") + (labelled ? " · " + FillBound : "") + max,
                ClockSlotKind.AdBreak => MaxItems is { } a ? $"{a} spots au plus" : "sans plafond",
                ClockSlotKind.AutoHook => $"{MaxItems ?? ClockPlanner.DefaultHooks} prochains titres",
                ClockSlotKind.ListInsert => ScreenList is { } l ? l.Code + (l.TargetMs is { } t ? $" · cible {ClockPlanner.Time(t)}" : "") : "",
                ClockSlotKind.VoiceTrack => $"voix de {ClockPlanner.Time(VoiceSlotRules.Nominal(DurationMs))} prévue, enregistrée au poste",
                ClockSlotKind.Condition => ConditionText,
                _ when IsNewerKind => "lecture seule : mettez ce poste à jour pour le modifier",
                _ => "",
            };
        }
    }

    private string SequenceText => Template.Id is null ? "séquence de l'heure" : Template.Code;
    private string FillBound => FillUntilMs is { } u ? $"jusqu'à {ClockPlanner.Time(u)}" : "jusqu'au repère suivant";

    /// <summary>Description courte du creneau (infobulle de la ligne et du segment).</summary>
    public string Summary
    {
        get
        {
            string what = Kind switch
            {
                ClockSlotKind.Pick => Category is { } c ? $"un titre de {c.Code} ({c.Name})" : "un titre (catégorie à choisir)",
                ClockSlotKind.Item => ItemText,
                ClockSlotKind.Template => $"bloc {Block} de {(Template.Id is null ? "la séquence de l'heure" : Template.Code)}",
                ClockSlotKind.Marker => $"repère {(EffectiveTiming == 2 ? "souple" : "fixe")} à {ClockPlanner.Time(OffsetMs)}",
                ClockSlotKind.Fill => $"remplissage {(Category is { } fc ? "sur " + fc.Code : Template.Id is null ? "bloc " + Block + " de la séquence de l'heure" : "bloc " + Block + " de " + Template.Code)}{(FillUntilMs is { } u ? " jusqu'à " + ClockPlanner.Time(u) : "")}{(MaxItems is { } m ? $", {m} titres au plus" : "")}",
                ClockSlotKind.AdBreak => $"spots des campagnes{(MaxItems is { } a ? $" ({a} au plus)" : "")}",
                ClockSlotKind.AutoHook => $"extraits des {MaxItems ?? ClockPlanner.DefaultHooks} prochains titres",
                ClockSlotKind.ListInsert => ScreenList is { } l ? $"l'écran « {l.Name} » ({l.Code}) recopié dans l'heure{(l.TargetMs is { } t ? $", cible {ClockPlanner.Time(t)}" : "")}" : ScreenListId is { } id ? $"l'écran de la liste #{id}" : "un écran (liste à choisir)",
                ClockSlotKind.VoiceTrack => $"une voix à enregistrer à l'avance, durée prévue {ClockPlanner.Time(VoiceSlotRules.Nominal(DurationMs))}",
                ClockSlotKind.Condition => $"{ConditionText} ({JudgedText})",
                _ when IsNewerKind => ClockPlanner.NewerKindHelp,
                _ => KindLabel,
            };
            string timing = Kind != ClockSlotKind.Marker && Timing != 0 ? $" · {(Timing == 1 ? "heure fixe" : "heure souple")} {ClockPlanner.Time(OffsetMs)}" : "";
            return $"{KindLabel} : {what}{timing}{(Label.Length > 0 && Kind != ClockSlotKind.Item ? $" · « {Label} »" : "")}";
        }
    }

    // Champs texte « m:ss » (une saisie invalide est ignoree : le champ reprend la valeur courante)
    // Heure dite et borne « jusqu'à » : le poste Avalonia les applique a la sortie du champ ou a Entree (jamais a chaque frappe, qui retenait le
    // dernier debut lisible : « 25:00 » tape lettre a lettre donnait 2:00). Saisie illisible ou hors de 0:00–24:00:00 : la valeur d'avant reste, le
    // champ la reprend et InputProblem dit pourquoi ; le champ montre toujours exactement ce qui sera enregistre.
    public string OffsetText
    {
        get => ClockPlanner.Time(OffsetMs);
        set
        {
            if (ClockPlanner.TryParseClock(value, out int ms) && ms <= 24 * ClockPlanner.HourMs) { OffsetMs = ms; InputProblem = TargetMs > 0 && ms > TargetMs ? $"L'heure {ClockPlanner.Time(ms)} dépasse la cible de l'horloge ({ClockPlanner.Time(TargetMs)}) : l'enregistrement sera refusé." : ""; }
            else InputProblem = string.IsNullOrWhiteSpace(value) ? $"Heure vide : l'heure reste {OffsetText}." : $"« {value.Trim()} » n'est pas une heure depuis le top (m:ss, de 0:00 à 24:00:00) : l'heure reste {OffsetText}.";
            OnPropertyChanged(nameof(OffsetText));
        }
    }
    public string FillUntilText
    {
        get => FillUntilMs is { } v ? ClockPlanner.Time(v) : "";
        set
        {
            if (string.IsNullOrWhiteSpace(value)) { InputProblem = ""; FillUntilMs = null; }
            else if (ClockPlanner.TryParseClock(value, out int ms) && ms <= 24 * ClockPlanner.HourMs) { InputProblem = ""; FillUntilMs = ms; }
            else InputProblem = $"« {value.Trim()} » n'est pas une heure depuis le top (m:ss, vide = repère suivant) : la borne reste {(FillUntilMs is null ? "le repère suivant" : FillUntilText)}.";
            OnPropertyChanged(nameof(FillUntilText));
        }
    }
    /// <summary>Pourquoi la derniere saisie d'heure du volet a ete refusee ; vide sinon.</summary>
    [ObservableProperty][NotifyPropertyChangedFor(nameof(HasInputProblem))] private string _inputProblem = "";
    public bool HasInputProblem => InputProblem.Length > 0;
    // « Au plus », « Bloc » et la duree d'un voice track : appliques a la sortie du champ ou a Entree, comme les heures (poste Avalonia) ; une saisie
    // illisible laisse la valeur d'avant, le champ la reprend et InputProblem dit pourquoi.
    public string MaxItemsText
    {
        get => MaxItems?.ToString() ?? "";
        set
        {
            if (string.IsNullOrWhiteSpace(value)) { InputProblem = ""; MaxItems = null; }
            else if (int.TryParse(value.Trim(), out int n) && n > 0) { InputProblem = ""; MaxItems = n; }
            else InputProblem = $"« {value.Trim()} » n'est pas un nombre de {MaxItemsUnit} (1 ou plus, vide = sans plafond) : le plafond reste {(MaxItems is { } m ? m.ToString() : "vide")}.";
            OnPropertyChanged(nameof(MaxItemsText));
        }
    }
    public string BlockText
    {
        get => Block.ToString();
        set
        {
            if (int.TryParse(value?.Trim(), out int n) && n > 0) { InputProblem = ""; Block = n; }
            else InputProblem = $"« {value?.Trim()} » n'est pas un numéro de bloc (1, 2…) : le bloc reste {Block}.";
            OnPropertyChanged(nameof(BlockText));
        }
    }
    /// <summary>
    /// Duree prevue d'un creneau Voice track (m:ss ou « 25s ») ; vide = 20 s ; ramenee de 1 s a 10 min (bornes du serveur), et c'est dit. Une saisie
    /// illisible laisse la valeur d'avant, le champ la reprend et InputProblem dit pourquoi.
    /// </summary>
    public string DurationText
    {
        get => DurationMs is { } v ? ClockPlanner.Time(v) : "";
        set
        {
            if (string.IsNullOrWhiteSpace(value)) { InputProblem = ""; DurationMs = null; }
            else if (ClockPlanner.TryParseClock(value.Trim().Contains(':') || value.Trim().EndsWith("s", StringComparison.OrdinalIgnoreCase) ? value : value.Trim() + "s", out int ms) && ms > 0)
            {
                int kept = Math.Clamp(ms, VoiceSlotRules.MinNominalMs, VoiceSlotRules.MaxNominalMs);
                InputProblem = kept == ms ? "" : $"Durée ramenée à {ClockPlanner.Time(kept)} (de {ClockPlanner.Time(VoiceSlotRules.MinNominalMs)} à {ClockPlanner.Time(VoiceSlotRules.MaxNominalMs)}).";
                DurationMs = kept;
            }
            else InputProblem = $"« {value.Trim()} » n'est pas une durée (m:ss ou secondes) : la durée reste {(DurationMs is { } d ? ClockPlanner.Time(d) : "0:20 (vide)")}.";
            OnPropertyChanged(nameof(DurationText));
        }
    }

    /// <summary>Cible de la liste de l'horloge (pose par l'editeur) : une heure dite au-dela se dit des la sortie du champ.</summary>
    public int TargetMs { get; set; } = ClockPlanner.HourMs;

    /// <summary>Efface les messages de saisie du creneau et de ses cas (creneau quitte, modifications abandonnees).</summary>
    public void ClearInputProblems()
    {
        InputProblem = "";
        foreach (var b in Branches) b.InputProblem = "";
    }
    /// <summary>« vide = 0:20 », ou la duree retenue quand elle a ete ramenee dans ses bornes.</summary>
    public string DurationHint => DurationMs is null ? $"vide = {ClockPlanner.Time(VoiceSlotRules.DefaultNominalMs)}" : $"de {ClockPlanner.Time(VoiceSlotRules.MinNominalMs)} à {ClockPlanner.Time(VoiceSlotRules.MaxNominalMs)}";

    partial void OnKindChanged(ClockSlotKind value)
    {
        if (value == ClockSlotKind.Marker && Timing == 0) Timing = 1;
        if (value == ClockSlotKind.AutoHook && MaxItems is null) MaxItems = ClockPlanner.DefaultHooks;
        if (value != ClockSlotKind.Item) IsPickingItem = false;
        if (value == ClockSlotKind.Condition) SeedBranches();
        OnPropertyChanged(nameof(IsChained));
        OnPropertyChanged(nameof(IsHard));
    }

    partial void OnScreenListChanged(LogListDto? value)
    {
        if (value is not null) ScreenListId = value.Id;
        OnPropertyChanged(nameof(ScreenListText));
    }

    partial void OnCategoryChanged(CategoryDto? value)
        => Source = value is null ? NoSource : Source.CategoryId == value.Id ? Source : new PickSourceDto(value.Id, null, null, null, null, null, null, null);

    partial void OnItemSearchChanged(string value) { if (IsPickingItem) SearchTask = SearchAsync(value); }

    protected override void OnPropertyChanged(PropertyChangedEventArgs e)
    {
        base.OnPropertyChanged(e);
        if (e.PropertyName is not { } n) return;
        if (ReadingInputs.Contains(n))
        {
            base.OnPropertyChanged(new PropertyChangedEventArgs(nameof(Headline)));
            base.OnPropertyChanged(new PropertyChangedEventArgs(nameof(SourceText)));
            base.OnPropertyChanged(new PropertyChangedEventArgs(nameof(TimingText)));
            base.OnPropertyChanged(new PropertyChangedEventArgs(nameof(Summary)));
            base.OnPropertyChanged(new PropertyChangedEventArgs(nameof(GapText)));
            base.OnPropertyChanged(new PropertyChangedEventArgs(nameof(IsOverrun)));
        }
        if (Editable.Contains(n)) Edited?.Invoke(this, n);
    }

    public ClockSlotDto ToDto(int position)
    {
        bool usesSource = Kind is ClockSlotKind.Pick or ClockSlotKind.Fill;
        bool usesTemplate = Kind is ClockSlotKind.Template or ClockSlotKind.Fill;
        return new ClockSlotDto(Id, position, Kind, string.IsNullOrWhiteSpace(Label) ? null : Label.Trim(), OffsetMs, Timing,
            Kind == ClockSlotKind.Item ? MediaItemId : null, usesTemplate ? Template.Id : null, usesSource ? Source : NoSource,
            Kind == ClockSlotKind.Fill ? FillUntilMs : null, ShowsMaxItems ? MaxItems : null, ShowsBlock ? Block : 1,
            Kind == ClockSlotKind.ListInsert ? ScreenList?.Id ?? ScreenListId : null,
            Kind == ClockSlotKind.VoiceTrack ? DurationMs : null,
            Kind == ClockSlotKind.Condition ? Branches.Select(b => b.ToDto()).ToList() : null);
    }

    /// <summary>Copie sans identifiant (Ctrl+D, duplication d'horloge).</summary>
    public ClockSlotViewModel Copy() => new(ToDto(0) with { Id = 0 }, Category, Template, ScreenList) { MediaTitle = MediaTitle, MediaDurationMs = MediaDurationMs, ItemSearcher = ItemSearcher, SearchDelayMs = SearchDelayMs, Choices = Choices };

    public void ApplyPlan(ClockPlanner.SlotPlan plan, int index)
    {
        Index = index;
        StartMs = plan.StartMs;
        EndMs = plan.EndMs;
        PlannedMs = plan.LengthMs;
        IsEstimated = plan.IsEstimated;
        GapMs = plan.GapMs;
    }

    public void SetItemInfo(long id, string title, int? durationMs) { if (MediaItemId == id) { MediaTitle = title; MediaDurationMs = durationMs; } }

    // ------------------------------------------------------------------ element fixe : recherche en ligne

    [RelayCommand]
    private void OpenItemPicker()
    {
        if (ItemSearcher is null) { ItemSearchStatus = "Médiathèque indisponible : l'élément ne peut pas être choisi depuis ce poste"; IsPickingItem = true; return; }
        IsPickingItem = true;
        SearchTask = SearchAsync(ItemSearch);
    }

    [RelayCommand]
    private void CloseItemPicker() { IsPickingItem = false; _searchCts?.Cancel(); }

    /// <summary>Prend l'element choisi : identifiant, titre, temps d'antenne (jusqu'au segue, sinon au cue-out : la mesure du generateur), et referme la recherche.</summary>
    [RelayCommand]
    private void PickItem(MediaItemDto? item)
    {
        if (item is null) return;
        MediaTitle = ItemTitle(item);
        MediaDurationMs = AirLength(item);
        MediaItemId = item.Id;
        IsPickingItem = false;
    }

    public static string ItemTitle(MediaItemDto item) => TimeText.ItemLabel(item.Artist, item.Title);
    public static int AirLength(MediaItemDto item) => Radio.Automation.AirTime.LineMs(item.Kind, item.FilePath, item.Cues, item.DurationMs);

    private async Task SearchAsync(string text)
    {
        if (ItemSearcher is null) return;
        _searchCts?.Cancel();
        var cts = _searchCts = new CancellationTokenSource();
        try
        {
            if (SearchDelayMs > 0) await Task.Delay(SearchDelayMs, cts.Token);
            ItemSearchStatus = "recherche…";
            var rows = await ItemSearcher(text.Trim(), cts.Token);
            if (cts.IsCancellationRequested) return;
            ItemResults.Clear();
            foreach (var r in rows.Take(40)) ItemResults.Add(r);
            ItemSearchStatus = rows.Count == 0 ? "aucun élément" : rows.Count > 40 ? $"40 premiers sur {rows.Count} · précisez la recherche" : $"{rows.Count} élément{(rows.Count > 1 ? "s" : "")} · {ShortcutCatalog.Display("Return")} ou clic = prendre";
        }
        catch (OperationCanceledException) { }
        catch (Exception ex) { ItemSearchStatus = "Recherche impossible : " + ex.Message; }
    }
}

/// <summary>
/// Listes de choix du volet d'un creneau : categories, sequences (« Aucune séquence » en tete), ecrans (listes separees). Une instance par
/// editeur d'horloges, partagee par tous ses creneaux (<see cref="ClockSlotViewModel.Choices"/>).
/// </summary>
public sealed class ClockSlotChoices
{
    public ObservableCollection<CategoryDto> Categories { get; } = new();
    public ObservableCollection<SequenceChoice> Sequences { get; } = new();
    public ObservableCollection<LogListDto> ScreenLists { get; } = new();
    /// <summary>Natures proposees (liste du volet, menu d'ajout) : les neuf, puis « Condition », grisee face a un serveur de moins de 1.30.</summary>
    public ObservableCollection<ClockKindInfo> Kinds { get; } = new(ClockPlanner.KindsFor(false));
}

/// <summary>Une horloge dans la liste de gauche : code, nom, couleur, liste (ecran) et resume du compteur de temps.</summary>
public sealed class ClockRowViewModel
{
    public ClockRowViewModel(ClockDto dto, string listCode, string summary, string detail = "") { Dto = dto; ListCode = listCode; Summary = summary; Detail = detail; }
    public ClockDto Dto { get; }
    public int Id => Dto.Id;
    public string Code => Dto.Code;
    public string Name => Dto.Name;
    public string? Color => Dto.Color;
    /// <summary>Code de la liste separee (« PUB15 ») ; vide pour la liste principale.</summary>
    public string ListCode { get; }
    public bool HasList => ListCode.Length > 0;
    public string Summary { get; }
    /// <summary>Total planifie et ecart (infobulle).</summary>
    public string Detail { get; }
    public string Tooltip => $"{Code} · {Name}{(HasList ? " · liste " + ListCode : "")}\n{Summary}{(Detail.Length > 0 ? "\n" + Detail : "")}";
}

/// <summary>
/// Onglet HORLOGES de la fenetre Programmation : la liste des horloges de la station, l'horloge affichee (code, nom, couleur,
/// liste, notes), la liste de ses creneaux en lecture et le volet d'edition du creneau choisi, le compteur de temps (vue de l'heure
/// proportionnelle, total, ecart a la cible), clavier (Inser, Ctrl+D, Suppr, Ctrl+↑/↓, Ctrl+S, F2), glisser-deposer, creation,
/// duplication, renommage, suppression. Sans framework d'interface : testable.
/// </summary>
public sealed partial class ClockEditorViewModel : ObservableObject
{
    private static readonly Regex HexColor = new("^#[0-9A-Fa-f]{6}$", RegexOptions.Compiled);
    private readonly ILogStore _store;
    private readonly IDialogService _dialogs;
    private readonly int _stationId;
    private readonly IMediaStore? _media;
    private readonly int _searchDelayMs;
    private readonly Dictionary<long, (string Title, int DurationMs)> _items = new();
    private readonly Dictionary<int, int> _categoryAverages = new();
    private readonly HashSet<int> _averagesAsked = new();
    private readonly HashSet<long> _itemsAsked = new();
    private List<MusicTemplateDto> _templates = new();
    private bool _loadingSelection;

    public ClockEditorViewModel(ILogStore store, IDialogService dialogs, int stationId, IMediaStore? media = null, int searchDelayMs = 250)
    {
        _store = store;
        _dialogs = dialogs;
        _stationId = stationId;
        _media = media;
        _searchDelayMs = searchDelayMs;
        Sequences.Add(SequenceChoice.None);
        RefreshKinds();
        var now = DateTime.Now;
        _previewDay = PreviewDays.First(d => d.Day == now.DayOfWeek);
        _previewHour = PreviewHours[now.Hour];
        Slots.CollectionChanged += (_, _) => { OnPropertyChanged(nameof(HasSlots)); OnPropertyChanged(nameof(SelectedSlotHeader)); };
    }

    /// <summary>Une horloge vient d'etre enregistree (la grille recharge ses horloges).</summary>
    public event Action<ClockDto>? Saved;
    /// <summary>Une horloge vient d'etre supprimee.</summary>
    public event Action<int>? Deleted;
    /// <summary>Le programmateur veut retourner a la grille.</summary>
    public event Action? GridRequested;
    /// <summary>La vue doit donner le focus au champ du nom (Renommer, F2) : elle deplie les proprietes de l'horloge.</summary>
    public event Action? RenameRequested;

    public ObservableCollection<ClockRowViewModel> Clocks { get; } = new();
    /// <summary>Listes de choix du volet, que chaque creneau porte (<see cref="ClockSlotViewModel.Choices"/>).</summary>
    public ClockSlotChoices Choices { get; } = new();
    public ObservableCollection<CategoryDto> Categories => Choices.Categories;
    public ObservableCollection<SequenceChoice> Sequences => Choices.Sequences;
    public ObservableCollection<LogListDto> Lists { get; } = new();
    /// <summary>Listes separees (ecrans PUB15, PUB45…) proposees par un creneau Ecran.</summary>
    public ObservableCollection<LogListDto> ScreenLists => Choices.ScreenLists;
    public ObservableCollection<ClockSlotViewModel> Slots { get; } = new();
    public IReadOnlyList<ClockKindInfo> Kinds => ClockPlanner.Kinds;
    public IReadOnlyList<ClockPlanner.TimingChoice> Timings => ClockPlanner.Timings;
    public IReadOnlyList<string> Palette => ClockPlanner.Palette;

    [ObservableProperty][NotifyPropertyChangedFor(nameof(HasClocks))] private ClockRowViewModel? _selected;
    [ObservableProperty][NotifyPropertyChangedFor(nameof(Title))] private string _code = "";
    [ObservableProperty][NotifyPropertyChangedFor(nameof(Title))] private string _name = "";
    [ObservableProperty] private string _color = ClockPlanner.Palette[0];
    [ObservableProperty] private string _notes = "";
    [ObservableProperty][NotifyPropertyChangedFor(nameof(TargetMs), nameof(TargetText), nameof(Subtitle))] private LogListDto? _selectedList;
    [ObservableProperty][NotifyPropertyChangedFor(nameof(SelectedSlotIndex), nameof(HasSelectedSlot), nameof(SelectedSlotHeader))][NotifyCanExecuteChangedFor(nameof(DuplicateSlotCommand), nameof(RemoveSlotCommand), nameof(MoveSlotUpCommand), nameof(MoveSlotDownCommand))] private ClockSlotViewModel? _selectedSlot;
    [ObservableProperty][NotifyPropertyChangedFor(nameof(Title))][NotifyCanExecuteChangedFor(nameof(DuplicateCommand), nameof(DeleteCommand), nameof(GoToGridCommand))] private bool _isNew;
    [ObservableProperty][NotifyCanExecuteChangedFor(nameof(SaveCommand), nameof(RevertCommand))][NotifyPropertyChangedFor(nameof(DirtyText))] private bool _isDirty;
    [ObservableProperty][NotifyCanExecuteChangedFor(nameof(SaveCommand), nameof(RevertCommand), nameof(NewCommand), nameof(DuplicateCommand), nameof(DeleteCommand))] private bool _isBusy;
    [ObservableProperty] private string _status = "";
    [ObservableProperty] private bool _hasError;
    [ObservableProperty] private bool _loaded;

    // Compteur de temps
    [ObservableProperty] private IReadOnlyList<ClockPlanner.Segment> _segments = Array.Empty<ClockPlanner.Segment>();
    [ObservableProperty][NotifyPropertyChangedFor(nameof(PlannedText))] private int _plannedMs;
    [ObservableProperty] private string _balanceText = "";
    /// <summary>Etat seul : À L'HEURE, MANQUE, DÉBORDE, SANS CIBLE.</summary>
    [ObservableProperty] private string _balanceState = "";
    /// <summary>Badge de l'en-tete : l'etat et, en cas de probleme, la valeur (« MANQUE 1:30 »).</summary>
    [ObservableProperty] private string _balanceBadge = "";
    [ObservableProperty] private bool _isOver;
    [ObservableProperty] private bool _isUnder;
    [ObservableProperty] private bool _isOnTime;
    [ObservableProperty] private bool _hasTarget;
    [ObservableProperty][NotifyPropertyChangedFor(nameof(Subtitle))] private string _slotCountText = "";
    /// <summary>Recherches en cours dans la mediatheque (durees d'elements fixes, moyennes de categories) ; les tests l'attendent.</summary>
    public Task LookupTask { get; private set; } = Task.CompletedTask;

    // Apercu des creneaux Condition (contrat 1.30) : un jour et une heure, maintenant par defaut
    public static IReadOnlyList<PreviewDayChoice> PreviewDays { get; } = ClockBranchViewModel.WeekOrder
        .Select(d => new PreviewDayChoice(d, new[] { "dimanche", "lundi", "mardi", "mercredi", "jeudi", "vendredi", "samedi" }[(int)d])).ToList();
    public static IReadOnlyList<PreviewHourChoice> PreviewHours { get; } = Enumerable.Range(0, 24).Select(h => new PreviewHourChoice(h, $"{h:00}:00")).ToList();
    private PreviewDayChoice _previewDay;
    private PreviewHourChoice _previewHour;
    /// <summary>Jour de l'apercu ; un null venu de la liste est ignore.</summary>
    public PreviewDayChoice? PreviewDay { get => _previewDay; set { if (value is not null && value != _previewDay) { _previewDay = value; OnPropertyChanged(); PreviewChanged(); } } }
    /// <summary>Heure de l'apercu ; un null venu de la liste est ignore.</summary>
    public PreviewHourChoice? PreviewHour { get => _previewHour; set { if (value is not null && value != _previewHour) { _previewHour = value; OnPropertyChanged(); PreviewChanged(); } } }
    /// <summary>
    /// L'apercu a change : l'horloge affichee est recomptee, et les resumes de la liste des horloges (« 3 créneaux · à l'heure »), comptes a l'heure de
    /// l'apercu, sont refaits si une horloge a une condition.
    /// </summary>
    private void PreviewChanged()
    {
        Recalculate();
        if (Clocks.Any(c => ClockConditions.HasCondition(c.Dto.Slots))) RefreshRowSummaries();
    }
    /// <summary>Choisit l'heure de l'apercu (tests, raccourcis) : jour de la semaine et heure pleine.</summary>
    public void Preview(DayOfWeek day, int hour) { PreviewDay = PreviewDays.First(d => d.Day == day); PreviewHour = PreviewHours[Math.Clamp(hour, 0, 23)]; }
    /// <summary>Debut local de l'heure d'apercu : une semaine de reference (le dimanche 7 janvier 2024), sans changement d'heure.</summary>
    public DateTime PreviewHourStart => new DateTime(2024, 1, 7, 0, 0, 0, DateTimeKind.Unspecified).AddDays((int)_previewDay.Day).AddHours(_previewHour.Hour);
    /// <summary>L'horloge affichee a au moins un creneau Condition : le cadran montre l'apercu.</summary>
    [ObservableProperty] private bool _hasCondition;
    /// <summary>
    /// Ce que l'apercu retient, un creneau Condition par ligne : « Créneau 2 · cas 1 (sam, dim 07:00–12:00) : Le son de votre été · jugé
    /// à +00:00 ».
    /// </summary>
    [ObservableProperty] private string _previewText = "";

    public string Title => IsNew ? "Nouvelle horloge" : string.IsNullOrWhiteSpace(Code) ? "Horloge" : $"Horloge {Code.ToUpperInvariant()}{(Name.Length > 0 ? " · " + Name : "")}";
    /// <summary>
    /// Contexte de l'en-tete : la liste, les creneaux, le total planifie et l'ecart, la cible (« Liste principale · 6 créneaux dont 2 repères ·
    /// 1:00:00 planifié (écart +0:00) · cible 1:00:00 »).
    /// </summary>
    public string Subtitle => $"{SelectedList?.Name ?? "Liste principale"} · {SlotCountText} · {(HasTarget ? $"{PlannedText} planifié (écart {TimeText.Signed((long)PlannedMs - TargetMs)}) · {TargetText}" : $"{PlannedText} planifié · {TargetText}")}";
    /// <summary>Infobulle du badge : ce que veut dire l'etat et la tolerance.</summary>
    public string BalanceTooltip => !HasTarget ? "Écran sans durée cible : seul le total planifié compte."
        : $"Total planifié {PlannedText} pour une cible de {ClockPlanner.Time(TargetMs)} (écart {TimeText.Signed((long)PlannedMs - TargetMs)}) ; à l'heure à 30 s près, comme le générateur.";
    public string DirtyText => IsDirty ? "non enregistrée" : "";
    public int TargetMs => ClockPlanner.TargetFor(SelectedList);
    public string TargetText => TargetMs > 0 ? $"cible {ClockPlanner.Time(TargetMs)}" : "écran sans durée cible";
    public string PlannedText => ClockPlanner.Time(PlannedMs);
    public int SelectedSlotIndex => SelectedSlot is null ? -1 : Slots.IndexOf(SelectedSlot);
    public int ListId => SelectedList?.Id ?? LogListDto.MainId;
    public bool HasClocks => Clocks.Count > 0;
    public bool HasSlots => Slots.Count > 0;
    public bool HasSelectedSlot => SelectedSlot is not null;
    /// <summary>En-tete du volet : « Créneau 3 sur 10 ».</summary>
    public string SelectedSlotHeader => SelectedSlot is null ? "" : $"Créneau {Slots.IndexOf(SelectedSlot) + 1} sur {Slots.Count}";

    partial void OnCodeChanged(string value) => Touch();
    partial void OnNameChanged(string value) => Touch();
    partial void OnColorChanged(string value) => Touch();
    partial void OnNotesChanged(string value) => Touch();
    partial void OnSelectedListChanged(LogListDto? value) { Touch(); RefreshKinds(); if (!_loadingSelection) Recalculate(); }
    private void Touch() { if (!_loadingSelection) IsDirty = true; }

    /// <summary>Natures proposees : « Condition » grisee face a un serveur de moins de 1.30, ou dans l'horloge d'un ecran (liste autre que la principale).</summary>
    private void RefreshKinds()
    {
        var kinds = ClockPlanner.KindsFor(_store.SupportsConditionSlots, ListId == LogListDto.MainId);
        if (Choices.Kinds.SequenceEqual(kinds)) return;
        Refill(Choices.Kinds, kinds);
        foreach (var s in Slots) s.RefreshKindChoice(); // la liste du volet retrouve la nature du creneau dans la liste refaite
    }

    /// <summary>Changer d'horloge, en creer ou en dupliquer une avec des modifications en cours : on demande, en nommant ce qui serait perdu.</summary>
    private Task<bool> ConfirmDiscardAsync()
    {
        ApplyPendingInput(); // une heure tapee mais pas encore appliquee compte comme une modification : la confirmation la protege aussi
        return ConfirmDiscardOnlyAsync();
    }

    private Task<bool> ConfirmDiscardOnlyAsync()
        => !IsDirty ? Task.FromResult(true) : _dialogs.ConfirmAsync(IsNew ? "Abandonner la nouvelle horloge ?" : $"Abandonner les modifications de l'horloge {Code.Trim().ToUpperInvariant()} ?",
            "Les changements faits depuis le dernier enregistrement seront perdus.", "Abandonner les modifications", ConfirmSeverity.Destructive, "Continuer l'édition");

    /// <summary>Changement d'horloge en attente d'une reponse (client Avalonia : dialogue dans la fenetre) ; les tests l'attendent.</summary>
    public Task PendingSelection { get; private set; } = Task.CompletedTask;

    partial void OnSelectedChanged(ClockRowViewModel? oldValue, ClockRowViewModel? newValue)
    {
        if (_loadingSelection || newValue is null) return;
        var stayOn = IsNew ? null : oldValue;
        PendingSelection = SelectionGuard.Apply(ConfirmDiscardAsync(),
            () => { if (Clocks.Contains(newValue)) { IsDirty = false; Edit(newValue.Dto, asNew: false); } },
            () => { _loadingSelection = true; try { Selected = stayOn; } finally { _loadingSelection = false; } });
    }

    // ------------------------------------------------------------------ chargement

    public async Task LoadAsync()
    {
        IsBusy = true;
        try
        {
            // Tout est lu avant de toucher aux listes de choix : une lecture qui echoue en route ne laisse pas l'horloge affichee sans ses listes.
            var categories = (await _store.GetCategoriesAsync(_stationId)).OrderBy(c => c.Kind == ItemKind.Music ? 0 : 1).ThenBy(c => c.Code).ToList();
            var templates = (await _store.GetTemplatesAsync(_stationId)).OrderBy(t => t.Code).ToList();
            var lists = (await _store.GetListsAsync(_stationId)).OrderBy(l => l.IsMain ? -1 : l.SortOrder).ToList();
            if (lists.Count == 0) lists.Add(LogListDto.Main(_stationId));
            int? keep = Selected?.Id;
            var clocks = await _store.GetClocksAsync(_stationId);
            // Listes de choix relues sans toucher a l'horloge affichee : une liste qui n'a pas change n'est pas videe (ses listes
            // deroulantes gardent leur choix) ; une liste qui change ne marque pas l'horloge modifiee, reconstruite juste apres.
            _loadingSelection = true;
            try
            {
                _templates = templates;
                Refill(Categories, categories);
                Refill(Sequences, templates.Select(t => new SequenceChoice(t.Id, t.Code, t.Name)).Prepend(SequenceChoice.None).ToList());
                Refill(Lists, lists);
                Refill(ScreenLists, lists.Where(l => !l.IsMain).ToList());
                RefreshKinds();
            }
            finally { _loadingSelection = false; }
            RebuildRows(clocks);
            var pick = Clocks.FirstOrDefault(c => c.Id == keep) ?? Clocks.FirstOrDefault();
            if (pick is not null) Edit(pick.Dto, asNew: false); else StartNew();
            Loaded = true;
            if (Clocks.Count > 0) SetStatus("", false);
        }
        catch (Exception ex) { SetStatus("Horloges indisponibles : " + ex.Message, true); }
        finally { IsBusy = false; }
    }

    /// <summary>Remplace le contenu d'une liste de choix, sauf s'il n'a pas change (enregistrements compares par valeur).</summary>
    private static void Refill<T>(ObservableCollection<T> target, IReadOnlyList<T> items)
    {
        if (target.SequenceEqual(items)) return;
        target.Clear();
        foreach (var item in items) target.Add(item);
    }

    /// <summary>Un creneau de l'horloge affichee (modifiee ou non) cite cette sequence (l'onglet SÉQUENCES ne la laisse pas supprimer tant que ce n'est pas enregistre).</summary>
    public bool CitesSequence(int sequenceId) => Slots.Any(s => s.ShowsTemplate && s.Template.Id == sequenceId);

    /// <summary>
    /// Relit les sequences proposees aux creneaux (une sequence vient d'etre supprimee dans SÉQUENCES) sans toucher a l'horloge en cours d'edition :
    /// ses modifications restent. Un creneau qui cite une sequence disparue le dit (« séquence supprimée ») au lieu de la garder comme si de rien
    /// n'etait ; l'enregistrer serait refuse par le serveur. Sans reponse, la liste reste telle quelle.
    /// </summary>
    public async Task RefreshSequencesAsync()
    {
        List<MusicTemplateDto> templates;
        try { templates = (await _store.GetTemplatesAsync(_stationId)).OrderBy(t => t.Code).ToList(); }
        catch (Exception) { return; }
        _loadingSelection = true;
        try
        {
            _templates = templates;
            Refill(Sequences, templates.Select(t => new SequenceChoice(t.Id, t.Code, t.Name)).Prepend(SequenceChoice.None).ToList());
            foreach (var slot in Slots.Where(s => s.Template.Id is { } id && !s.Template.IsDeleted && templates.All(t => t.Id != id)).ToList())
                slot.Template = SequenceChoice.Deleted(slot.Template.Id!.Value);
        }
        finally { _loadingSelection = false; }
        Recalculate();
        RefreshRowSummaries();
    }

    /// <summary>Change ailleurs (contrat 1.14), rien en attente ici : horloges et listes de choix relues, horloge et creneau choisis gardes.</summary>
    public async Task ReloadFromServerAsync()
    {
        int slot = SelectedSlotIndex;
        var (status, error) = (Status, HasError);
        await LoadAsync();
        if (slot >= 0 && slot < Slots.Count) SelectedSlot = Slots[slot];
        // La relecture en silence ne fait pas taire la ligne d'etat : un refus de saisie dit juste avant reste lisible (sauf si la relecture echoue).
        if (!HasError && Status.Length == 0 && status.Length > 0) SetStatus(status, error);
    }

    /// <summary>Ouvre l'onglet sur une horloge precise (depuis la grille) ; charge d'abord si necessaire.</summary>
    public async Task OpenAsync(int clockId)
    {
        if (!Loaded) await LoadAsync();
        SelectClock(clockId);
    }

    public void SelectClock(int clockId)
    {
        var row = Clocks.FirstOrDefault(c => c.Id == clockId);
        if (row is not null && !ReferenceEquals(row, Selected)) Selected = row;
    }

    private void RebuildRows(IEnumerable<ClockDto> clocks)
    {
        _loadingSelection = true;
        try
        {
            var keep = Selected?.Id;
            Clocks.Clear();
            foreach (var c in clocks.OrderBy(c => c.LogListId == 0 ? -1 : c.LogListId).ThenBy(c => c.Code, StringComparer.OrdinalIgnoreCase))
                Clocks.Add(new ClockRowViewModel(c, c.LogListId == 0 ? "" : Lists.FirstOrDefault(l => l.Id == c.LogListId)?.Code ?? $"liste #{c.LogListId}", ClockPlanner.Summary(c, Lists.FirstOrDefault(l => l.Id == c.LogListId), Context()), ClockPlanner.Detail(c, Lists.FirstOrDefault(l => l.Id == c.LogListId), Context())));
            Selected = Clocks.FirstOrDefault(c => c.Id == keep);
            OnPropertyChanged(nameof(HasClocks));
        }
        finally { _loadingSelection = false; }
    }

    private void Edit(ClockDto dto, bool asNew)
    {
        _loadingSelection = true;
        try
        {
            Selected = asNew ? null : Clocks.FirstOrDefault(c => c.Id == dto.Id);
            IsNew = asNew;
            Code = asNew ? "" : dto.Code;
            Name = asNew && dto.Id != 0 ? dto.Name + " (copie)" : dto.Name;
            Color = string.IsNullOrWhiteSpace(dto.Color) ? ClockPlanner.Palette[Clocks.Count % ClockPlanner.Palette.Count] : dto.Color;
            Notes = dto.Notes ?? "";
            SelectedList = Lists.FirstOrDefault(l => l.Id == dto.LogListId) ?? Lists.FirstOrDefault();
            foreach (var s in Slots) s.Edited -= OnSlotEdited;
            Slots.Clear();
            foreach (var s in dto.Slots.OrderBy(s => s.Position)) Slots.Add(Wrap(asNew ? s with { Id = 0 } : s));
            SelectedSlot = Slots.FirstOrDefault();
            IsDirty = false;
        }
        finally { _loadingSelection = false; }
        Recalculate();
        LookupTask = ResolveLookupsAsync();
    }

    private ClockSlotViewModel Wrap(ClockSlotDto dto)
    {
        var vm = new ClockSlotViewModel(dto, Categories.FirstOrDefault(c => c.Id == dto.Source.CategoryId), Sequences.FirstOrDefault(s => s.Id == dto.MusicTemplateId) ?? SequenceChoice.None,
            dto.LogListId is { } lid ? ScreenLists.FirstOrDefault(l => l.Id == lid) : null)
        {
            ItemSearcher = _media is null ? null : SearchItemsAsync,
            SearchDelayMs = _searchDelayMs,
            Choices = Choices,
        };
        if (dto.MediaItemId is { } id && _items.TryGetValue(id, out var known)) vm.SetItemInfo(id, known.Title, known.DurationMs);
        vm.Edited += OnSlotEdited;
        return vm;
    }

    private async Task<IReadOnlyList<MediaItemDto>> SearchItemsAsync(string text, CancellationToken ct)
    {
        if (_media is null) return Array.Empty<MediaItemDto>();
        var page = await _media.PageAsync(new MediaQueryDto(Text: text.Length == 0 ? null : text, Take: 60), ct);
        return page.Items.Where(i => !i.IsMissing).ToList();
    }

    private void OnSlotEdited(ClockSlotViewModel slot, string property)
    {
        if (_loadingSelection) return;
        IsDirty = true;
        if (slot.MediaItemId is { } id && slot.MediaDurationMs is { } d && !_items.ContainsKey(id)) _items[id] = (slot.MediaTitle, d); // element choisi en ligne : sa duree compte tout de suite
        foreach (var b in slot.Branches)
            if (b.MediaItemId is { } bid && b.MediaDurationMs is { } bd && !_items.ContainsKey(bid)) _items[bid] = (b.MediaTitle, bd);
        Recalculate();
        if (property is nameof(ClockSlotViewModel.MediaItemId) or nameof(ClockSlotViewModel.Category) or nameof(ClockSlotViewModel.Kind) or nameof(ClockSlotViewModel.Branches)) LookupTask = ResolveLookupsAsync();
    }

    // ------------------------------------------------------------------ compteur de temps

    private ClockPlanner.Context Context() => new()
    {
        ConditionHour = PreviewHourStart,
        ItemDuration = id => _items.TryGetValue(id, out var v) ? v.DurationMs : null,
        ItemTitle = id => _items.TryGetValue(id, out var v) ? v.Title : null,
        CategoryAverage = c => _categoryAverages.TryGetValue(c, out int a) ? a : null,
        CategoryCode = c => Categories.FirstOrDefault(x => x.Id == c)?.Code,
        CategoryColor = c => Categories.FirstOrDefault(x => x.Id == c)?.Color,
        TemplateCode = t => _templates.FirstOrDefault(x => x.Id == t)?.Code,
        ScreenList = id => Lists.FirstOrDefault(l => l.Id == id) is { } l ? (l.Name, l.TargetMs) : null,
        TemplateBlockCount = (t, b) =>
        {
            var tpl = _templates.FirstOrDefault(x => x.Id == t);
            if (tpl is null) return null;
            int n = tpl.Slots.Count(s => s.Block == b);
            return n > 0 ? n : tpl.Slots.Count > 0 ? tpl.Slots.Count : null; // bloc absent = toute la sequence (ADR-0025)
        },
    };

    /// <summary>Recompte l'heure : debut / fin de chaque creneau, segments de la vue, total et ecart a la cible.</summary>
    public void Recalculate()
    {
        var dtos = Slots.Select((s, i) => s.ToDto(i)).ToList();
        var plan = ClockPlanner.Compute(dtos, TargetMs, Context());
        for (int i = 0; i < Slots.Count; i++) { Slots[i].TargetMs = TargetMs; Slots[i].ApplyPlan(plan.Slots[i], i); }
        Segments = plan.Segments;
        PlannedMs = plan.PlannedMs;
        BalanceText = plan.BalanceText;
        BalanceState = plan.StateLabel;
        BalanceBadge = plan.StateText;
        IsOver = plan.IsOver;
        IsUnder = plan.IsUnder;
        IsOnTime = plan.IsOnTime;
        HasTarget = plan.HasTarget;
        // Un seul vocabulaire : chaque ligne de la liste est un creneau (un repere aussi, il a son numero) ; « 11 créneaux dont 1 repère »
        // dans l'en-tete, « Créneau 1 sur 11 » dans le volet.
        int n = Slots.Count, m = Slots.Count(s => s.IsMarker);
        SlotCountText = n == 0 ? "aucun créneau" : $"{n} créneau{(n > 1 ? "x" : "")}{(m > 0 ? $" dont {m} repère{(m > 1 ? "s" : "")}" : "")}";
        OnPropertyChanged(nameof(Subtitle));
        ApplyConditions(dtos, plan);
        OnPropertyChanged(nameof(BalanceTooltip));
        OnPropertyChanged(nameof(SelectedSlotIndex));
        OnPropertyChanged(nameof(SelectedSlotHeader));
    }

    /// <summary>
    /// Creneaux Condition : position jugee (la regle du serveur, ClockConditions.JudgedOffsetsMs), heures de la semaine atteintes par chaque cas
    /// (ClockConditions.Hits), cas retenu pour l'apercu, et l'ecart qui compte entre le depart estime d'un creneau enchaine et sa position jugee.
    /// </summary>
    private void ApplyConditions(List<ClockSlotDto> dtos, ClockPlanner.Plan plan)
    {
        var verdicts = ClockPlanner.Judge(dtos, TargetMs, PreviewHourStart);
        var lines = new List<string>();
        for (int i = 0; i < Slots.Count; i++)
        {
            if (verdicts[i] is not { } v) continue;
            var slot = Slots[i];
            var hits = ClockConditions.Hits(dtos, i, ClockPlanner.JudgingTarget(TargetMs));
            bool drift = slot.Timing == 0 && ClockPlanner.CaseShifts(dtos[i].Branches, v.OffsetMs, plan.Slots[i].StartMs);
            slot.ApplyCondition(v.OffsetMs, hits, v.Branch, drift);
            string chosen = v.Branch >= 0 && v.Branch < slot.Branches.Count
                ? (slot.Branches[v.Branch] is { IsOtherwise: true } o ? $"sinon : {o.ContentText}" : $"cas {v.Branch + 1} ({slot.Branches[v.Branch].Description})")
                : "aucun cas ne correspond";
            lines.Add($"Créneau {i + 1} · {chosen} · {slot.JudgedText}");
        }
        HasCondition = lines.Count > 0;
        PreviewText = string.Join("\n", lines);
    }

    /// <summary>Complete ce que la mediatheque sait : titre et duree des elements fixes, moyenne de duree d'antenne des categories tirees.</summary>
    private async Task ResolveLookupsAsync()
    {
        if (_media is null) return;
        bool changed = false;
        try
        {
            // Elements fixes : ceux des creneaux, et ceux des cas des creneaux Condition (leur titre se lit dans la ligne, leur duree compte dans l'apercu).
            var fixedItems = Slots.Where(s => s.Kind == ClockSlotKind.Item && s.MediaItemId is not null).Select(s => (s.MediaItemId!.Value, (Action<long, string, int?>)s.SetItemInfo))
                .Concat(Slots.Where(s => s.Kind == ClockSlotKind.Condition).SelectMany(s => s.Branches).Where(b => b.Content == ClockSlotKind.Item && b.MediaItemId is not null)
                    .Select(b => (b.MediaItemId!.Value, (Action<long, string, int?>)b.SetItemInfo))).ToList();
            foreach (var (id, setInfo) in fixedItems)
            {
                if (_items.TryGetValue(id, out var known)) { setInfo(id, known.Title, known.DurationMs); continue; }
                if (!_itemsAsked.Add(id)) continue;
                var d = await _media.DetailAsync(id);
                if (d is null) continue;
                int air = Radio.Automation.AirTime.LineMs(d.Kind, d.FilePath, d.Cues, d.DurationMs); // la mesure du generateur : jusqu'au segue
                string title = TimeText.ItemLabel(d.Artist, d.Title);
                _items[id] = (title, air);
                foreach (var (same, set) in fixedItems.Where(f => f.Item1 == id)) set(same, title, air);
                changed = true;
            }
            foreach (int cat in Slots.Where(s => s.Kind is ClockSlotKind.Pick or ClockSlotKind.Fill && s.Category is not null).Select(s => s.Category!.Id)
                .Concat(Slots.Where(s => s.Kind == ClockSlotKind.Condition).SelectMany(s => s.Branches).Where(b => b.Content == ClockSlotKind.Pick && b.Category is not null).Select(b => b.Category!.Id))
                .Distinct().ToList())
            {
                if (_categoryAverages.ContainsKey(cat) || !_averagesAsked.Add(cat)) continue;
                var page = await _media.PageAsync(new MediaQueryDto(CategoryId: cat, Take: 200));
                var lengths = page.Items.Where(i => !i.IsMissing).Select(ClockSlotViewModel.AirLength).Where(l => l > 0).ToList();
                if (lengths.Count == 0) continue;
                _categoryAverages[cat] = (int)lengths.Average();
                changed = true;
            }
        }
        catch (Exception) { /* estimations par defaut : la mediatheque n'est pas indispensable pour editer */ }
        if (changed) { Recalculate(); RefreshRowSummaries(); }
    }

    private void RefreshRowSummaries() => RebuildRows(Clocks.Select(c => c.Dto).ToList());

    // ------------------------------------------------------------------ horloges

    private bool CanEdit() => !IsBusy;

    [RelayCommand(CanExecute = nameof(CanEdit))]
    private async Task New()
    {
        if (!await ConfirmDiscardAsync()) return;
        StartNew();
    }

    private void StartNew()
    {
        Edit(new ClockDto(0, _stationId, "", "", null, null, Array.Empty<ClockSlotDto>()), asNew: true);
        SetStatus("Nouvelle horloge : code et nom, puis Inser ou « Ajouter un créneau »", false);
    }

    private bool CanDuplicate() => !IsBusy && !IsNew && Selected is not null;

    /// <summary>« Dupliquer l'horloge » : copie de l'horloge affichee et de ses creneaux, nouveau code a saisir.</summary>
    [RelayCommand(CanExecute = nameof(CanDuplicate))]
    private async Task Duplicate()
    {
        if (Selected is not { } src) return;
        if (!await ConfirmDiscardAsync()) return;
        Edit(src.Dto, asNew: true);
        SetStatus($"Copie de {src.Code} : choisir un nouveau code", false);
    }

    /// <summary>« Renommer » (F2) : le nom se change en ligne, la vue deplie les proprietes et met le focus dans le champ du nom.</summary>
    [RelayCommand]
    private void Rename() => RenameRequested?.Invoke();

    /// <summary>Un clic sur la palette : la couleur de l'horloge (le champ texte reste libre).</summary>
    [RelayCommand]
    private void PickColor(string? hex) { if (!string.IsNullOrWhiteSpace(hex)) Color = hex.Trim().ToUpperInvariant(); }

    [RelayCommand(CanExecute = nameof(CanDuplicate))]
    private async Task Delete()
    {
        if (Selected is not { } row) return;
        if (!await _dialogs.ConfirmAsync($"Supprimer l'horloge {row.Code} ?", $"« {row.Name} » disparaît de la station ; les cases de la grille qui l'utilisent devront être réaffectées.",
                "Supprimer l'horloge", ConfirmSeverity.Destructive)) return;
        IsBusy = true;
        try
        {
            await _store.DeleteClockAsync(_stationId, row.Id);
            int idx = Clocks.IndexOf(row);
            var remaining = Clocks.Where(c => c.Id != row.Id).Select(c => c.Dto).ToList();
            _loadingSelection = true;
            try { Selected = null; } finally { _loadingSelection = false; }
            RebuildRows(remaining);
            var next = Clocks.ElementAtOrDefault(Math.Min(idx, Clocks.Count - 1));
            if (next is not null) Edit(next.Dto, asNew: false); else { IsDirty = false; StartNew(); }
            SetStatus($"Horloge {row.Code} supprimée", false);
            Deleted?.Invoke(row.Id);
        }
        catch (Exception ex) { SetStatus("Suppression refusée : " + ex.Message, true); }
        finally { IsBusy = false; }
    }

    private bool CanGoToGrid() => !IsNew;

    [RelayCommand(CanExecute = nameof(CanGoToGrid))]
    private void GoToGrid() => GridRequested?.Invoke();

    // ------------------------------------------------------------------ creneaux

    private int InsertIndex => SelectedSlot is null ? Slots.Count : Slots.IndexOf(SelectedSlot) + 1;

    /// <summary>Menu « Ajouter un créneau » : un creneau de la nature choisie apres la selection (ou en fin), pre-rempli avec ce qui a du sens.</summary>
    [RelayCommand]
    private void AddSlot(ClockKindInfo? info)
    {
        var kind = info?.Kind ?? ClockSlotKind.Pick;
        // « Condition » face a un serveur de moins de 1.30 (entree grisee) : jamais ajoutee, la raison est dite.
        if (kind == ClockSlotKind.Condition && !_store.SupportsConditionSlots) { SetStatus(ClockConditions.TooOldServer, true); return; }
        if (kind == ClockSlotKind.Condition && ListId != LogListDto.MainId) { SetStatus(ClockConditions.MainListOnly, true); return; }
        if (info is { IsAvailable: false }) { SetStatus(info.Unavailable!, true); return; }
        var prev = SelectedSlot;
        int? cat = kind is ClockSlotKind.Pick or ClockSlotKind.Fill ? prev?.Category?.Id : null;
        int offset = kind == ClockSlotKind.Marker ? Math.Min(Math.Max(prev?.EndMs ?? 0, 0), Math.Max(TargetMs, 0)) : 0;
        int timing = kind == ClockSlotKind.Marker ? 1 : 0;
        int? max = kind == ClockSlotKind.AutoHook ? ClockPlanner.DefaultHooks : null;
        // Creneau Ecran : la premiere liste d'ecran pas encore placee dans l'horloge (PUB15, puis PUB45…).
        int? screen = kind == ClockSlotKind.ListInsert ? ScreenLists.FirstOrDefault(l => Slots.All(s => s.Kind != ClockSlotKind.ListInsert || s.ScreenListId != l.Id))?.Id : null;
        var dto = new ClockSlotDto(0, 0, kind, null, offset, timing, null, null, cat is { } c ? new PickSourceDto(c, null, null, null, null, null, null, null) : new PickSourceDto(null, null, null, null, null, null, null, null), null, max, prev?.Block ?? 1, screen) { Branches = kind == ClockSlotKind.Condition ? ClockSlotViewModel.DefaultBranches() : null };
        var vm = Wrap(dto);
        Slots.Insert(InsertIndex, vm);
        SelectedSlot = vm;
        IsDirty = true;
        Recalculate();
        bool screenClock = ListId != LogListDto.MainId;
        SetStatus(kind == ClockSlotKind.VoiceTrack && screenClock
            ? "Un créneau Voice track ne se place que dans une horloge de la liste principale : choisissez la liste principale ou retirez-le"
            : kind == ClockSlotKind.ListInsert && screenClock
            ? "Un créneau Écran ne se place que dans une horloge de la liste principale : choisissez la liste principale ou retirez-le"
            : kind == ClockSlotKind.ListInsert && screen is null ? "Écran ajouté : aucune liste d'écran disponible (créez PUB15, PUB45… dans les listes)"
            : kind == ClockSlotKind.Condition ? $"Créneau « Condition » ajouté en position {vm.Number} : pour chaque cas, les jours, la plage horaire et le contenu"
            : $"{ClockPlanner.Info(kind).Label} ajouté en position {vm.Number}", (kind == ClockSlotKind.ListInsert && (screen is null || screenClock)) || (kind == ClockSlotKind.VoiceTrack && screenClock));
    }

    /// <summary>Inser : un titre tire apres la selection (meme categorie que le creneau selectionne, s'il en a une).</summary>
    [RelayCommand]
    private void InsertSlot() => AddSlot(ClockPlanner.Info(ClockSlotKind.Pick));

    private bool CanActOnSlot() => SelectedSlot is not null;

    /// <summary>Ctrl+D : copie du creneau selectionne, juste apres lui.</summary>
    [RelayCommand(CanExecute = nameof(CanActOnSlot))]
    private void DuplicateSlot()
    {
        if (SelectedSlot is not { } s) return;
        var copy = s.Copy();
        copy.Edited += OnSlotEdited;
        Slots.Insert(Slots.IndexOf(s) + 1, copy);
        SelectedSlot = copy;
        IsDirty = true;
        Recalculate();
        SetStatus($"Créneau {s.Number} dupliqué", false);
    }

    /// <summary>Suppr : retire le creneau selectionne (sans confirmation : Annuler ou l'horloge non enregistree le rendent).</summary>
    [RelayCommand(CanExecute = nameof(CanActOnSlot))]
    private void RemoveSlot()
    {
        if (SelectedSlot is not { } s) return;
        int i = Slots.IndexOf(s);
        s.Edited -= OnSlotEdited;
        Slots.RemoveAt(i);
        SelectedSlot = Slots.Count == 0 ? null : Slots[Math.Min(i, Slots.Count - 1)];
        IsDirty = true;
        Recalculate();
        SetStatus($"Créneau retiré ({s.KindLabel})", false);
    }

    private bool CanMoveUp() => SelectedSlot is { } s && Slots.IndexOf(s) > 0;
    private bool CanMoveDown() => SelectedSlot is { } s && Slots.IndexOf(s) < Slots.Count - 1;

    /// <summary>Ctrl+↑ : monter le creneau d'un rang (le sens de Ctrl+↑ dans tout le poste).</summary>
    [RelayCommand(CanExecute = nameof(CanMoveUp))]
    private void MoveSlotUp() { if (SelectedSlot is { } s) MoveSlot(Slots.IndexOf(s), Slots.IndexOf(s) - 1); }

    /// <summary>Ctrl+↓ : descendre le creneau d'un rang.</summary>
    [RelayCommand(CanExecute = nameof(CanMoveDown))]
    private void MoveSlotDown() { if (SelectedSlot is { } s) MoveSlot(Slots.IndexOf(s), Slots.IndexOf(s) + 1); }

    /// <summary>
    /// Glisser-deposer : index final d'un creneau lache avant (ou <paramref name="after"/> : apres) le creneau vise, la ou le trait d'insertion
    /// le montre ; -1 si rien ne bougerait (juste avant ou juste apres lui-meme). Le creneau quitte sa place avant d'etre insere : lache plus
    /// bas, sa place d'arrivee recule d'un rang (il tombait un cran sous le trait en descendant).
    /// </summary>
    public int DropIndexFor(ClockSlotViewModel slot, ClockSlotViewModel target, bool after)
    {
        int from = Slots.IndexOf(slot), at = Slots.IndexOf(target);
        if (from < 0 || at < 0 || ReferenceEquals(slot, target)) return -1;
        int insertAt = at + (after ? 1 : 0);
        int to = insertAt > from ? insertAt - 1 : insertAt;
        return to == from ? -1 : to;
    }

    /// <summary>Depot d'un glisser : le creneau tombe avant (ou apres) le creneau vise ; la selection le suit.</summary>
    public void MoveSlotBeside(ClockSlotViewModel slot, ClockSlotViewModel target, bool after)
    {
        if (DropIndexFor(slot, target, after) is >= 0 and var to) MoveSlot(Slots.IndexOf(slot), to);
    }

    /// <summary>Deplace un creneau a l'index final <paramref name="to"/> (Ctrl+↑/↓, glisser-deposer) ; la selection le suit.</summary>
    public void MoveSlot(int from, int to)
    {
        if (from < 0 || from >= Slots.Count || to < 0 || to >= Slots.Count || from == to) return;
        var s = Slots[from];
        Slots.Move(from, to);
        SelectedSlot = s;
        IsDirty = true;
        Recalculate();
        MoveSlotUpCommand.NotifyCanExecuteChanged();
        MoveSlotDownCommand.NotifyCanExecuteChanged();
        SetStatus($"Créneau déplacé en position {to + 1}", false);
    }

    /// <summary>Clic sur un segment de la vue de l'heure.</summary>
    [RelayCommand]
    private void SelectSlot(int index) { if (index >= 0 && index < Slots.Count) SelectedSlot = Slots[index]; }

    private static string LowerFirst(string s) => s.Length == 0 || s.StartsWith('«') ? s : char.ToLowerInvariant(s[0]) + s[1..];

    /// <summary>Changement de creneau (clic sur le cadran, code) pendant une saisie : elle s'applique au creneau qu'elle visait, avant que le volet change.</summary>
    partial void OnSelectedSlotChanging(ClockSlotViewModel? oldValue, ClockSlotViewModel? newValue)
    {
        if (!ReferenceEquals(oldValue, newValue)) ApplyPendingInput();
    }

    partial void OnSelectedSlotChanged(ClockSlotViewModel? oldValue, ClockSlotViewModel? newValue)
    {
        // Le message d'une saisie refusee appartient a la saisie : il ne reste pas sur un creneau quitte.
        if (oldValue is not null && !ReferenceEquals(oldValue, newValue)) oldValue.ClearInputProblems();
    }

    partial void OnSelectedSlotChanged(ClockSlotViewModel? value)
    {
        MoveSlotUpCommand.NotifyCanExecuteChanged();
        MoveSlotDownCommand.NotifyCanExecuteChanged();
    }

    // ------------------------------------------------------------------ enregistrement

    private bool CanSave() => (IsDirty || HasPendingInput) && !IsBusy;

    /// <summary>
    /// Un champ d'heure du volet (applique a la sortie du champ ou a Entree) contient une saisie pas encore appliquee : pose par la vue a chaque
    /// frappe. Tant qu'elle existe, l'onglet compte comme modifie (une relecture par la synchronisation l'effacerait) et Enregistrer reste possible.
    /// </summary>
    [ObservableProperty][NotifyCanExecuteChangedFor(nameof(SaveCommand), nameof(RevertCommand))] private bool _hasPendingInput;

    /// <summary>
    /// Fourni par la vue : applique les saisies en cours des champs d'heure et rend la raison d'un refus (null : tout est applique). Appele avant
    /// d'enregistrer, de changer de creneau ou d'horloge, de creer ou de dupliquer : une heure tapee n'est jamais perdue sans rien dire.
    /// </summary>
    public Func<string?>? PendingInputCommitter { get; set; }

    /// <summary>
    /// Une saisie vient d'etre refusee (sortie du champ, Entree, fermeture) : la raison va aussi dans la ligne d'etat, qui la garde quand une
    /// relecture differee refait le volet juste apres (la phrase sous le cas, elle, part avec l'ancien volet).
    /// </summary>
    public void ReportInputRefusal(string refusal) => SetStatus(refusal, true);

    /// <summary>Applique la saisie en cours (s'il y en a une) ; rend la raison d'un refus, null sinon.</summary>
    public string? ApplyPendingInput()
    {
        if (!HasPendingInput || PendingInputCommitter is null) return null;
        string? refusal = PendingInputCommitter();
        HasPendingInput = false;
        return refusal;
    }

    /// <summary>Verifie (code, nom, couleur, creneaux incomplets), construit le DTO et l'enregistre ; l'horloge reste affichee.</summary>
    [RelayCommand(CanExecute = nameof(CanSave))]
    private async Task Save()
    {
        // Ctrl+S ou un clic pendant la saisie d'une heure : la saisie s'applique d'abord ; refusee, rien n'est enregistre et la raison est dite.
        if (ApplyPendingInput() is { } refused) { SetStatus("Rien n'a été enregistré : " + LowerFirst(refused), true); return; }
        if (!IsDirty) { SetStatus("Rien à enregistrer : l'horloge est telle qu'enregistrée", false); return; }
        string code = Code.Trim().ToUpperInvariant();
        if (code.Length == 0) { SetStatus("Le code de l'horloge est obligatoire (ex. MATIN) : Propriétés", true); RenameRequested?.Invoke(); return; }
        if (Name.Trim().Length == 0) { SetStatus("Le nom de l'horloge est obligatoire : Propriétés", true); RenameRequested?.Invoke(); return; }
        if (!HexColor.IsMatch(Color.Trim())) { SetStatus("Couleur attendue au format #RRGGBB (ou un clic sur la palette)", true); return; }
        int ownId = IsNew ? 0 : Selected?.Id ?? 0;
        if (Clocks.FirstOrDefault(c => c.Id != ownId && c.Code.Equals(code, StringComparison.OrdinalIgnoreCase)) is { } taken) { SetStatus($"Le code {code} est déjà pris par « {taken.Name} »", true); return; }
        for (int i = 0; i < Slots.Count; i++)
        {
            var s = Slots[i];
            // Nature plus recente que ce poste : il ne sait pas la renvoyer sans la perdre, rien n'est envoye.
            if (s.IsNewerKind) { SelectedSlot = s; SetStatus($"Créneau {i + 1} : créneau d'un type plus récent, que ce poste ne sait pas enregistrer : mettez ce poste à jour (rien n'a été envoyé)", true); return; }
            if (s.Kind == ClockSlotKind.Condition)
            {
                // Serveur de moins de 1.30 : il accepterait le creneau, perdrait ses cas et l'ignorerait a l'antenne. Jamais envoye.
                if (!_store.SupportsConditionSlots) { SelectedSlot = s; SetStatus(ClockConditions.TooOldServer, true); return; }
                // Horloge d'un ecran : l'ecran passe a sa minute d'insertion, la condition y serait jugee au debut de l'heure (refus du serveur, meme phrase).
                if (ClockConditions.ListProblem(ListId, new[] { s.ToDto(i) }) is { } listProblem) { SelectedSlot = s; SetStatus(listProblem, true); return; }
                if (ClockConditions.Problem(s.ToDto(i)) is { } problem) { SelectedSlot = s; SetStatus($"Créneau {i + 1} (condition), {problem}", true); return; }
            }
            if (s.Kind == ClockSlotKind.Pick && s.Category is null) { SelectedSlot = s; SetStatus($"Créneau {i + 1} (titre tiré) : choisir une catégorie", true); return; }
            if (s.Kind == ClockSlotKind.Item && s.MediaItemId is null) { SelectedSlot = s; SetStatus($"Créneau {i + 1} (élément fixe) : choisir un élément de la médiathèque", true); return; }
            if (s.Kind == ClockSlotKind.ListInsert)
            {
                if (ListId != LogListDto.MainId) { SelectedSlot = s; SetStatus($"Créneau {i + 1} (écran) : un créneau Écran ne se place que dans une horloge de la liste principale", true); return; }
                if ((s.ScreenList?.Id ?? s.ScreenListId) is not { } lid) { SelectedSlot = s; SetStatus($"Créneau {i + 1} (écran) : choisir la liste de l'écran (PUB15, PUB45…)", true); return; }
                if (Slots.Take(i).Any(o => o.Kind == ClockSlotKind.ListInsert && (o.ScreenList?.Id ?? o.ScreenListId) == lid)) { SelectedSlot = s; SetStatus($"Créneau {i + 1} (écran) : cet écran est déjà placé dans l'horloge", true); return; }
            }
            // Emplacement voice track (contrat 1.13) : liste principale seulement, comme le serveur (400 dans une horloge d'ecran).
            if (s.Kind == ClockSlotKind.VoiceTrack && ListId != LogListDto.MainId) { SelectedSlot = s; SetStatus($"Créneau {i + 1} (voice track) : un emplacement voice track ne se place que dans une horloge de la liste principale", true); return; }
            if (s.ShowsOffset && TargetMs > 0 && s.OffsetMs > TargetMs) { SelectedSlot = s; SetStatus($"Créneau {i + 1} : l'heure {ClockPlanner.Time(s.OffsetMs)} dépasse la cible {ClockPlanner.Time(TargetMs)}", true); return; }
        }
        if (Slots.Count == 0 && !await _dialogs.ConfirmAsync("Enregistrer une horloge sans créneau ?", "Les heures générées avec elle seront vides.", "Enregistrer quand même", ConfirmSeverity.Normal)) return;
        var dto = new ClockDto(ownId, _stationId, code, Name.Trim(), Color.Trim().ToUpperInvariant(), string.IsNullOrWhiteSpace(Notes) ? null : Notes.Trim(), Slots.Select((s, i) => s.ToDto(i)).ToList(), ListId);
        IsBusy = true;
        try
        {
            var saved = await _store.SaveClockAsync(dto);
            if (LostConditionCases(dto, saved) is { } lost)
            {
                // Relecture apres ecriture : le serveur a enregistre l'horloge sans les cas (il annonce 1.30 sans le savoir faire). L'horloge reste
                // affichee telle que l'operateur l'a faite, « non enregistrée » ; elle existe desormais sur le serveur (son identifiant est garde).
                var rows = Clocks.Where(c => c.Id != saved.Id && !c.Code.Equals(saved.Code, StringComparison.OrdinalIgnoreCase)).Select(c => c.Dto).Append(saved).ToList();
                _loadingSelection = true;
                try { Selected = null; } finally { _loadingSelection = false; }
                RebuildRows(rows);
                _loadingSelection = true;
                try { Selected = Clocks.FirstOrDefault(c => c.Id == saved.Id); IsNew = false; } finally { _loadingSelection = false; }
                IsDirty = true;
                if (Slots.ElementAtOrDefault(lost) is { } broken) SelectedSlot = broken;
                SetStatus($"Le serveur a enregistré l'horloge {saved.Code} sans les cas du créneau {lost + 1} (condition) tels qu'ils ont été faits : à l'antenne, ce créneau ne ferait pas ce qui est prévu. "
                    + "Mettez le serveur à jour, puis enregistrez de nouveau ; l'horloge reste non enregistrée sur ce poste.", true);
                Saved?.Invoke(saved);
                return;
            }
            var list = Clocks.Where(c => c.Id != saved.Id && !c.Code.Equals(saved.Code, StringComparison.OrdinalIgnoreCase)).Select(c => c.Dto).Append(saved).ToList();
            _loadingSelection = true;
            try { Selected = null; } finally { _loadingSelection = false; }
            RebuildRows(list);
            Edit(saved, asNew: false);
            SetStatus($"Horloge {saved.Code} enregistrée : {SlotCountText}, {BalanceText}", false);
            Saved?.Invoke(saved);
        }
        catch (Exception ex) { SetStatus("Enregistrement refusé : " + ex.Message, true); }
        finally { IsBusy = false; }
    }

    /// <summary>
    /// Index du premier creneau Condition envoye dont l'horloge rendue par le serveur n'a plus les memes cas : absents, autre nature, autre nombre, ou
    /// un cas different de sa forme enregistree (jours, plage, nature du contenu, element, source, libelle) ; null : tout est la.
    /// </summary>
    public static int? LostConditionCases(ClockDto sent, ClockDto saved)
    {
        var back = saved.Slots.OrderBy(s => s.Position).ToList();
        for (int i = 0; i < sent.Slots.Count; i++)
        {
            var s = sent.Slots[i];
            if (s.Kind != ClockSlotKind.Condition) continue;
            var expected = ClockConditions.Normalize(s.Branches);
            if (i >= back.Count || back[i].Kind != ClockSlotKind.Condition || back[i].Branches is not { Count: > 0 } got || got.Count != expected.Count) return i;
            for (int k = 0; k < got.Count; k++)
                if (!SameCase(expected[k], got[k])) return i;
        }
        return null;
    }

    /// <summary>Meme cas, a la forme pres (une source sans critere vaut une source absente, comme le serveur la rend).</summary>
    private static bool SameCase(ClockSlotBranchDto a, ClockSlotBranchDto b)
        => a.DaysMask == b.DaysMask && a.FromMinute == b.FromMinute && a.ToMinute == b.ToMinute && a.Kind == b.Kind && a.MediaItemId == b.MediaItemId
            && (ClockConditions.IsEmpty(a.Source) ? ClockConditions.IsEmpty(b.Source) : a.Source == b.Source)
            && string.Equals(a.Label?.Trim() is { Length: > 0 } la ? la : null, b.Label?.Trim() is { Length: > 0 } lb ? lb : null, StringComparison.Ordinal);

    [RelayCommand(CanExecute = nameof(CanSave))]
    private void Revert()
    {
        HasPendingInput = false; // la saisie en cours est abandonnee avec le reste : le volet relit les valeurs enregistrees
        if (Selected is { } s) Edit(s.Dto, asNew: false); else { IsDirty = false; StartNew(); }
        IsDirty = false;
        SetStatus("Modifications abandonnées", false);
    }

    private void SetStatus(string text, bool error) { Status = text; HasError = error; }
}
