using System.Collections.ObjectModel;
using System.ComponentModel;
using CommunityToolkit.Mvvm.ComponentModel;
using CommunityToolkit.Mvvm.Input;
using Radio.Client.Presentation.Shortcuts;
using Radio.Client.Presentation.ViewModels;
using Radio.Contracts;

namespace Radio.Client.Presentation.Programming;

/// <summary>Un point releve par la verification de la grille : gravite ecrite, phrase, cases concernees (clic = les selectionner).</summary>
public sealed class GridIssue
{
    public GridIssue(ConflictSeverity severity, string text, IReadOnlyList<GridCellViewModel> cells, string advice = "")
    {
        Severity = severity;
        Text = text;
        Cells = cells;
        Advice = advice;
    }

    public ConflictSeverity Severity { get; }
    /// <summary>« À CORRIGER », « À VÉRIFIER », « INFO » (jamais la couleur seule).</summary>
    public string SeverityLabel => ScheduleConflictText.SeverityLabel(Severity);
    public bool IsError => Severity == ConflictSeverity.Error;
    public bool IsWarning => Severity == ConflictSeverity.Warning;
    public string Text { get; }
    public string Advice { get; }
    public bool HasAdvice => Advice.Length > 0;
    public IReadOnlyList<GridCellViewModel> Cells { get; }
}

/// <summary>En-tete d'un jour de la grille (« LUN ») : un clic choisit (ou laisse) la journee.</summary>
public sealed record GridDayHeader(int DayOfWeek, string Label)
{
    public string Tooltip => $"{GridEditorViewModel.DayName(DayOfWeek)} : choisir (ou laisser) les 24 heures";
}

/// <summary>Une heure proposee pour une exception de date : « Toute la journée » (null) ou « 08:00 ».</summary>
public sealed record ExceptionHourChoice(int? Hour, string Label);

/// <summary>
/// Programmation › GRILLE du poste Avalonia (lot 3) : compose <see cref="GridEditorViewModel"/> (7 × 24 cases, horloge et sequence,
/// rotations, exceptions datees, copier / coller une journee, pinceau) et ajoute la verification de la grille : heures sans horloge,
/// horloges qui ne tombent pas a l'heure (manque, deborde), cases dont l'horloge attend une sequence qu'elles n'ont pas. Recalculee a chaque
/// rendu de la grille, sur la couche affichee.
/// </summary>
public sealed partial class GridPageViewModel : ObservableObject
{
    public GridPageViewModel(GridEditorViewModel grid)
    {
        Grid = grid;
        grid.PropertyChanged += OnGridChanged;
        HourChoices = new[] { new ExceptionHourChoice(null, "Toute la journée") }.Concat(Enumerable.Range(0, 24).Select(h => new ExceptionHourChoice(h, GridEditorViewModel.HourLabel(h)))).ToList();
        _exceptionHour = HourChoices[0];
        DayButtons = GridEditorViewModel.DisplayDays.Select(d => new GridDayHeader(d, GridEditorViewModel.DayShort(d))).ToList();
    }

    /// <summary>Les sept jours, lundi en premier.</summary>
    public IReadOnlyList<GridDayHeader> DayButtons { get; }

    public GridEditorViewModel Grid { get; }
    public ObservableCollection<GridIssue> Issues { get; } = new();
    [ObservableProperty] private string _validationText = "";
    [ObservableProperty] private bool _isValid = true;

    /// <summary>Heures proposees pour une exception.</summary>
    public IReadOnlyList<ExceptionHourChoice> HourChoices { get; }
    [ObservableProperty] private ExceptionHourChoice _exceptionHour;
    partial void OnExceptionHourChanged(ExceptionHourChoice value) => Grid.NewExceptionHour = value.Hour;

    private void OnGridChanged(object? sender, PropertyChangedEventArgs e)
    {
        if (e.PropertyName is nameof(GridEditorViewModel.CoverageText) or nameof(GridEditorViewModel.DirtyCount) or nameof(GridEditorViewModel.IsBusy)) Validate();
    }

