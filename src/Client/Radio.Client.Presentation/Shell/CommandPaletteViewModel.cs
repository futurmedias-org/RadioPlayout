using System.Collections.ObjectModel;
using System.Globalization;
using System.Text;
using System.Windows.Input;
using CommunityToolkit.Mvvm.ComponentModel;
using CommunityToolkit.Mvvm.Input;

namespace Radio.Client.Presentation.Shell;

/// <summary>
/// Une action de la palette : titre (verbe), section, raccourci ecrit, icone, commande. <see cref="LockedReason"/> dit pourquoi l'action ne
/// part pas en ce moment (verrou AUTO) : l'action reste listee, la raison est ecrite.
/// </summary>
public sealed partial class PaletteCommand : ObservableObject
{
    private readonly Func<string?>? _lockedReason;

    public PaletteCommand(string title, string section, string? gesture, string iconKey, ICommand command, object? parameter = null, string? keywords = null, Func<string?>? lockedReason = null)
    {
        Title = title;
        Section = section;
        Gesture = gesture ?? "";
        IconKey = iconKey;
        Command = command;
        Parameter = parameter;
        Keywords = keywords ?? "";
        _lockedReason = lockedReason;
        SearchText = CommandPaletteViewModel.Fold($"{title} {section} {Gesture} {Keywords}");
    }

    public string Title { get; }
    public string Section { get; }
    /// <summary>Raccourci ecrit en francais (« Ctrl+Entrée ») ; vide sans raccourci.</summary>
    public string Gesture { get; }
    public bool HasGesture => Gesture.Length > 0;
    public string IconKey { get; }
    public ICommand Command { get; }
    public object? Parameter { get; }
    public string Keywords { get; }
    internal string SearchText { get; }

    /// <summary>Raison ecrite d'un refus actuel (« Désactivé en AUTO… »), null quand l'action part.</summary>
    public string? LockedReason => _lockedReason?.Invoke();
    public bool IsLocked => LockedReason is not null;
    public bool CanExecute => Command.CanExecute(Parameter);

    /// <summary>Recalcule l'etat affiche (verrou, disponibilite) a l'ouverture de la palette.</summary>
    public void Refresh()
    {
        OnPropertyChanged(nameof(LockedReason));
        OnPropertyChanged(nameof(IsLocked));
        OnPropertyChanged(nameof(CanExecute));
    }
}

/// <summary>
/// Palette de commandes (Ctrl+K) : toutes les actions du poste avec leur raccourci, filtrees a la frappe (sans accents ni casse, chaque
/// mot doit apparaitre), ↑ ↓ pour choisir, Entrée pour lancer, Échap pour fermer. Les actions viennent du catalogue de raccourcis
/// (<see cref="ShortcutMap"/>) et de la navigation ; un ecran peut en ajouter (<see cref="Register"/>).
/// </summary>
public sealed partial class CommandPaletteViewModel : ObservableObject
{
    private readonly List<PaletteCommand> _all = new();

    public ObservableCollection<PaletteCommand> Results { get; } = new();

    [ObservableProperty] private bool _isOpen;
    [ObservableProperty] private string _query = "";
    [ObservableProperty] private PaletteCommand? _selected;

    /// <summary>Nombre d'actions trouvees, ecrit sous le champ (« 12 actions »).</summary>
    public string CountText => Results.Count switch { 0 => "Aucune action ne correspond", 1 => "1 action", _ => $"{Results.Count} actions" };

    /// <summary>Actions connues (toutes sections), dans l'ordre d'enregistrement.</summary>
    public IReadOnlyList<PaletteCommand> All => _all;

    public void Register(PaletteCommand command) => _all.Add(command);

    public void RegisterRange(IEnumerable<PaletteCommand> commands) => _all.AddRange(commands);

    /// <summary>Oublie toutes les actions (la coquille les reconstruit quand les raccourcis du poste changent).</summary>
    public void Clear() => _all.Clear();

    partial void OnQueryChanged(string value) => Filter();

    [RelayCommand]
    public void Open()
    {
        Query = "";
        foreach (var c in _all) c.Refresh();
        Filter();
        IsOpen = true;
    }

    [RelayCommand]
    public void Close() => IsOpen = false;

    [RelayCommand]
    public void Toggle()
    {
        if (IsOpen) Close();
        else Open();
    }

    /// <summary>Deplace la selection (↑ = −1, ↓ = +1), en boucle.</summary>
    public void Move(int delta)
    {
        if (Results.Count == 0) { Selected = null; return; }
        int i = Selected is null ? -1 : Results.IndexOf(Selected);
        i = ((i + delta) % Results.Count + Results.Count) % Results.Count;
        Selected = Results[i];
    }

    /// <summary>Lance l'action choisie (Entrée) ; la palette se ferme d'abord, l'action agit sur l'ecran derriere.</summary>
    [RelayCommand]
    public void ExecuteSelected() => Execute(Selected);

    [RelayCommand]
    public void Execute(PaletteCommand? command)
    {
        if (command is null) return;
        Close();
        if (command.Command.CanExecute(command.Parameter)) command.Command.Execute(command.Parameter);
    }

    private void Filter()
    {
        var words = Fold(Query).Split(' ', StringSplitOptions.RemoveEmptyEntries);
        Results.Clear();
        foreach (var c in _all)
            if (words.All(w => c.SearchText.Contains(w, StringComparison.Ordinal))) Results.Add(c);
        Selected = Results.FirstOrDefault();
        OnPropertyChanged(nameof(CountText));
    }

    /// <summary>
    /// Texte sans accents ni casse (« Médiathèque » → « mediatheque ») pour la recherche. Les symboles des gestes macOS deviennent des mots
    /// (« ⇧⌘G » → « maj cmd g ») : sur Mac, « cmd s » ou « option » trouvent les raccourcis ecrits « ⌘S », « ⌥1 ».
    /// </summary>
    public static string Fold(string text)
    {
        var d = text.Normalize(NormalizationForm.FormD);
        var sb = new StringBuilder(d.Length);
        foreach (var ch in d)
        {
            string? word = ch switch
            {
                '⌘' => " cmd ",
                '⌥' => " option ",
                '⇧' => " maj ",
                '⌃' => " ctrl ",
                '↩' => " entree ",
                '⎋' => " echap ",
                '⌫' => " retour ",
                '⌦' => " suppr ",
                _ => null,
            };
            if (word is not null) sb.Append(word);
            else if (CharUnicodeInfo.GetUnicodeCategory(ch) != UnicodeCategory.NonSpacingMark) sb.Append(char.ToLowerInvariant(ch));
        }
        return sb.ToString();
    }
}
