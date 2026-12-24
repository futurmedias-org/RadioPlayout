using System.Globalization;
using Avalonia;
using Avalonia.Data;
using Avalonia.Data.Converters;
using Avalonia.Controls;
using Avalonia.Media;
using Radio.Contracts;

namespace Radio.Client.Desktop.Views.Programming;

/// <summary>Convertisseurs de la Programmation : etats ecrits vers tons de puce, dates et nombres des champs. Statiques, sans reflexion.</summary>
public static class ProgrammingConverters
{
    private static IBrush Token(string key) => Application.Current?.TryFindResource(key, out var r) == true && r is IBrush b ? b : Brushes.Gray;

    /// <summary>Etat d'une heure du LOG (-1 non generee, 0 planifiee, 1 chargee, 2 integree) → ton de puce (l'etat est ecrit dessus).</summary>
    public static readonly IValueConverter HourStateTone = new FuncValueConverter<int, string>(s => s switch
    {
        0 => "cue",
        1 => "ready",
        2 => "info",
        _ => "neutral",
    });

    /// <summary>Gravite d'un conflit → ton de puce (« À CORRIGER », « À VÉRIFIER », « INFO » ecrits dessus).</summary>
    public static readonly IValueConverter SeverityTone = new FuncValueConverter<ConflictSeverity, string>(s => s switch
    {
        ConflictSeverity.Error => "error",
        ConflictSeverity.Warning => "warning",
        _ => "info",
    });

    /// <summary>Gravite d'un conflit → pinceau du filet (jamais seul : la gravite est ecrite).</summary>
    public static readonly IValueConverter SeverityBrush = new FuncValueConverter<ConflictSeverity, IBrush>(s => Token(s switch
    {
        ConflictSeverity.Error => "Brush.Error",
        ConflictSeverity.Warning => "Brush.Warning",
        _ => "Brush.Info",
    }));

    /// <summary>Texte d'une case de grille : clair sur une horloge sombre, sombre sur une horloge claire (contraste WCAG du ViewModel).</summary>
    public static readonly IValueConverter CellText = new FuncValueConverter<bool, IBrush>(light => light ? Brushes.White : Token("Brush.Text.Inverse"));

    /// <summary>Couleur « #RRGGBB » d'une horloge → aplat de case ; case vide : couche relevee.</summary>
    public static readonly IValueConverter ClockFill = new FuncValueConverter<string?, IBrush>(hex =>
        hex is not null && Color.TryParse(hex, out var c) ? new SolidColorBrush(c) : Token("Brush.Layer2"));

    /// <summary>Etat du compteur de temps d'une horloge (« À L'HEURE », « MANQUE », « DÉBORDE », « SANS CIBLE ») → ton de puce (l'etat est ecrit dessus).</summary>
    public static readonly IValueConverter BalanceTone = new FuncValueConverter<string?, string>(s => s switch
    {
        "DÉBORDE" => "error",
        "MANQUE" => "warning",
        "À L'HEURE" => "ready",
        _ => "neutral",
    });

    /// <summary>Ecart d'un creneau a son repere : debordement qui coupe → ton panne, trou ou attente → ton attention.</summary>
    public static readonly IValueConverter GapTone = new FuncValueConverter<bool, string>(overrun => overrun ? "error" : "warning");

    /// <summary>Champ date (CalendarDatePicker) ↔ DateOnly du ViewModel.</summary>
    public static readonly IValueConverter Date = new DateOnlyConverter();

    /// <summary>Champ nombre (NumericUpDown, decimal) ↔ int du ViewModel.</summary>
    public static readonly IValueConverter Integer = new IntDecimalConverter();

    /// <summary>Horizon du dialogue Générer : vrai quand la periode fait ce nombre de jours (le choix enfonce).</summary>
    public static readonly IValueConverter IsHorizon = new FuncValueConverter<int, object?, bool>((days, p) => p is string s && int.TryParse(s, NumberStyles.Integer, CultureInfo.InvariantCulture, out int n) && n == days);

    private sealed class DateOnlyConverter : IValueConverter
    {
        public object? Convert(object? value, Type targetType, object? parameter, CultureInfo culture)
            => value is DateOnly d ? d.ToDateTime(TimeOnly.MinValue) : null;

        public object? ConvertBack(object? value, Type targetType, object? parameter, CultureInfo culture)
            => value is DateTime dt ? DateOnly.FromDateTime(dt) : BindingOperations.DoNothing;
    }

    private sealed class IntDecimalConverter : IValueConverter
    {
        public object? Convert(object? value, Type targetType, object? parameter, CultureInfo culture)
            => value is int i ? (decimal)i : null;

        public object? ConvertBack(object? value, Type targetType, object? parameter, CultureInfo culture)
            => value is decimal d ? (int)Math.Round(d) : BindingOperations.DoNothing;
    }
}
