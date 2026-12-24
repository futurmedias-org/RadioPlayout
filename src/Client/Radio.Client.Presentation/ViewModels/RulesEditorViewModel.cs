using System.Collections.ObjectModel;
using System.Globalization;
using CommunityToolkit.Mvvm.ComponentModel;
using CommunityToolkit.Mvvm.Input;
using Radio.Client.Core;
using Radio.Client.Presentation.Services;
using Radio.Contracts;

namespace Radio.Client.Presentation.ViewModels;

/// <summary>
/// Une categorie et sa surcharge de regles (champs texte : vide = la regle de la station s'applique, et la valeur heritee s'affiche en
/// gris dans le champ vide : regle T10).
/// </summary>
public sealed partial class CategoryRuleRowViewModel : ObservableObject
{
    private static readonly CultureInfo Fr = CultureInfo.GetCultureInfo("fr-FR");
    private readonly Action _touch;
    private readonly Func<RotationRulesDto>? _station;
    private bool _loading;

    public CategoryRuleRowViewModel(CategoryDto category, CategoryRuleDto? rule, Action touch, Func<RotationRulesDto>? station = null)
    {
        Category = category;
        _touch = touch;
        _station = station;
        Load(rule);
    }

    public CategoryDto Category { get; }
    public string Code => Category.Code;
    public string Name => Category.Name;
    public string? Color => Category.Color;
    /// <summary>Nature de la categorie en mots (« musique », « jingle »…).</summary>
    public string KindLabel => Wording.KindName(Category.Kind).ToLower(Fr);

    [ObservableProperty][NotifyPropertyChangedFor(nameof(HasOverride))] private string _title = "";
    [ObservableProperty][NotifyPropertyChangedFor(nameof(HasOverride))] private string _artist = "";
    [ObservableProperty][NotifyPropertyChangedFor(nameof(HasOverride))] private string _track = "";
    [ObservableProperty][NotifyPropertyChangedFor(nameof(HasOverride))] private string _album = "";
    [ObservableProperty][NotifyPropertyChangedFor(nameof(HasOverride))] private string _maxPerHour = "";
    [ObservableProperty][NotifyPropertyChangedFor(nameof(HasOverride))] private string _maxPenalty = "";
    [ObservableProperty] private bool _isDirty;
    [ObservableProperty] private string _error = "";

    public bool HasOverride => new[] { Title, Artist, Track, Album, MaxPerHour, MaxPenalty }.Any(v => !string.IsNullOrWhiteSpace(v));

    // Valeurs heritees de la station, ecrites en gris dans les champs vides.
    private RotationRulesDto? Station => _station?.Invoke();
    public string InheritedTitle => Station is { } s ? s.TitleSeparationMin.ToString(CultureInfo.InvariantCulture) : "";
    public string InheritedArtist => Station is { } s ? s.ArtistSeparationMin.ToString(CultureInfo.InvariantCulture) : "";
    public string InheritedTrack => Station is { } s ? s.TrackSeparationMin.ToString(CultureInfo.InvariantCulture) : "";
    public string InheritedAlbum => Station is { } s ? s.AlbumSeparationMin.ToString(CultureInfo.InvariantCulture) : "";
    /// <summary>La station n'a pas de plafond par heure : le champ vide le dit (« — »).</summary>
    public string InheritedMaxPerHour => "—";
    public string InheritedMaxPenalty => Station is { } s ? s.MaxPenalty.ToString(CultureInfo.InvariantCulture) : "";

    /// <summary>Les valeurs de la station ont change : les champs vides montrent la nouvelle valeur heritee.</summary>
    public void RefreshInherited()
    {
        OnPropertyChanged(nameof(InheritedTitle)); OnPropertyChanged(nameof(InheritedArtist)); OnPropertyChanged(nameof(InheritedTrack));
        OnPropertyChanged(nameof(InheritedAlbum)); OnPropertyChanged(nameof(InheritedMaxPenalty));
    }

    partial void OnTitleChanged(string value) => Changed();
    partial void OnArtistChanged(string value) => Changed();
    partial void OnTrackChanged(string value) => Changed();
    partial void OnAlbumChanged(string value) => Changed();
    partial void OnMaxPerHourChanged(string value) => Changed();
    partial void OnMaxPenaltyChanged(string value) => Changed();
    private void Changed() { if (_loading) return; IsDirty = true; Error = ""; _touch(); }

    public void Load(CategoryRuleDto? rule)
    {
        _loading = true;
        try
        {
            Title = Text(rule?.TitleSeparationMin); Artist = Text(rule?.ArtistSeparationMin); Track = Text(rule?.TrackSeparationMin);
            Album = Text(rule?.AlbumSeparationMin); MaxPerHour = Text(rule?.MaxPerHour); MaxPenalty = Text(rule?.MaxPenalty);
            IsDirty = false; Error = "";
        }
        finally { _loading = false; }
    }

