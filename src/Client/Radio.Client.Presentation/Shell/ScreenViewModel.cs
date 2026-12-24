using CommunityToolkit.Mvvm.ComponentModel;

namespace Radio.Client.Presentation.Shell;

/// <summary>
/// Un ecran de la coquille (Antenne, Programmation, Médiathèque, Piges…) : une entree du rail de navigation et une vue. La vue est trouvee
/// par convention de nom (XxxScreenViewModel → XxxScreenView dans Radio.Client.Desktop.Views, voir ViewLocator) ; l'ecran ne connait
/// pas sa vue. <see cref="OnActivated"/> / <see cref="OnDeactivated"/> suivent la navigation (charger a la premiere visite, couper un
/// rafraichissement inutile quand l'ecran est cache).
/// </summary>
public abstract partial class ScreenViewModel : ObservableObject
{
    protected ScreenViewModel(string key, string title, string iconKey)
    {
        Key = key;
        Title = title;
        IconKey = iconKey;
    }

    /// <summary>Cle stable de navigation (« antenne », « programmation »…), aussi utilisee par la palette de commandes.</summary>
    public string Key { get; }

    /// <summary>Titre de l'ecran (rail, palette, en-tete), en francais.</summary>
    public string Title { get; }

    /// <summary>Cle de l'icone du systeme de design (« Icon.radio-tower »).</summary>
    public string IconKey { get; }

    /// <summary>L'ecran est celui affiche.</summary>
    [ObservableProperty] private bool _isActive;

    /// <summary>
    /// Les touches propres a l'antenne (Espace = PLAY NEXT, carts F1–F11, ON, actions sur la ligne de playlist) agissent sur cet ecran. Faux pour
    /// les ecrans qui donnent un autre sens a ces touches (mediatheque : F2 fiche, F5 actualiser, Espace ne joue rien dans une liste ; editeurs :
    /// Espace ecoute). FADE, STOP, les modes et la navigation restent valables partout (<see cref="ShortcutBinding.IsGlobal"/>).
    /// </summary>
    public virtual bool AntennaKeysActive => true;

    /// <summary>Les touches des carts (F1–F9, F11, Maj+F1–F12) jouent depuis cet ecran : l'Antenne, et le Cartoucheur qui n'a pas les autres touches de l'antenne.</summary>
    public virtual bool CartKeysActive => AntennaKeysActive;

    /// <summary>Petit badge ecrit sur l'entree du rail (« ● » modifications non enregistrees, « REC » prise en cours) ; vide = aucun.</summary>
    [ObservableProperty] private string _badge = "";
    /// <summary>Ton du badge (warning, onair, cue…).</summary>
    [ObservableProperty] private string _badgeTone = "warning";

    /// <summary>Appele quand l'ecran devient visible (premiere visite comprise).</summary>
    public virtual void OnActivated() { }

    /// <summary>Appele quand un autre ecran prend sa place.</summary>
    public virtual void OnDeactivated() { }
}

/// <summary>
/// Ecran annonce mais pas encore construit dans le nouveau poste : etat vide qui dit ce qui viendra et ou le trouver en attendant.
/// Remplace par le vrai ecran quand il existe (docs/ux/poste-avalonia.md, « Ajouter un écran »).
/// </summary>
public sealed class ComingSoonScreenViewModel : ScreenViewModel
{
    public ComingSoonScreenViewModel(string key, string title, string iconKey, string summary, string meanwhile)
        : base(key, title, iconKey)
    {
        Summary = summary;
        Meanwhile = meanwhile;
    }

    /// <summary>Ce que l'ecran fera (une phrase).</summary>
    public string Summary { get; }

    /// <summary>Ou faire la meme chose aujourd'hui.</summary>
    public string Meanwhile { get; }
}
