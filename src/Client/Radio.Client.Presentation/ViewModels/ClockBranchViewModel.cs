using System.Collections.ObjectModel;
using System.ComponentModel;
using System.Globalization;
using CommunityToolkit.Mvvm.ComponentModel;
using CommunityToolkit.Mvvm.Input;
using Radio.Client.Presentation.Shortcuts;
using Radio.Contracts;

namespace Radio.Client.Presentation.ViewModels;

/// <summary>
/// Un cas d'un creneau « Condition » (contrat 1.30) dans le volet de l'editeur d'horloges : jours coches (lundi d'abord), plage
/// « de 06:30 à 09:15 » (fin exclue, « Toute la journée », plage qui passe minuit : « jusqu'au lendemain »), contenu (element fixe, titre tire dans
/// une categorie, ou rien). Le dernier cas d'un creneau est « Sinon » : toujours vrai, seul son contenu se choisit. La regle (cas retenu, refus,
/// mots) est celle du contrat, <see cref="ClockConditions"/>, partagee avec le serveur.
/// </summary>
public sealed partial class ClockBranchViewModel : ObservableObject
{
    private static readonly HashSet<string> Editable = new() { nameof(DaysMask), nameof(FromMinute), nameof(ToMinute), nameof(Content), nameof(Category), nameof(MediaItemId) };
    private int _lastFrom = 6 * 60, _lastTo = 10 * 60;

    public ClockBranchViewModel(ClockSlotBranchDto dto, bool isOtherwise, CategoryDto? category)
    {
        IsOtherwise = isOtherwise;
        _daysMask = isOtherwise ? ClockConditions.AllDays : dto.DaysMask;
        _fromMinute = isOtherwise ? 0 : dto.FromMinute;
        _toMinute = isOtherwise ? ClockConditions.DayMinutes : dto.ToMinute == 0 ? ClockConditions.DayMinutes : dto.ToMinute;
        _content = dto.Kind is ClockSlotKind.Item or ClockSlotKind.Pick ? dto.Kind : null;
        _mediaItemId = dto.MediaItemId;
        _category = category;
        Source = dto.Source;
        Label = dto.Label;
        Picker = new MediaItemPicker();
        Picker.Picked += item => { MediaTitle = ClockSlotViewModel.ItemTitle(item); MediaDurationMs = ClockSlotViewModel.AirLength(item); MediaItemId = item.Id; };
        foreach (var day in WeekOrder)
        {
            var toggle = new BranchDay(day, (_daysMask & (1 << (int)day)) != 0);
            toggle.PropertyChanged += (_, e) => { if (e.PropertyName == nameof(BranchDay.IsChecked)) DaysMask = Days.Aggregate(0, (m, d) => d.IsChecked ? m | (1 << (int)d.Day) : m); };
            Days.Add(toggle);
        }
        if (!IsAllDay) (_lastFrom, _lastTo) = (_fromMinute, _toMinute);
    }

    /// <summary>Lundi d'abord (comme la grille).</summary>
    public static readonly IReadOnlyList<DayOfWeek> WeekOrder = new[] { DayOfWeek.Monday, DayOfWeek.Tuesday, DayOfWeek.Wednesday, DayOfWeek.Thursday, DayOfWeek.Friday, DayOfWeek.Saturday, DayOfWeek.Sunday };

    /// <summary>Un champ du cas a change (nom de la propriete) : le creneau le dit a l'editeur, qui marque l'horloge modifiee.</summary>
    public event Action<ClockBranchViewModel, string>? Edited;

    /// <summary>Le cas « Sinon » : toujours le dernier, toujours vrai ; ni jours ni heures, ni deplacement ni retrait.</summary>
    public bool IsOtherwise { get; }
    public bool IsCase => !IsOtherwise;
    /// <summary>Libelle des lignes que le cas produit, venu du serveur et rendu tel quel (le volet ne le modifie pas).</summary>
    public string? Label { get; }
    /// <summary>Source complete du cas : les filtres (annees, energie…) restent tant que la categorie ne change pas.</summary>
    public PickSourceDto? Source { get; private set; }
    public ObservableCollection<BranchDay> Days { get; } = new();
    /// <summary>Recherche d'un element de la mediatheque, en ligne dans le cas.</summary>
    public MediaItemPicker Picker { get; }
    /// <summary>Listes de choix de l'editeur (categories), partagees par les creneaux et leurs cas.</summary>
    public ClockSlotChoices Choices { get; set; } = new();