    private static string Text(int? v) => v?.ToString(CultureInfo.InvariantCulture) ?? "";

    /// <summary>DTO a enregistrer, ou null avec un message si un champ n'est pas un entier positif.</summary>
    public CategoryRuleDto? ToDto(out string error)
    {
        error = "";
        int?[] values = new int?[6];
        string[] fields = { Title, Artist, Track, Album, MaxPerHour, MaxPenalty };
        string[] names = { "titre", "artiste", "même fichier", "album", "max/heure", "écart accepté" };
        for (int i = 0; i < 6; i++)
        {
            var t = fields[i].Trim();
            if (t.Length == 0) continue;
            if (!int.TryParse(t, NumberStyles.Integer, CultureInfo.InvariantCulture, out int v) || v < 0) { error = $"{Code} : {names[i]} doit être un entier positif ou vide"; return null; }
            values[i] = v;
        }
        return new CategoryRuleDto(Category.Id, values[0], values[1], values[4], values[2], values[3], values[5]);
    }
}

/// <summary>Prereglage d'assouplissement.</summary>
public enum RulesPreset { Strict, Balanced, Flexible, Custom }

/// <summary>
/// Onglet RÈGLES de la fenetre Programmation (tirage par penalites ; refonte 2026-10, audit § 8) : deux blocs lisibles —
/// « Séparations » (minutes, unite ecrite dans chaque champ) et « Assouplissement » (prereglages Strict · Équilibré · Souple, valeurs
/// detaillees repliees) — plus le tirage (fenetre, tolerance de fin d'heure, titres lents) et les surcharges par categorie (valeur heritee
/// en gris dans chaque champ vide). Sans framework d'interface : tout est testable.
/// </summary>
public sealed partial class RulesEditorViewModel : ObservableObject
{
    /// <summary>Couts par defaut d'une regle enfreinte (meme fichier, titre, artiste, album, deux lents) : un ordre de gravite.</summary>
    public const int DefaultTrackPenalty = 100, DefaultTitlePenalty = 80, DefaultArtistPenalty = 50, DefaultAlbumPenalty = 20, DefaultEnergyPenalty = 10;
    /// <summary>Ecart accepte de chaque prereglage : Strict 0 (regles dures), Équilibré 40, Souple 100.</summary>
    public const int StrictBudget = 0, BalancedBudget = 40, FlexibleBudget = 100;

    private readonly ILogStore _store;
    private readonly IDialogService _dialogs;
    private readonly int _stationId;
    private RotationRulesDto _savedRules = new(60, 180, 30, true, 3, 15, 30);
    private bool _loading;

    public RulesEditorViewModel(ILogStore store, IDialogService dialogs, int stationId)
    {
        _store = store;
        _dialogs = dialogs;
        _stationId = stationId;
    }

    public ObservableCollection<CategoryRuleRowViewModel> Categories { get; } = new();

    // Station
    [ObservableProperty] private int _artistSeparationMin;
    [ObservableProperty] private int _titleSeparationMin;
    [ObservableProperty] private int _trackSeparationMin;
    [ObservableProperty] private int _albumSeparationMin;
    [ObservableProperty] private bool _noConsecutiveSlow;
    [ObservableProperty] private int _slowEnergyMax;
    [ObservableProperty] private int _randomWindowPercent;
    [ObservableProperty] private int _hourToleranceSec;
    [ObservableProperty][NotifyPropertyChangedFor(nameof(BudgetText))] private int _maxPenalty;
    [ObservableProperty] private int _trackPenalty;
    [ObservableProperty] private int _titlePenalty;
    [ObservableProperty] private int _artistPenalty;
    [ObservableProperty] private int _albumPenalty;
    [ObservableProperty] private int _energyPenalty;

    [ObservableProperty][NotifyCanExecuteChangedFor(nameof(SaveCommand), nameof(RevertCommand))][NotifyPropertyChangedFor(nameof(DirtyText))] private bool _isDirty;
    [ObservableProperty][NotifyCanExecuteChangedFor(nameof(SaveCommand), nameof(RevertCommand))] private bool _isBusy;
    [ObservableProperty] private string _status = "";
    [ObservableProperty] private bool _hasError;
    [ObservableProperty] private bool _loaded;
    /// <summary>Valeurs detaillees de l'assouplissement depliees.</summary>
    [ObservableProperty] private bool _showPenaltyDetails;
    public string DirtyText => IsDirty ? "NON ENREGISTRÉES" : "";

    /// <summary>Ce que l'ecart accepte veut dire, en une phrase.</summary>
    public string BudgetText => MaxPenalty == 0
        ? "Règles dures : un titre qui enfreint une séparation n'est tiré qu'en dernier recours, et c'est écrit dans le rapport de génération."
        : $"Écart accepté {MaxPenalty} : un titre légèrement trop proche (coûts cumulés jusqu'à {MaxPenalty}) peut être tiré sans assouplir les règles ; l'écart est écrit en information.";

