using System.Collections.ObjectModel;
using CommunityToolkit.Mvvm.ComponentModel;
using CommunityToolkit.Mvvm.Input;
using Radio.Client.Core;
using Radio.Client.Presentation.Abstractions;
using Radio.Client.Presentation.Services;
using Radio.Contracts;

namespace Radio.Client.Presentation.Settings;

/// <summary>Un theme enregistre dans la liste de Parametres › Apparence.</summary>
public sealed partial class ThemePresetItem : ObservableObject
{
    public ThemePresetItem(ThemePresetConfig preset, IRelayCommand<ThemePresetItem> use, IAsyncRelayCommand<ThemePresetItem> delete)
    {
        Preset = preset;
        UseCommand = use;
        DeleteCommand = delete;
        Swatches = ThemeDesignerViewModel.SwatchesOf(preset.Colors);
    }

    public ThemePresetConfig Preset { get; }
    public string Name => Preset.Name;
    public string? Description => Preset.Description;
    public bool HasDescription => !string.IsNullOrWhiteSpace(Preset.Description);
    public IReadOnlyList<string> Swatches { get; }
    public IRelayCommand<ThemePresetItem> UseCommand { get; }
    public IAsyncRelayCommand<ThemePresetItem> DeleteCommand { get; }
    [ObservableProperty] private bool _isActive;
}

/// <summary>
/// Theme sur mesure (Parametres › Apparence, ADR-0050) : une description qui nomme des couleurs, un apercu applique a tout le poste, puis « Garder »
/// (un nom, enregistre aussitot dans les reglages du poste) ou « Annuler » (l'etat d'avant). Les themes gardes se reprennent ou se suppriment ; le thème d'origine
/// reste toujours a un clic. Tout echec s'ecrit ici et ne change rien. Tout se passe sur ce poste ; toute palette passe par le garde-fou.
/// </summary>
public sealed partial class ThemeDesignerViewModel : ObservableObject
{
    private static readonly string[] SwatchKeys = { "Brush.Bg", "Brush.Layer2", "Brush.Layer4", "Brush.Text.Primary", "Brush.Cue", "Brush.Cue.Fill" };

    private readonly ClientConfig _config;
    private readonly IDialogService _dialogs;
    private readonly Action<IReadOnlyDictionary<string, string>> _apply;
    private readonly Func<DateTime> _utcNow;
    private IReadOnlyDictionary<string, string>? _previewColors;
    private string? _previewDescription;

    public ThemeDesignerViewModel(ClientConfig config, IDialogService dialogs, Action<IReadOnlyDictionary<string, string>>? apply, Func<DateTime>? utcNow = null)
    {
        _config = config;
        _dialogs = dialogs;
        _apply = apply ?? (_ => { });
        _utcNow = utcNow ?? (() => DateTime.UtcNow);
        Refresh();
        // Une session qui s'ouvre repart du theme enregistre : un apercu reste d'une session fermee ne survit pas. Un theme choisi mais illisible
        // laisse le theme d'origine : ici, on le dit.
        ReapplyActive();
    }

    /// <summary>Les couleurs qui resument un theme : fonds, texte, accent.</summary>
    public static IReadOnlyList<string> SwatchesOf(IReadOnlyDictionary<string, string> colors)
    {
        var palette = ThemeGuard.Expand(colors);
        return SwatchKeys.Select(k => palette[k]).ToList();
    }

    public int MaxDescriptionLength => ThemeGuard.MaxDescriptionLength;
    public int MaxNameLength => ThemeGuard.MaxNameLength;

    // ------------------------------------------------------------------ description

    [ObservableProperty][NotifyCanExecuteChangedFor(nameof(CreateCommand))] private string _description = "";
    [ObservableProperty][NotifyPropertyChangedFor(nameof(HasError))] private string _errorText = "";
    [ObservableProperty][NotifyPropertyChangedFor(nameof(HasStatus))] private string _statusText = "";

    public bool HasError => ErrorText.Length > 0;
    public bool HasStatus => StatusText.Length > 0;

    private bool CanCreate() => !string.IsNullOrWhiteSpace(Description);

    [RelayCommand(CanExecute = nameof(CanCreate))]
    private void Create()
    {
        ErrorText = "";
        StatusText = "";
        if (ThemeGuard.CleanDescription(Description) is not { } description)
        {
            ErrorText = $"Décrivez le thème voulu en {ThemeGuard.MaxDescriptionLength} caractères au plus.";
            return;
        }
        if (ThemeComposer.Compose(description) is not { } theme)
        {
            ErrorText = $"Aucune couleur reconnue dans cette description. Nommez-en une ou deux parmi : {ThemeComposer.KnownColors}.";
            return;
        }
        ShowPreview(theme, description);
    }

    // ------------------------------------------------------------------ apercu

    [ObservableProperty][NotifyPropertyChangedFor(nameof(CanChoose))] private bool _hasPreview;
    [ObservableProperty][NotifyCanExecuteChangedFor(nameof(KeepCommand))] private string _previewName = "";
    [ObservableProperty][NotifyPropertyChangedFor(nameof(HasPreviewCorrections))] private string _previewCorrections = "";
    [ObservableProperty] private IReadOnlyList<string> _previewSwatches = Array.Empty<string>();

    public bool HasPreviewCorrections => PreviewCorrections.Length > 0;

    /// <summary>Reprendre ou supprimer un theme attend que l'apercu soit garde ou annule.</summary>
    public bool CanChoose => !HasPreview;