    private CategoryTreePickerViewModel? _categoryPicker;
    /// <summary>Choix de la categorie d'un cas « Titre tiré » : le meme arbre que le creneau, relu dans <see cref="Choices"/>.</summary>
    public CategoryTreePickerViewModel CategoryPicker => _categoryPicker ??= CategoryTreePickerViewModel.ForChoice(() => Choices.Categories, () => Category, c => CategoryChoice = c);
    /// <summary>Ce que montre le bouton du choix : « HIT · Genres › Hits », ou l'invitation a choisir.</summary>
    public string CategoryButtonText => CategoryTreePickerViewModel.ChoiceText(Category, Choices.Categories);

    [ObservableProperty][NotifyPropertyChangedFor(nameof(HasNoDay))] private int _daysMask;
    [ObservableProperty][NotifyPropertyChangedFor(nameof(FromText), nameof(IsAllDay), nameof(CrossesMidnight), nameof(HasEmptyRange))] private int _fromMinute;
    [ObservableProperty][NotifyPropertyChangedFor(nameof(ToText), nameof(IsAllDay), nameof(CrossesMidnight), nameof(HasEmptyRange))] private int _toMinute;
    /// <summary>Contenu : <see cref="ClockSlotKind.Item"/>, <see cref="ClockSlotKind.Pick"/>, ou null (rien).</summary>
    [ObservableProperty][NotifyPropertyChangedFor(nameof(IsItem), nameof(IsPick), nameof(IsNothing))] private ClockSlotKind? _content;
    [ObservableProperty][NotifyPropertyChangedFor(nameof(CategoryChoice), nameof(CategoryButtonText))] private CategoryDto? _category;
    [ObservableProperty][NotifyPropertyChangedFor(nameof(ItemText), nameof(HasItem))] private long? _mediaItemId;
    [ObservableProperty][NotifyPropertyChangedFor(nameof(ItemText))] private string _mediaTitle = "";
    [ObservableProperty] private int? _mediaDurationMs;

    // Place dans le creneau et resultat du jugement (pose par l'editeur a chaque recompte)
    [ObservableProperty][NotifyPropertyChangedFor(nameof(Title), nameof(MoveUpName), nameof(MoveDownName), nameof(DuplicateName), nameof(RemoveName), nameof(FromName), nameof(ToName))] private int _index;
    [ObservableProperty] private bool _canMoveUp;
    [ObservableProperty] private bool _canMoveDown;
    [ObservableProperty][NotifyPropertyChangedFor(nameof(ReachText), nameof(IsNeverReached))] private int _hits = -1;
    [ObservableProperty][NotifyPropertyChangedFor(nameof(ReachText), nameof(NeverText))] private int _judgedMs;
    /// <summary>Le cas est celui que l'apercu (jour et heure choisis sur le cadran) retient.</summary>
    [ObservableProperty] private bool _isPreviewed;

    /// <summary>« Cas 1 », « Cas 2 »… ; « Sinon » pour le dernier.</summary>
    public string Title => IsOtherwise ? "Sinon" : $"Cas {Index + 1}";

    public bool HasNoDay => !IsOtherwise && DaysMask == 0;
    public bool HasEmptyRange => !IsOtherwise && FromMinute == ToMinute;
    /// <summary>La plage passe minuit (fin avant le debut) : elle appartient au jour ou elle commence.</summary>
    public bool CrossesMidnight => !IsOtherwise && ToMinute < FromMinute;

    /// <summary>« Toute la journée » : de 00:00 a minuit ; decochee, la plage d'avant revient (06:00–10:00 a defaut).</summary>
    public bool IsAllDay
    {
        get => FromMinute == 0 && ToMinute == ClockConditions.DayMinutes;
        set
        {
            if (IsOtherwise || value == IsAllDay) { OnPropertyChanged(nameof(IsAllDay)); return; }
            if (value) { (_lastFrom, _lastTo) = (FromMinute, ToMinute); FromMinute = 0; ToMinute = ClockConditions.DayMinutes; }
            else
            {
                bool usable = _lastFrom != _lastTo && !(_lastFrom == 0 && _lastTo == ClockConditions.DayMinutes);
                FromMinute = usable ? _lastFrom : 6 * 60;
                ToMinute = usable ? _lastTo : 10 * 60;
            }
        }
    }

