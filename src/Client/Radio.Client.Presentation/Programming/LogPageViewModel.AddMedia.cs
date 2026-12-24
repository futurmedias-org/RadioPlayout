using CommunityToolkit.Mvvm.ComponentModel;
using CommunityToolkit.Mvvm.Input;
using Radio.Client.Core;
using Radio.Client.Presentation.ViewModels;

namespace Radio.Client.Presentation.Programming;

/// <summary>
/// Composer une heure depuis la mediatheque : la fenetre « Ajouter des éléments » a cote de la liste du jour, et le depot de
/// titres glisses (depuis cette fenetre ou le volet Médiathèque) a la place voulue dans l'heure.
/// </summary>
public sealed partial class LogPageViewModel
{
    /// <summary>Magasin de la mediatheque (recherche, arbre) ; null : la fenetre d'ajout n'est pas proposee.</summary>
    public IMediaStore? MediaStore { get; set; }

    /// <summary>Fenetre « Ajouter des éléments » ouverte (null : fermee). Elle n'est pas modale : la liste du jour reste utilisable.</summary>
    [ObservableProperty][NotifyPropertyChangedFor(nameof(IsAddPickerOpen))] private LogAddPickerViewModel? _addPicker;
    public bool IsAddPickerOpen => AddPicker is not null;

    /// <summary>Le focus clavier est dans la fenetre d'ajout (pose par la vue) : ses touches passent avant celles de la liste du jour.</summary>
    public bool FocusInPicker { get; set; }

    /// <summary>La vue donne le focus a la recherche de la fenetre d'ajout (ouverture, Inser alors qu'elle est ouverte).</summary>
    public event Action? FocusPickerSearchRequested;
    /// <summary>La vue rend le clavier a la liste du jour (fermeture de la fenetre d'ajout).</summary>
    public event Action? FocusDayListRequested;

    /// <summary>Inser, ou « Ajouter… » : ouvre la fenetre d'ajout (ou y ramene le clavier si elle est deja ouverte).</summary>
    [RelayCommand]
    public void OpenAddPicker()
    {
        if (MediaStore is not { } store) { Log.Status = "Médiathèque indisponible sur ce poste : ajout impossible."; return; }
        AddPicker ??= new LogAddPickerViewModel(Log, store.PageAsync, store.CategoriesAsync, CloseAddPicker);
        FocusPickerSearchRequested?.Invoke();
    }

    public void CloseAddPicker()
    {
        if (AddPicker is null) return;
        AddPicker = null;
        FocusInPicker = false;
        FocusDayListRequested?.Invoke();
    }

    /// <summary>
    /// Place d'un depot de titres de la mediatheque sur une rangee de la liste du jour : avant ou apres une ligne, avant un ecran (son en-tete),
    /// au debut d'une heure depliee ou en fin d'une heure repliee (son en-tete). Recalee au bord d'un ecran pub ; null hors de toute heure.
    /// </summary>
    public LogMediaPlace? DropPlace(LogRow? target, bool after) => target switch
    {
        LogLineRow line => LogEditorViewModel.PlaceAt(line.Entry, after),
        LogScreenRow screen => LogEditorViewModel.PlaceAt(screen.First, after: false),
        LogHourRow hour => LogEditorViewModel.PlaceIn(hour.Hour, hour.Hour.IsExpanded ? 0 : hour.Hour.Lines.Count),
        _ => null,
    };

    /// <summary>Pourquoi un depot sur cette rangee est refuse (heure non generee, passee, chargee, autre heure…) ; null s'il est accepte.</summary>
    public string? DropRefusal(LogRow? target, bool after)
        => DropPlace(target, after) is { } place ? Log.MediaInsertRefusal(place.Hour) : "posez les titres sur une ligne d'une heure";

    /// <summary>Depot de titres glisses : inseres dans leur ordre a la place visee ; un refus est dit dans la ligne d'etat.</summary>
    public async Task<LogMediaInsertOutcome> DropMediaAsync(IReadOnlyList<long> mediaIds, LogRow? target, bool after)
    {
        if (mediaIds.Count == 0) return new LogMediaInsertOutcome(0, null);
        if (DropRefusal(target, after) is { } why) { Log.SayDropRefusal(why); return new LogMediaInsertOutcome(0, why); }
        return await Log.InsertMediaRangeAsync(DropPlace(target, after)!, mediaIds);
    }
}