    /// <summary>Prereglage courant (Personnalisé quand les valeurs ne correspondent a aucun).</summary>
    public RulesPreset Preset
    {
        get
        {
            bool defaults = TrackPenalty == DefaultTrackPenalty && TitlePenalty == DefaultTitlePenalty && ArtistPenalty == DefaultArtistPenalty && AlbumPenalty == DefaultAlbumPenalty && EnergyPenalty == DefaultEnergyPenalty;
            if (!defaults) return RulesPreset.Custom;
            return MaxPenalty switch { StrictBudget => RulesPreset.Strict, BalancedBudget => RulesPreset.Balanced, FlexibleBudget => RulesPreset.Flexible, _ => RulesPreset.Custom };
        }
    }
    public bool IsStrict => Preset == RulesPreset.Strict;
    public bool IsBalanced => Preset == RulesPreset.Balanced;
    public bool IsFlexible => Preset == RulesPreset.Flexible;
    /// <summary>« Réglage actuel : Équilibré » ou « Réglage actuel : personnalisé (valeurs détaillées) ».</summary>
    public string PresetText => Preset switch
    {
        RulesPreset.Strict => "Réglage actuel : Strict.",
        RulesPreset.Balanced => "Réglage actuel : Équilibré.",
        RulesPreset.Flexible => "Réglage actuel : Souple.",
        _ => "Réglage actuel : personnalisé (voir les valeurs détaillées).",
    };

    public int OverrideCount => Categories.Count(c => c.HasOverride);
    public string OverrideText => OverrideCount == 0 ? "aucune surcharge : les règles de la station s'appliquent à toutes les catégories" : $"{OverrideCount} catégorie{(OverrideCount > 1 ? "s" : "")} avec surcharge";

    partial void OnArtistSeparationMinChanged(int value) => Touch();
    partial void OnTitleSeparationMinChanged(int value) => Touch();
    partial void OnTrackSeparationMinChanged(int value) => Touch();
    partial void OnAlbumSeparationMinChanged(int value) => Touch();
    partial void OnNoConsecutiveSlowChanged(bool value) => Touch();
    partial void OnSlowEnergyMaxChanged(int value) => Touch();
    partial void OnRandomWindowPercentChanged(int value) => Touch();
    partial void OnHourToleranceSecChanged(int value) => Touch();
    partial void OnMaxPenaltyChanged(int value) => Touch();
    partial void OnTrackPenaltyChanged(int value) => Touch();
    partial void OnTitlePenaltyChanged(int value) => Touch();
    partial void OnArtistPenaltyChanged(int value) => Touch();
    partial void OnAlbumPenaltyChanged(int value) => Touch();
    partial void OnEnergyPenaltyChanged(int value) => Touch();

    private void Touch()
    {
        if (!_loading) IsDirty = true;
        OnPropertyChanged(nameof(OverrideCount)); OnPropertyChanged(nameof(OverrideText));
        OnPropertyChanged(nameof(Preset)); OnPropertyChanged(nameof(IsStrict)); OnPropertyChanged(nameof(IsBalanced)); OnPropertyChanged(nameof(IsFlexible)); OnPropertyChanged(nameof(PresetText));
        if (!_loading) foreach (var c in Categories) c.RefreshInherited();
    }

    public async Task LoadAsync()
    {
        IsBusy = true;
        try
        {
            _savedRules = await _store.GetRulesAsync(_stationId);
            Apply(_savedRules);
            var cats = await _store.GetCategoriesAsync(_stationId);
            var rules = (await _store.GetCategoryRulesAsync(_stationId)).ToDictionary(r => r.CategoryId);
            Categories.Clear();
            foreach (var c in cats.OrderBy(c => c.Kind == ItemKind.Music ? 0 : 1).ThenBy(c => c.Code)) Categories.Add(new CategoryRuleRowViewModel(c, rules.GetValueOrDefault(c.Id), Touch, ToDto));
            IsDirty = false;
            Loaded = true;
            Touch();
            IsDirty = false;
            SetStatus($"Règles chargées : {Categories.Count} catégorie{(Categories.Count > 1 ? "s" : "")}, {OverrideText}", false);
        }
        catch (Exception ex) { SetStatus("Règles indisponibles : " + ex.Message, true); }
        finally { IsBusy = false; }
    }

