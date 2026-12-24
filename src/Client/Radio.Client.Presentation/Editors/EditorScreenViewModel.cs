using CommunityToolkit.Mvvm.ComponentModel;
using CommunityToolkit.Mvvm.Input;
using Radio.Client.Presentation.Services;
using Radio.Client.Presentation.Shell;
using Radio.Client.Presentation.Shortcuts;

namespace Radio.Client.Presentation.Editors;

/// <summary>
/// Base des ecrans d'edition (cue, mix, voice track) : un ecran de la coquille, ouvert sur un element depuis un autre ecran (playlist,
/// mediatheque) et qui y revient a la fermeture ; l'antenne continue derriere. Les touches de l'antenne propres a la playlist (Espace,
/// carts) n'y agissent pas : Espace ecoute, les lettres posent (regle T6) ; FADE, STOP, les modes et la navigation restent valables. Sans
/// element, l'ecran montre un etat vide qui dit comment l'ouvrir. F1 affiche les touches de l'ecran (catalogue, portee de l'editeur).
/// </summary>
public abstract partial class EditorScreenViewModel : ScreenViewModel, IScreenKeyHandler
{
    protected EditorScreenViewModel(string key, string title, string iconKey, IDialogService dialogs, ShortcutScope scope) : base(key, title, iconKey)
    {
        Dialogs = dialogs;
        Scope = scope;
        Keys = ShortcutCatalog.UsesIn(scope);
    }

    protected IDialogService Dialogs { get; }
    public ShortcutScope Scope { get; }
    public override bool AntennaKeysActive => false;

    /// <summary>Touches de l'ecran (aide F1), dans l'ordre de l'inventaire du catalogue.</summary>
    public IReadOnlyList<KeyUse> Keys { get; }
    [ObservableProperty] private bool _showKeys;
    [RelayCommand] private void ToggleKeys() => ShowKeys = !ShowKeys;

    /// <summary>Navigation de la coquille (posee par elle) : Fermer revient a l'ecran d'origine.</summary>
    public Action<string>? Navigate { get; set; }

    /// <summary>Ecran d'ou l'editeur a ete ouvert (« antenne », « mediatheque ») et son nom ecrit sur le lien de retour.</summary>
    [ObservableProperty][NotifyPropertyChangedFor(nameof(ReturnText))] private string _returnKey = "antenne";
    [ObservableProperty][NotifyPropertyChangedFor(nameof(ReturnText))] private string _returnTitle = "Antenne";
    public string ReturnText => "Retour à " + ReturnTitle;

    /// <summary>Un element est ouvert (sinon : etat vide).</summary>
    public abstract bool HasContent { get; }
    public bool IsEmpty => !HasContent;

    protected void NotifyContent()
    {
        OnPropertyChanged(nameof(HasContent));
        OnPropertyChanged(nameof(IsEmpty));
    }

    protected void SetReturn(string? key, string? title)
    {
        if (!string.IsNullOrEmpty(key) && key != Key) { ReturnKey = key; ReturnTitle = title ?? key; }
    }

    /// <summary>Revient a l'ecran d'origine.</summary>
    [RelayCommand]
    public void GoBack() => Navigate?.Invoke(ReturnKey);

    public abstract bool HandleKey(KeyChord chord, bool inTextInput);

    /// <summary>Touches communes : F1 (touches de l'ecran), Échap ferme d'abord l'aide. Vrai si la touche est prise.</summary>
    protected bool HandleCommonKey(KeyChord chord)
    {
        if (EditorKeys.Is(chord, "F1")) { ShowKeys = !ShowKeys; return true; }
        if (ShowKeys && EditorKeys.Is(chord, "Escape")) { ShowKeys = false; return true; }
        return false;
    }
}