    private void ShowPreview(ComposedTheme theme, string description)
    {
        var guarded = ThemeGuard.Repair(theme.Colors);
        if (guarded.Refusal is { } refusal)
        {
            ErrorText = refusal;
            return;
        }
        if (!TryApply(ThemeGuard.Expand(guarded.Colors))) return;
        _previewColors = guarded.Colors;
        _previewDescription = description;
        PreviewName = ThemeGuard.CleanText(theme.Name, ThemeGuard.MaxNameLength) ?? "Thème sur mesure";
        PreviewCorrections = string.Join(" ", guarded.Corrections.Distinct().Take(6));
        PreviewSwatches = SwatchesOf(guarded.Colors);
        HasPreview = true;
    }

    private bool CanKeep() => !string.IsNullOrWhiteSpace(PreviewName);

    /// <summary>« Garder » : le theme montre, sous ce nom, enregistre tout de suite dans les reglages du poste et applique aux prochains lancements.</summary>
    [RelayCommand(CanExecute = nameof(CanKeep))]
    private void Keep()
    {
        if (_previewColors is not { } colors) return;
        var preset = new ThemePresetConfig
        {
            Id = Guid.NewGuid().ToString("N"),
            Name = UniqueName(ThemeGuard.CleanText(PreviewName, ThemeGuard.MaxNameLength) ?? "Thème sur mesure"),
            Description = _previewDescription,
            CreatedUtc = _utcNow(),
            Colors = new Dictionary<string, string>(colors, StringComparer.Ordinal),
        };
        _config.ThemePresets.Add(preset);
        _config.ActiveThemeId = preset.Id;
        ClosePreview();
        Description = "";
        Refresh();
        Save($"Thème « {preset.Name} » gardé : c'est maintenant le thème de ce poste.");
    }

    private string UniqueName(string name)
    {
        string candidate = name;
        for (int i = 2; _config.ThemePresets.Any(p => string.Equals(p.Name, candidate, StringComparison.OrdinalIgnoreCase)); i++)
            candidate = $"{name} ({i})";
        return candidate;
    }

    /// <summary>« Annuler » : retour exact a l'etat d'avant l'apercu.</summary>
    [RelayCommand]
    private void DiscardPreview()
    {
        ClosePreview();
        ReapplyActive();
        StatusText = "Aperçu annulé : le thème précédent est rétabli.";
    }

    private void ClosePreview()
    {
        HasPreview = false;
        _previewColors = null;
        _previewDescription = null;
        PreviewName = "";
        PreviewCorrections = "";
        PreviewSwatches = Array.Empty<string>();
    }

    // ------------------------------------------------------------------ themes enregistres

    public ObservableCollection<ThemePresetItem> Presets { get; } = new();
    [ObservableProperty] private bool _isOriginActive;

    /// <summary>Le thème d'origine, toujours accessible : abandonne aussi un apercu.</summary>
    [RelayCommand]
    private void UseOrigin()
    {
        ClosePreview();
        _config.ActiveThemeId = null;
        ErrorText = "";
        TryApply(ThemeGuard.OriginPalette);
        Refresh();
        Save("Thème d'origine rétabli.");
    }

    [RelayCommand]
    private void UsePreset(ThemePresetItem? item)
    {
        if (item is null || !CanChoose) return;
        ErrorText = "";
        StatusText = "";
        var (palette, problem) = ClientThemes.Palette(item.Preset);
        if (palette is null)
        {
            ErrorText = problem ?? "Ce thème ne peut pas s'appliquer.";
            return;
        }
        if (!TryApply(palette)) return;
        _config.ActiveThemeId = item.Preset.Id;
        Refresh();
        Save($"Thème « {item.Name} » appliqué.");
    }

    [RelayCommand]
    private async Task DeletePresetAsync(ThemePresetItem? item)
    {
        if (item is null || !CanChoose) return;
        if (!await _dialogs.ConfirmAsync($"Supprimer le thème « {item.Name} » ?", "Il disparaît de ce poste. Un thème supprimé ne se récupère pas : il faudrait le recréer.",
                "Supprimer le thème", ConfirmSeverity.Destructive, "Garder le thème")) return;
        bool wasActive = _config.ActiveThemeId == item.Preset.Id;
        _config.ThemePresets.RemoveAll(p => p.Id == item.Preset.Id);
        if (wasActive)
        {
            _config.ActiveThemeId = null;
            TryApply(ThemeGuard.OriginPalette);
        }
        Refresh();
        Save(wasActive ? $"Thème « {item.Name} » supprimé : retour au thème d'origine." : $"Thème « {item.Name} » supprimé.");
    }

    private void ReapplyActive()
    {
        var (palette, problem) = ClientThemes.Active(_config);
        if (problem is not null) ErrorText = problem;
        TryApply(palette ?? ThemeGuard.OriginPalette);
    }

    /// <summary>Applique une palette ; un echec revient au thème d'origine et se dit, sans rien casser.</summary>
    private bool TryApply(IReadOnlyDictionary<string, string> palette)
    {
        try
        {
            _apply(palette);
            return true;
        }
        catch (Exception ex)
        {
            ErrorText = $"Le thème n'a pas pu s'appliquer : {ex.Message}";
            try { _apply(ThemeGuard.OriginPalette); } catch (Exception) { }
            return false;
        }
    }

    private void Refresh()
    {
        Presets.Clear();
        foreach (var preset in _config.ThemePresets)
            Presets.Add(new ThemePresetItem(preset, UsePresetCommand, DeletePresetCommand) { IsActive = preset.Id == _config.ActiveThemeId });
        IsOriginActive = _config.ActiveThemeId is null;
    }

    private void Save(string done)
    {
        try
        {
            _config.Save();
            StatusText = done;
        }
        catch (Exception ex) when (ex is IOException or UnauthorizedAccessException)
        {
            StatusText = "";
            ErrorText = $"{done} Mais les réglages du poste n'ont pas pu s'écrire ({ex.Message}) : le choix sera perdu au prochain lancement.";
        }
    }
}