    /// <summary>
    /// Debut « 06:30 » ; accepte « 6:30 », « 06h30 », « 18 h 30 », « 0630 », « 6 ». La vue l'applique a la sortie du champ ou a Entree, jamais a
    /// chaque frappe (« 25:00 » tape lettre a lettre aurait laisse 02:00). Saisie illisible, vide ou hors de 00:00–23:59 : la valeur d'avant reste,
    /// le champ la reprend et <see cref="InputProblem"/> dit pourquoi. Le champ montre toujours exactement ce qui sera enregistre.
    /// </summary>
    public string FromText
    {
        get => ClockConditions.Time(FromMinute);
        set
        {
            if (TryParseTime(value, out int m) && m < ClockConditions.DayMinutes) { InputProblem = ""; FromMinute = m; }
            else InputProblem = Refusal(value, "le début", FromText, "de 00:00 à 23:59");
            OnPropertyChanged(nameof(FromText)); // « 6:30 » se relit « 06:30 », une saisie refusee se relit la valeur gardee
        }
    }

    /// <summary>Fin (exclue) « 09:15 » ; « 00:00 » (ou « 24:00 ») vaut minuit en fin de journee. Memes regles que <see cref="FromText"/>.</summary>
    public string ToText
    {
        get => ClockConditions.Time(ToMinute);
        set
        {
            if (TryParseTime(value, out int m)) { InputProblem = ""; ToMinute = m == 0 ? ClockConditions.DayMinutes : m; }
            else InputProblem = Refusal(value, "la fin", ToText, "de 00:00 à 24:00");
            OnPropertyChanged(nameof(ToText));
        }
    }

    /// <summary>Pourquoi la derniere saisie d'heure du cas a ete refusee (« « 25:00 » n'est pas une heure de 00:00 à 24:00 : le début reste 07:00. ») ; vide sinon.</summary>
    [ObservableProperty][NotifyPropertyChangedFor(nameof(HasInputProblem))] private string _inputProblem = "";
    public bool HasInputProblem => InputProblem.Length > 0;

    private static string Refusal(string? typed, string what, string kept, string range)
        => string.IsNullOrWhiteSpace(typed) ? $"Heure vide : {what} reste {kept}." : $"« {typed.Trim()} » n'est pas une heure {range} : {what} reste {kept}.";

    /// <summary>Message pendant la saisie : aucun jour coche.</summary>
    public const string NoDayText = "Cochez au moins un jour.";
    /// <summary>Message pendant la saisie : plage vide.</summary>
    public const string EmptyRangeText = "La fin doit différer du début.";

    // Noms lus par un lecteur d'ecran (boutons icone et champs du cas)
    public string MoveUpName => $"Monter le {Title.ToLowerInvariant()}";
    public string MoveDownName => $"Descendre le {Title.ToLowerInvariant()}";
    public string DuplicateName => $"Dupliquer le {Title.ToLowerInvariant()}";
    public string RemoveName => $"Retirer le {Title.ToLowerInvariant()}";
    public string FromName => $"Début du {Title.ToLowerInvariant()}";
    public string ToName => $"Fin du {Title.ToLowerInvariant()}";

    // Contenu en trois boutons a bascule : un seul vrai a la fois (un faux venu de la vue ne change rien)
    public bool IsItem { get => Content == ClockSlotKind.Item; set { if (value) Content = ClockSlotKind.Item; else OnPropertyChanged(nameof(IsItem)); } }
    public bool IsPick { get => Content == ClockSlotKind.Pick; set { if (value) Content = ClockSlotKind.Pick; else OnPropertyChanged(nameof(IsPick)); } }
    public bool IsNothing { get => Content is null; set { if (value) Content = null; else OnPropertyChanged(nameof(IsNothing)); } }