    private void Apply(RotationRulesDto r)
    {
        _loading = true;
        try
        {
            ArtistSeparationMin = r.ArtistSeparationMin; TitleSeparationMin = r.TitleSeparationMin; TrackSeparationMin = r.TrackSeparationMin; AlbumSeparationMin = r.AlbumSeparationMin;
            NoConsecutiveSlow = r.NoConsecutiveSlow; SlowEnergyMax = r.SlowEnergyMax; RandomWindowPercent = r.RandomWindowPercent; HourToleranceSec = r.HourToleranceSec;
            MaxPenalty = r.MaxPenalty; TrackPenalty = r.TrackPenalty; TitlePenalty = r.TitlePenalty; ArtistPenalty = r.ArtistPenalty; AlbumPenalty = r.AlbumPenalty; EnergyPenalty = r.EnergyPenalty;
        }
        finally { _loading = false; }
        foreach (var c in Categories) c.RefreshInherited();
    }

    public RotationRulesDto ToDto() => new(ArtistSeparationMin, TitleSeparationMin, AlbumSeparationMin, NoConsecutiveSlow, SlowEnergyMax, RandomWindowPercent, HourToleranceSec,
        TrackSeparationMin, MaxPenalty, TrackPenalty, TitlePenalty, ArtistPenalty, AlbumPenalty, EnergyPenalty);

    private bool CanSave() => IsDirty && !IsBusy;

    /// <summary>Enregistre les regles de la station puis chaque surcharge modifiee ; une ligne en erreur bloque l'enregistrement avec son message.</summary>
    [RelayCommand(CanExecute = nameof(CanSave))]
    private async Task Save()
    {
        var dto = ToDto();
        if (new[] { dto.ArtistSeparationMin, dto.TitleSeparationMin, dto.TrackSeparationMin, dto.AlbumSeparationMin, dto.MaxPenalty, dto.TrackPenalty, dto.TitlePenalty, dto.ArtistPenalty, dto.AlbumPenalty, dto.EnergyPenalty, dto.HourToleranceSec, dto.SlowEnergyMax }.Any(v => v < 0))
        { SetStatus("Les séparations, coûts et tolérances sont positifs ou nuls", true); return; }
        if (dto.RandomWindowPercent is < 1 or > 100) { SetStatus("La fenêtre de tirage est entre 1 et 100 %", true); return; }
        var rows = new List<(CategoryRuleRowViewModel Row, CategoryRuleDto Dto)>();
        foreach (var row in Categories.Where(r => r.IsDirty))
        {
            var d = row.ToDto(out var error);
            if (d is null) { row.Error = error; SetStatus(error, true); return; }
            rows.Add((row, d));
        }
        IsBusy = true;
        try
        {
            if (dto != _savedRules) { await _store.SaveRulesAsync(_stationId, dto); _savedRules = dto; }
            foreach (var (row, d) in rows) { await _store.SaveCategoryRuleAsync(d); row.Load(d.IsEmpty ? null : d); }
            IsDirty = false;
            OnPropertyChanged(nameof(OverrideCount)); OnPropertyChanged(nameof(OverrideText));
            SetStatus($"Règles enregistrées ({rows.Count} surcharge{(rows.Count > 1 ? "s" : "")} écrite{(rows.Count > 1 ? "s" : "")}) : elles s'appliquent aux prochaines générations", false);
        }
        catch (Exception ex) { SetStatus("Enregistrement refusé : " + ex.Message, true); }
        finally { IsBusy = false; }
    }

    [RelayCommand(CanExecute = nameof(CanSave))]
    private async Task Revert()
    {
        if (!await _dialogs.ConfirmAsync("Abandonner les modifications des règles ?", "Les règles enregistrées sont rechargées.", "Abandonner les modifications", ConfirmSeverity.Destructive, "Continuer l'édition")) return;
        await LoadAsync();
        SetStatus("Modifications abandonnées", false);
    }

    /// <summary>
    /// Prereglage d'assouplissement (« Strict », « Balanced », « Flexible ») : l'ecart accepte et les couts par defaut des regles ; les
    /// separations ne bougent pas (elles se reglent en minutes, au-dessus).
    /// </summary>
    [RelayCommand]
    private void ApplyPreset(string? preset)
    {
        if (!Enum.TryParse<RulesPreset>(preset, ignoreCase: true, out var p) || p == RulesPreset.Custom) return;
        TrackPenalty = DefaultTrackPenalty; TitlePenalty = DefaultTitlePenalty; ArtistPenalty = DefaultArtistPenalty; AlbumPenalty = DefaultAlbumPenalty; EnergyPenalty = DefaultEnergyPenalty;
        MaxPenalty = p switch { RulesPreset.Strict => StrictBudget, RulesPreset.Balanced => BalancedBudget, _ => FlexibleBudget };
        string name = p switch { RulesPreset.Strict => "Strict", RulesPreset.Balanced => "Équilibré", _ => "Souple" };
        SetStatus($"Assouplissement « {name} » choisi : « Enregistrer » pour l'appliquer aux prochaines générations", false);
    }

    private void SetStatus(string text, bool error) { Status = text; HasError = error; }
}
