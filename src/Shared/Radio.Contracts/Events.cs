namespace Radio.Contracts;

/// <summary>Origine d'un declenchement d'actions.</summary>
public enum TriggerKind
{
    /// <summary>Evenement horodate (event scheduler).</summary>
    Time = 0,
    /// <summary>Bouton nomme d'une interface (studio, web).</summary>
    Button = 1,
    /// <summary>Raccourci clavier nomme.</summary>
    Hotkey = 2,
    /// <summary>Entree GPIO : cle "peripherique:broche:front" (front = up | down).</summary>
    Gpio = 3,
    /// <summary>Appel REST nomme.</summary>
    Rest = 4,
    /// <summary>Debut d'un element : cle "*" (tous), nom d'ItemKind, ou "id:&lt;MediaItemId&gt;".</summary>
    ItemStart = 5,
    /// <summary>Fin (ou coupure) d'un element : memes cles qu'ItemStart.</summary>
    ItemEnd = 6,
    /// <summary>Silence detecte a l'antenne (detection au jalon 10).</summary>
    Silence = 7,
    /// <summary>Demarrage de l'automation.</summary>
    Startup = 8,
    /// <summary>Changement de mode : cle Auto | Assist | Live | *.</summary>
    ModeChanged = 9,
}

public enum ScheduleKind
{
    /// <summary>Une seule fois, a une date et heure locales.</summary>
    Once = 0,
    /// <summary>Tous les jours (masque d'heures, liste de minutes).</summary>
    Daily = 1,
    /// <summary>Certains jours de la semaine (masque System.DayOfWeek).</summary>
    Weekly = 2,
}

/// <summary>Ou inserer dans la playlist.</summary>
public enum InsertPosition { Top = 0, Next = 1, End = 2 }

/// <summary>
/// Planification d'un evenement en heure locale de la station. HoursMask : bit h = heure h (0 = toutes les heures).
/// Minutes : liste "0" ou "0,20,40". LeadSeconds : les actions partent N secondes avant l'heure nominale
/// (les insertions a heure fixe gardent l'heure nominale).
/// </summary>
public sealed record EventScheduleDto(
    ScheduleKind Kind,
    DateTime? OnceLocal,
    int DaysMask,
    int HoursMask,
    string Minutes,
    int Second,
    DateOnly? FromDate,
    DateOnly? ToDate,
    int LeadSeconds);

/// <summary>Evenement horodate. ActionsXml : liste d'actions au format XML du produit.</summary>
public sealed record EventDto(long Id, int StationId, string Name, bool IsEnabled, EventScheduleDto Schedule, string ActionsXml, DateTime? LastFiredUtc, DateTime? NextUtc);

/// <summary>Liaison declencheur -> actions (bouton, raccourci, GPIO, REST, fin d'element, silence, demarrage, mode).</summary>
public sealed record TriggerBindingDto(long Id, int StationId, TriggerKind Kind, string Key, string? Name, bool IsEnabled, string ActionsXml);

/// <summary>Liste d'actions nommee, reutilisable par RunList.</summary>
public sealed record ActionListDto(long Id, int StationId, string Name, string Xml);

/// <summary>Resultat d'une execution : actions executees, erreurs (jamais levees vers l'antenne).</summary>
public sealed record ActionRunReportDto(TriggerKind Trigger, string Key, string? ListName, DateTime FiredUtc, int Executed, IReadOnlyList<string> Errors);
