using Radio.Client.Presentation.Shortcuts;

namespace Radio.Client.Presentation.Programming;

/// <summary>Touches de la fenetre « Ajouter des éléments » du LOG.</summary>
public sealed partial class ProgrammingScreenViewModel
{
    /// <summary>
    /// Inser ouvre la fenetre d'ajout (ou y ramene le clavier). Fenetre ouverte : Échap la ferme ; le clavier dans la fenetre, la frappe reste au
    /// champ, ↑ ↓ changent le resultat actif, Entrée l'insere apres la ligne choisie, Maj+Entrée en fin d'heure, et les touches qui agiraient sur
    /// la ligne du LOG (Suppr, Espace, Inser, Ctrl+↑ ↓) n'y font rien. Le clavier dans la liste du jour, ses touches restent les siennes.
    /// Null : la touche n'est pas pour la fenetre d'ajout.
    /// </summary>
    private bool? LogAddKey(string key, bool plain, bool ctrl, KeyModifiers mods, bool inTextInput)
    {
        if (LogPage.AddPicker is { } picker)
        {
            if (key == "Escape" && plain) { picker.CancelCommand.Execute(null); return true; }
            if (LogPage.FocusInPicker)
            {
                switch (key)
                {
                    case "Down" when plain: picker.MoveSelection(+1); return true;
                    case "Up" when plain: picker.MoveSelection(-1); return true;
                    case "Return" when plain:
                        if (picker.ConfirmCommand.CanExecute(null)) picker.ConfirmCommand.Execute(null);
                        return true;
                    case "Return" when mods == KeyModifiers.Shift:
                        if (picker.ConfirmEndCommand.CanExecute(null)) picker.ConfirmEndCommand.Execute(null);
                        return true;
                    case "Up" or "Down" when ctrl: return true;
                    case "Return": return true;
                    case "Space" or "Delete" or "Insert" or "R": return inTextInput ? null : true;
                }
                return null;
            }
        }
        if (key == "Insert" && plain && !inTextInput) { LogPage.OpenAddPicker(); return true; }
        return null;
    }
}
