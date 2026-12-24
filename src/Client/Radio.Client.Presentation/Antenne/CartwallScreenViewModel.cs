using Radio.Client.Presentation.Shell;
using Radio.Client.Presentation.Shortcuts;
using Radio.Client.Presentation.ViewModels;

namespace Radio.Client.Presentation.Antenne;

/// <summary>
/// Ecran Cartoucheur : les pages de carts en pleine taille, deux volets, SOLO / MIX, et ce qui les remplit (clic, clic droit, depot depuis la mediatheque). Toute la logique est dans
/// <see cref="CartwallViewModel"/>, qui vit sans cet ecran : F1–F9, F11 et Maj+F1–F12 jouent aussi depuis l'Antenne, le cartoucheur n'a pas besoin d'etre affiche pour jouer.
/// Il se detache vers le second ecran comme les autres.
/// </summary>
public sealed class CartwallScreenViewModel : ScreenViewModel, IScreenKeyHandler
{
    public CartwallScreenViewModel(CartwallViewModel cartwall) : base("cartoucheur", "Cartoucheur", "Icon.layout-grid") => Cartwall = cartwall;

    public CartwallViewModel Cartwall { get; }

    /// <summary>Pas de playlist ici : Espace ne lance jamais PLAY NEXT depuis le cartoucheur, Suppr ne retire aucune ligne. Les touches de securite restent (FADE, STOP, modes).</summary>
    public override bool AntennaKeysActive => false;

    /// <summary>F1–F9, F11 et Maj+F1–F12 jouent les cases, y compris dans une fenetre detachee.</summary>
    public override bool CartKeysActive => true;

    /// <summary>Ouvre la mediatheque, d'ou un glisser revient par le rail ; pose par la coquille.</summary>
    public Action? OpenLibrary { get; set; }

    public override void OnDeactivated() => Cartwall.ClosePicker();

    /// <summary>Choix d'un son ouvert : la frappe reste a la recherche, ↑ ↓ choisissent, Entrée place, Échap ferme ; Espace ne fait rien sous le choix. Les touches de fonction passent.</summary>
    public bool HandleKey(KeyChord chord, bool inTextInput)
    {
        if (Cartwall.Picker is not { } picker) return false;
        switch (chord.Key)
        {
            case "Escape":
                picker.CancelCommand.Execute(null);
                return true;
            case "Down":
                picker.MoveSelection(+1);
                return true;
            case "Up":
                picker.MoveSelection(-1);
                return true;
            case "Return":
            case "Enter":
                if (picker.ConfirmCommand.CanExecute(null)) _ = picker.ConfirmCommand.ExecuteAsync(null);
                return true;
            case "Space":
                return !inTextInput;
            default:
                return false;
        }
    }

    public void BrowseLibrary()
    {
        Cartwall.ClosePicker();
        OpenLibrary?.Invoke();
    }
}