    /// <summary>Categorie choisie dans la liste du cas ; un null venu de la liste (liste videe ou relue, vue detachee) est ignore.</summary>
    public CategoryDto? CategoryChoice { get => Category; set { if (value is not null) Category = value; } }
    public bool HasItem => MediaItemId is not null;
    public string ItemText => MediaItemId is null ? "Choisir un élément…" : MediaTitle.Length > 0 ? MediaTitle : $"élément #{MediaItemId}";

    /// <summary>Ce que le cas donne, en mots : le titre de l'element, le code de la categorie, ou « rien ».</summary>
    public string ContentText => Content switch
    {
        ClockSlotKind.Item => MediaItemId is null ? "élément à choisir" : ItemText,
        ClockSlotKind.Pick => Category is { } c ? $"un titre de {c.Code}" : "catégorie à choisir",
        _ => "rien",
    };

    /// <summary>« lun–ven 06:30–09:15 : Jingle A », « sinon : rien » (<see cref="ClockConditions.Describe(ClockSlotBranchDto)"/>).</summary>
    public string Description => $"{ClockConditions.Describe(ToDto())} : {ContentText}";

    /// <summary>Heures de la semaine ou le cas est retenu : « s'applique à 15 heures sur 168 » ; « Sinon » : « le reste : 113 heures sur 168 ».</summary>
    public string ReachText => Hits < 0 ? "" : IsOtherwise ? $"le reste : {HoursText(Hits)} sur 168" : $"s'applique à {HoursText(Hits)} sur 168";
    /// <summary>Un cas (pas « Sinon ») qui ne s'applique a aucune heure de la semaine, jugee a la position du creneau.</summary>
    public bool IsNeverReached => !IsOtherwise && Hits == 0;
    public string NeverText => $"jamais atteint à {ClockConditions.Offset(JudgedMs)}";

    private static string HoursText(int n) => n > 1 ? $"{n} heures" : $"{n} heure";

    /// <summary>« 6:30 », « 06h30 », « 18 h 30 », « 06H30 », « 0630 », « 630 », « 6 », « 24:00 » → minutes depuis minuit (0 a 1440) ; les espaces ne comptent pas.</summary>
    public static bool TryParseTime(string? text, out int minutes)
    {
        minutes = 0;
        if (string.IsNullOrWhiteSpace(text)) return false;
        string t = System.Text.RegularExpressions.Regex.Replace(text, @"\s+", "").ToLowerInvariant().Replace('h', ':').Replace('.', ':');
        if (t.EndsWith(':')) t += "00";
        int hours, mins;
        var style = NumberStyles.None;
        var culture = CultureInfo.InvariantCulture;
        if (t.Contains(':'))
        {
            var parts = t.Split(':');
            if (parts.Length != 2 || !int.TryParse(parts[0], style, culture, out hours) || !int.TryParse(parts[1], style, culture, out mins) || parts[1].Length != 2) return false;
        }
        else
        {
            if (!int.TryParse(t, style, culture, out int n)) return false;
            if (t.Length <= 2) (hours, mins) = (n, 0);
            else if (t.Length <= 4) (hours, mins) = (n / 100, n % 100);
            else return false;
        }
        if (mins > 59 || hours > 24 || (hours == 24 && mins > 0)) return false;
        minutes = hours * 60 + mins;
        return true;
    }

    partial void OnDaysMaskChanged(int value)
    {
        foreach (var d in Days) d.IsChecked = (value & (1 << (int)d.Day)) != 0;
    }

    partial void OnCategoryChanged(CategoryDto? value)
        => Source = value is null ? null : Source?.CategoryId == value.Id ? Source : new PickSourceDto(value.Id, null, null, null, null, null, null, null);

    partial void OnContentChanged(ClockSlotKind? value) { if (value != ClockSlotKind.Item) Picker.Close(); }

    protected override void OnPropertyChanged(PropertyChangedEventArgs e)
    {
        base.OnPropertyChanged(e);
        if (e.PropertyName is not { } n) return;
        if (Editable.Contains(n) || n == nameof(MediaTitle))
        {
            base.OnPropertyChanged(new PropertyChangedEventArgs(nameof(ContentText)));
            base.OnPropertyChanged(new PropertyChangedEventArgs(nameof(Description)));
        }
        if (Editable.Contains(n)) Edited?.Invoke(this, n);
    }

    public void SetItemInfo(long id, string title, int? durationMs) { if (MediaItemId == id) { MediaTitle = title; MediaDurationMs = durationMs; } }

