using Radio.Contracts;

namespace Radio.Client.Presentation.ViewModels;

/// <summary>
/// Un conflit tel qu'on le montre a l'operateur (fenetre Programmation et dialogue Générer) : gravite en mots (À CORRIGER /
/// À VÉRIFIER / INFO), libelle court du catalogue, phrase du serveur (heure locale), conseil (celui du serveur, sinon celui du
/// catalogue), detail technique et nature brute pour l'infobulle. Immuable, sans framework d'interface.
/// </summary>
public abstract class ConflictRowViewModel
{
    protected ConflictRowViewModel(ScheduleConflictDto dto)
    {
        Dto = dto;
        SeverityLabel = ScheduleConflictText.SeverityLabel(dto.Severity);
        Label = ScheduleConflictText.Label(dto.Kind, dto.Severity);
        PositionText = dto.Position is { } p ? $"#{p + 1}" : "";
        Advice = string.IsNullOrWhiteSpace(dto.Advice) ? ScheduleConflictText.DefaultAdvice(dto.Kind, dto.Severity) : dto.Advice.Trim();
        Detail = dto.Detail?.Trim() ?? "";
        KindName = dto.Kind.ToString();
        ToolTipText = Detail.Length > 0 ? Detail : null;
    }

    public ScheduleConflictDto Dto { get; }
    /// <summary>« À CORRIGER », « À VÉRIFIER », « INFO ».</summary>
    public string SeverityLabel { get; }
    /// <summary>Libelle court qui nomme le probleme : « Rotation assouplie », « Trou avant un repère »…</summary>
    public string Label { get; protected init; }
    /// <summary>« #12 » : position dans l'heure (clic = aller a la ligne), vide quand le conflit porte sur l'heure entiere.</summary>
    public string PositionText { get; }
    /// <summary>La phrase : ce qui s'est passe, en heure locale de la station.</summary>
    public string Message => Dto.Message;
    /// <summary>Quoi faire.</summary>
    public string Advice { get; }
    public bool HasAdvice => Advice.Length > 0;
    /// <summary>Chiffres techniques (fenetres, penalites, paliers, ecarts) : infobulle seulement.</summary>
    public string Detail { get; }
    /// <summary>Nature brute du contrat, pour le support et les journaux (jamais a l'ecran : regle T1).</summary>
    public string KindName { get; }
    /// <summary>Infobulle de la ligne : le detail technique, null quand le serveur n'en donne pas (pas d'infobulle vide, jamais de valeur d'enumeration).</summary>
    public string? ToolTipText { get; }
    public bool IsError => Dto.Severity == ConflictSeverity.Error;
    public bool IsWarning => Dto.Severity == ConflictSeverity.Warning;
    public bool IsInfo => Dto.Severity == ConflictSeverity.Info;
    public int? Position => Dto.Position;
}

/// <summary>Une entree du vocabulaire des conflits, pour la fenetre d'aide « ? » : gravite en mots, libelle, explication, conseil.</summary>
public sealed partial class ConflictHelpRowViewModel : CommunityToolkit.Mvvm.ComponentModel.ObservableObject
{
    public ConflictHelpRowViewModel(ScheduleConflictHelp help)
    {
        Help = help;
        SeverityLabel = ScheduleConflictText.SeverityLabel(help.Severity);
    }

    public ScheduleConflictHelp Help { get; }
    public string SeverityLabel { get; }
    public string Label => Help.Label;
    public string Explanation => Help.Explanation;
    public string Advice => Help.Advice;
    /// <summary>Nature brute du contrat, pour le support (jamais a l'ecran).</summary>
    public string KindName => Help.Kind.ToString();
    public bool IsError => Help.Severity == ConflictSeverity.Error;
    public bool IsWarning => Help.Severity == ConflictSeverity.Warning;
    /// <summary>Entree du conflit sur lequel l'aide a ete ouverte (mise en evidence, amenee a l'ecran).</summary>
    [CommunityToolkit.Mvvm.ComponentModel.ObservableProperty] private bool _isFocused;

    /// <summary>Tout le catalogue, dans l'ordre de l'aide.</summary>
    public static IReadOnlyList<ConflictHelpRowViewModel> All() => ScheduleConflictText.Catalogue.Select(h => new ConflictHelpRowViewModel(h)).ToList();

    /// <summary>L'entree d'un conflit (sa nature et sa gravite ; a defaut la premiere entree de la nature), null si la nature n'est pas donnee.</summary>
    public static ConflictHelpRowViewModel? Find(IReadOnlyList<ConflictHelpRowViewModel> rows, ScheduleConflictKind? kind, ConflictSeverity? severity)
    {
        if (kind is not { } k) return null;
        var entry = ScheduleConflictText.Entry(k, severity ?? ScheduleConflictText.RepresentativeSeverity(k));
        return rows.FirstOrDefault(r => ReferenceEquals(r.Help, entry)) ?? rows.FirstOrDefault(r => r.Help.Kind == k);
    }
}