    /// <summary>Releve les points de la couche affichee (heures sans horloge, horloges hors cible, sequences manquantes).</summary>
    public void Validate()
    {
        Issues.Clear();
        var cells = Grid.AllCells.ToList();
        var empty = cells.Where(c => !c.HasClock).ToList();
        if (empty.Count > 0)
            Issues.Add(new GridIssue(ConflictSeverity.Error,
                empty.Count == 1 ? $"1 heure sans horloge : {Where(empty)}" : $"{empty.Count} heures sans horloge : {Where(empty)}",
                empty, $"La génération laisserait ces heures vides : affectez une horloge (pinceau, ou {ShortcutCatalog.Display("Return")} sur la sélection)."));
        foreach (var group in cells.Where(c => c.HasClock).GroupBy(c => c.ClockId))
        {
            var clock = Grid.Clocks.FirstOrDefault(c => c.Id == group.Key);
            if (clock is null) continue;
            var list = Grid.Lists.FirstOrDefault(l => l.Id == clock.LogListId);
            var plan = ClockPlanner.Compute(clock.Slots.OrderBy(s => s.Position).ToList(), ClockPlanner.TargetFor(list));
            var where = group.ToList();
            if (plan.IsOver || plan.IsUnder)
                Issues.Add(new GridIssue(ConflictSeverity.Warning,
                    $"Horloge {clock.Code} : {plan.StateText.ToLowerInvariant()} sur {ClockPlanner.Time(plan.TargetMs)} ({Cases(where.Count)})",
                    where, "Ouvrez l'horloge (clic droit › Modifier l'horloge) : la durée prévue s'affiche contre la cible."));
            // Un bloc de sequence sans sequence imposee, ou un remplissage sans source propre, tire dans la sequence de la case.
            bool needsSequence = clock.Slots.Any(s => (s.Kind == ClockSlotKind.Template && s.MusicTemplateId is null)
                || (s.Kind == ClockSlotKind.Fill && s.MusicTemplateId is null && s.Source.CategoryId is null && s.Source.VirtualFolderId is null && s.MediaItemId is null));
            var withoutSequence = where.Where(c => !c.HasSequence).ToList();
            if (needsSequence && withoutSequence.Count > 0)
                Issues.Add(new GridIssue(ConflictSeverity.Warning,
                    $"Horloge {clock.Code} : {Cases(withoutSequence.Count)} sans séquence musicale",
                    withoutSequence, "Ses blocs musicaux tirent dans la séquence de la case : choisissez une séquence et « Séquence seule » sur ces cases."));
        }
        IsValid = Issues.Count == 0;
        ValidationText = IsValid ? "Grille complète : chaque heure a une horloge à l'heure et sa séquence."
            : $"{Issues.Count(i => i.IsError)} à corriger · {Issues.Count(i => !i.IsError)} à vérifier";
    }

    private static string Cases(int n) => n == 1 ? "1 case" : $"{n} cases";

    /// <summary>« lundi 00:00–05:00, dimanche 23:00 » : les cases regroupees par jour et par plage continue (au plus trois jours ecrits).</summary>
    public static string Where(IReadOnlyList<GridCellViewModel> cells)
    {
        var parts = new List<string>();
        foreach (var day in cells.GroupBy(c => c.Column).OrderBy(g => g.Key))
        {
            var hours = day.Select(c => c.Hour).OrderBy(h => h).ToList();
            var ranges = new List<string>();
            int start = hours[0], prev = hours[0];
            foreach (int h in hours.Skip(1).Append(int.MaxValue))
            {
                if (h == prev + 1) { prev = h; continue; }
                ranges.Add(start == prev ? GridEditorViewModel.HourLabel(start) : $"{GridEditorViewModel.HourLabel(start)}–{GridEditorViewModel.HourLabel(prev)}");
                start = prev = h;
            }
            parts.Add($"{GridEditorViewModel.DayName(day.First().DayOfWeek).ToLowerInvariant()} {string.Join(", ", ranges)}");
        }
        return parts.Count <= 3 ? string.Join(" · ", parts) : string.Join(" · ", parts.Take(3)) + $" · et {parts.Count - 3} autre{(parts.Count - 3 > 1 ? "s" : "")} jour{(parts.Count - 3 > 1 ? "s" : "")}";
    }

    /// <summary>Clic sur un point de la verification : ses cases deviennent la selection (pour les corriger d'un geste).</summary>
    [RelayCommand]
    private void SelectIssue(GridIssue? issue)
    {
        if (issue is null || issue.Cells.Count == 0) return;
        Grid.SelectOnlyCommand.Execute(issue.Cells[0]);
        foreach (var c in issue.Cells.Skip(1)) Grid.ToggleCellCommand.Execute(c);
    }
}