    /// <summary>Le cas tel qu'il s'envoie : le contenu ne garde que ce que sa nature utilise.</summary>
    public ClockSlotBranchDto ToDto()
        => new(DaysMask, FromMinute, ToMinute, Content, Content == ClockSlotKind.Item ? MediaItemId : null, Content == ClockSlotKind.Pick ? Source : null, Label);

    /// <summary>Copie du cas (« Dupliquer le cas ») : meme contenu, meme plage ; jamais un « Sinon ».</summary>
    public ClockBranchViewModel Copy() => new(ToDto(), false, Category) { MediaTitle = MediaTitle, MediaDurationMs = MediaDurationMs };
}

/// <summary>Un jour du cas, en bascule : « lun » (lundi).</summary>
public sealed partial class BranchDay : ObservableObject
{
    private static readonly string[] Shorts = { "dim", "lun", "mar", "mer", "jeu", "ven", "sam" };
    private static readonly string[] Names = { "dimanche", "lundi", "mardi", "mercredi", "jeudi", "vendredi", "samedi" };

    public BranchDay(DayOfWeek day, bool isChecked) { Day = day; _isChecked = isChecked; }

    public DayOfWeek Day { get; }
    public string Short => Shorts[(int)Day];
    public string Name => Names[(int)Day];
    [ObservableProperty] private bool _isChecked;
}

/// <summary>
/// Recherche d'un element de la mediatheque, ouverte en ligne (cas d'un creneau Condition) : texte, etat, resultats (40 au plus), choix. Le
/// chercheur est fourni par l'editeur ; sans mediatheque, la recherche le dit.
/// </summary>
public sealed partial class MediaItemPicker : ObservableObject
{
    private CancellationTokenSource? _cts;

    public Func<string, CancellationToken, Task<IReadOnlyList<MediaItemDto>>>? Searcher { get; set; }
    public int DelayMs { get; set; } = 250;
    /// <summary>Derniere recherche lancee (les tests l'attendent).</summary>
    public Task? SearchTask { get; private set; }
    public event Action<MediaItemDto>? Picked;

    [ObservableProperty] private bool _isOpen;
    [ObservableProperty] private string _text = "";
    [ObservableProperty] private string _status = "";
    public ObservableCollection<MediaItemDto> Results { get; } = new();

    partial void OnTextChanged(string value) { if (IsOpen) SearchTask = SearchAsync(value); }

    [RelayCommand]
    private void Open()
    {
        IsOpen = true;
        if (Searcher is null) { Status = "Médiathèque indisponible : l'élément ne peut pas être choisi depuis ce poste"; return; }
        SearchTask = SearchAsync(Text);
    }

    [RelayCommand]
    public void Close() { IsOpen = false; _cts?.Cancel(); }

    [RelayCommand]
    private void Pick(MediaItemDto? item)
    {
        if (item is null) return;
        IsOpen = false;
        Picked?.Invoke(item);
    }

    private async Task SearchAsync(string text)
    {
        if (Searcher is null) return;
        _cts?.Cancel();
        var cts = _cts = new CancellationTokenSource();
        try
        {
            if (DelayMs > 0) await Task.Delay(DelayMs, cts.Token);
            Status = "recherche…";
            var rows = await Searcher(text.Trim(), cts.Token);
            if (cts.IsCancellationRequested) return;
            Results.Clear();
            foreach (var r in rows.Take(40)) Results.Add(r);
            Status = rows.Count == 0 ? "aucun élément" : rows.Count > 40 ? $"40 premiers sur {rows.Count} · précisez la recherche" : $"{rows.Count} élément{(rows.Count > 1 ? "s" : "")} · {ShortcutCatalog.Display("Return")} ou clic = prendre";
        }
        catch (OperationCanceledException) { }
        catch (Exception ex) { Status = "Recherche impossible : " + ex.Message; }
    }
}

/// <summary>Jour de l'apercu des creneaux Condition (« lundi »).</summary>
public sealed record PreviewDayChoice(DayOfWeek Day, string Label);

/// <summary>Heure de l'apercu des creneaux Condition (« 08:00 »).</summary>
public sealed record PreviewHourChoice(int Hour, string Label);
