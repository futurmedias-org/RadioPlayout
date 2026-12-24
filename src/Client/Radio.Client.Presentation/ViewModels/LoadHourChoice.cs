using CommunityToolkit.Mvvm.Input;
using Radio.Contracts;

namespace Radio.Client.Presentation.ViewModels;

/// <summary>
/// Une heure proposee par « Charger une heure » dans la barre de la playlist (contrat 1.16, complement ADR-0011 du 2026-11-04) : l'heure
/// de la station (« 22h »), ce qu'elle contient, et comment elle se charge (calee sur l'heure pour l'heure en cours, sinon en entier).
/// </summary>
public sealed record LoadHourSpec(DateTime HourStartUtc, string Hour, string Label, string Detail, bool AtCurrentTime, bool IsAvailable, bool IsCurrent);

/// <summary>Ligne du menu « Charger une heure » : son libelle et la commande qui l'envoie au serveur.</summary>
public sealed class LoadHourChoice
{
    public LoadHourChoice(LoadHourSpec spec, IRelayCommand load)
    {
        Spec = spec;
        Load = load;
    }

    public LoadHourSpec Spec { get; }
    public IRelayCommand Load { get; }
    public string Header => Spec.Detail.Length == 0 ? Spec.Label : $"{Spec.Label} — {Spec.Detail}";
    public bool IsCurrent => Spec.IsCurrent;
}

/// <summary>Construction des heures proposees, sans horloge ni reseau (testable).</summary>
public static class LoadHourChoices
{
    /// <summary>Fenetre lue au serveur : le jour de la station (00h a 24h), et l'heure suivante quand elle tombe le lendemain.</summary>
    public static (DateTime FromUtc, DateTime ToUtc) Window(DateTime nowUtc, TimeZoneInfo tz)
    {
        var local = TimeZoneInfo.ConvertTimeFromUtc(DateTime.SpecifyKind(nowUtc, DateTimeKind.Utc), tz);
        var from = TimeZoneInfo.ConvertTimeToUtc(DateTime.SpecifyKind(local.Date, DateTimeKind.Unspecified), tz);
        var to = TimeZoneInfo.ConvertTimeToUtc(DateTime.SpecifyKind(local.Date.AddDays(1), DateTimeKind.Unspecified), tz);
        var next = FloorHour(nowUtc).AddHours(2);
        return (from, next > to ? next : to);
    }

    /// <summary>
    /// Heures de la fenetre dans l'ordre, l'heure en cours deux fois : calee sur l'heure (reprise a la ligne prevue quand l'antenne se libere),
    /// puis en entier ; elle remplace ce qui reste a venir, une autre heure part en suivant.
    /// Une heure non generee est proposee grisee ; une heure vide reste proposee (le serveur la regenere d'apres la grille, ou dit pourquoi).
    /// </summary>
    public static IReadOnlyList<LoadHourSpec> Build(IReadOnlyList<LogHourDto> hours, DateTime nowUtc, TimeZoneInfo tz)
    {
        var (from, to) = Window(nowUtc, tz);
        var current = FloorHour(nowUtc);
        var byHour = hours.Where(h => h.LogListId == LogListDto.MainId).GroupBy(h => h.HourStartUtc).ToDictionary(g => g.Key, g => g.First());
        var list = new List<LoadHourSpec>();
        for (var h = from; h < to; h = h.AddHours(1))
        {
            string hour = $"{TimeZoneInfo.ConvertTimeFromUtc(h, tz):HH}h";
            byHour.TryGetValue(h, out var log);
            string detail = Describe(log);
            bool available = log is not null;
            if (h == current)
            {
                list.Add(new LoadHourSpec(h, hour, $"{hour} · calée sur l'heure, remplace ce qui est à venir", detail, true, available, true));
                list.Add(new LoadHourSpec(h, hour, $"{hour} · en entier, remplace ce qui est à venir", detail, false, available, true));
            }
            else list.Add(new LoadHourSpec(h, hour, hour, detail, false, available, false));
        }
        return list;
    }

    private static string Describe(LogHourDto? log)
    {
        if (log is null) return "non générée";
        string state = log.State == 0 ? "à charger" : "déjà chargée";
        string content = log.Entries.Count == 0 ? "vide" : $"{log.Entries.Count} élément(s)";
        return $"{log.ClockName ?? "sans horloge"} · {content} · {state}";
    }

    private static DateTime FloorHour(DateTime utc) => new(utc.Year, utc.Month, utc.Day, utc.Hour, 0, 0, DateTimeKind.Utc);
}
