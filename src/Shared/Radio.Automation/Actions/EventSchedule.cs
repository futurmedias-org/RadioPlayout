using System.Globalization;
using Radio.Contracts;

namespace Radio.Automation.Actions;

/// <summary>
/// Planification d'un evenement en heure locale de la station : une fois, tous les jours ou certains jours,
/// aux heures du masque (0 = toutes) et aux minutes de la liste, a la seconde donnee. Le calcul de la prochaine
/// occurrence se fait en UTC : une heure locale inexistante (passage a l'heure d'ete) est sautee, une heure
/// ambigue (retour a l'heure d'hiver) n'a lieu qu'une fois, a sa premiere occurrence.
/// </summary>
public sealed record EventSchedule(
    ScheduleKind Kind,
    DateTime? OnceLocal = null,
    int DaysMask = 0,
    int HoursMask = 0,
    string Minutes = "0",
    int Second = 0,
    DateOnly? FromDate = null,
    DateOnly? ToDate = null,
    int LeadSeconds = 0)
{
    public static EventSchedule Once(DateTime local, int leadSeconds = 0) => new(ScheduleKind.Once, local, LeadSeconds: leadSeconds);
    public static EventSchedule DailyAt(int hour, int minute, int second = 0, int leadSeconds = 0) => new(ScheduleKind.Daily, HoursMask: 1 << hour, Minutes: minute.ToString(CultureInfo.InvariantCulture), Second: second, LeadSeconds: leadSeconds);
    public static EventSchedule Hourly(string minutes, int second = 0, int leadSeconds = 0) => new(ScheduleKind.Daily, HoursMask: 0, Minutes: minutes, Second: second, LeadSeconds: leadSeconds);

    public int[] MinuteList()
    {
        var list = new SortedSet<int>();
        foreach (var part in (Minutes ?? "0").Split(new[] { ',', ';', ' ' }, StringSplitOptions.RemoveEmptyEntries))
        {
            if (!int.TryParse(part, NumberStyles.Integer, CultureInfo.InvariantCulture, out int m) || m is < 0 or > 59) throw new FormatException($"Minute invalide : {part}");
            list.Add(m);
        }
        if (list.Count == 0) list.Add(0);
        return list.ToArray();
    }

    public static int HoursMaskOf(params int[] hours) => hours.Aggregate(0, (m, h) => m | (1 << h));
    public static int DaysMaskOf(params DayOfWeek[] days) => days.Aggregate(0, (m, d) => m | (1 << (int)d));

    /// <summary>Masque d'heures depuis "6-9,12,18" ; "all" ou vide = toutes.</summary>
    public static int ParseHoursMask(string? text)
    {
        if (string.IsNullOrWhiteSpace(text) || text.Equals("all", StringComparison.OrdinalIgnoreCase)) return 0;
        int mask = 0;
        foreach (var part in text.Split(',', StringSplitOptions.RemoveEmptyEntries | StringSplitOptions.TrimEntries))
        {
            var range = part.Split('-');
            int a = int.Parse(range[0], CultureInfo.InvariantCulture), b = range.Length > 1 ? int.Parse(range[1], CultureInfo.InvariantCulture) : a;
            if (a is < 0 or > 23 || b is < 0 or > 23 || b < a) throw new FormatException($"Plage d'heures invalide : {part}");
            for (int h = a; h <= b; h++) mask |= 1 << h;
        }
        return mask;
    }

    /// <summary>Masque de jours depuis "lun,mar,ven" / "mon,tue" / "1,2,5" ; "all" ou vide = tous.</summary>
    public static int ParseDaysMask(string? text)
    {
        if (string.IsNullOrWhiteSpace(text) || text.Equals("all", StringComparison.OrdinalIgnoreCase)) return 0x7F;
        int mask = 0;
        foreach (var part in text.Split(',', StringSplitOptions.RemoveEmptyEntries | StringSplitOptions.TrimEntries))
        {
            int d = part.ToLowerInvariant() switch
            {
                "0" or "dim" or "sun" => 0,
                "1" or "lun" or "mon" => 1,
                "2" or "mar" or "tue" => 2,
                "3" or "mer" or "wed" => 3,
                "4" or "jeu" or "thu" => 4,
                "5" or "ven" or "fri" => 5,
                "6" or "sam" or "sat" => 6,
                "we" or "weekend" => -1,
                "semaine" or "weekdays" => -2,
                _ => throw new FormatException($"Jour inconnu : {part}"),
            };
            mask |= d switch { -1 => 0b1000001, -2 => 0b0111110, _ => 1 << d };
        }
        return mask;
    }

    /// <summary>Prochaine heure nominale strictement apres afterUtc, ou null (evenement unique passe, plage terminee).</summary>
    public DateTime? NextNominalUtc(DateTime afterUtc, TimeZoneInfo tz)
    {
        afterUtc = DateTime.SpecifyKind(afterUtc, DateTimeKind.Utc);
        if (Kind == ScheduleKind.Once)
        {
            if (OnceLocal is not { } once) return null;
            var utc = ToUtc(DateTime.SpecifyKind(once, DateTimeKind.Unspecified), tz);
            return utc is { } u && u > afterUtc ? u : null;
        }
        var minutes = MinuteList();
        int days = Kind == ScheduleKind.Weekly ? (DaysMask == 0 ? 0x7F : DaysMask) : 0x7F;
        var localAfter = TimeZoneInfo.ConvertTimeFromUtc(afterUtc, tz);
        var day = DateOnly.FromDateTime(localAfter);
        if (FromDate is { } from && day < from) { day = from; localAfter = DateTime.MinValue; }
        // Au plus 8 jours de recherche (une semaine + le jour courant) : au-dela, aucun jour du masque n'existe.
        for (int d = 0; d < 8 && (ToDate is not { } to || day <= to); d++, day = day.AddDays(1))
        {
            if ((days & (1 << (int)day.DayOfWeek)) == 0) continue;
            for (int h = 0; h < 24; h++)
            {
                if (HoursMask != 0 && (HoursMask & (1 << h)) == 0) continue;
                foreach (int m in minutes)
                {
                    var local = new DateTime(day.Year, day.Month, day.Day, h, m, Math.Clamp(Second, 0, 59), DateTimeKind.Unspecified);
                    var utc = ToUtc(local, tz);
                    if (utc is { } u && u > afterUtc) return u;
                }
            }
        }
        return null;
    }

    /// <summary>Instant de depart des actions : heure nominale moins l'avance.</summary>
    public DateTime FireTimeUtc(DateTime nominalUtc) => nominalUtc.AddSeconds(-Math.Max(0, LeadSeconds));

    private static DateTime? ToUtc(DateTime local, TimeZoneInfo tz)
    {
        if (tz.IsInvalidTime(local)) return null;
        if (tz.IsAmbiguousTime(local)) return DateTime.SpecifyKind(local - tz.GetAmbiguousTimeOffsets(local).Max(), DateTimeKind.Utc);
        return TimeZoneInfo.ConvertTimeToUtc(local, tz);
    }

    public EventScheduleDto ToDto() => new(Kind, OnceLocal, DaysMask, HoursMask, Minutes, Second, FromDate, ToDate, LeadSeconds);
    public static EventSchedule From(EventScheduleDto d) => new(d.Kind, d.OnceLocal, d.DaysMask, d.HoursMask, d.Minutes, d.Second, d.FromDate, d.ToDate, d.LeadSeconds);

    public string Describe()
    {
        string when = Kind switch
        {
            ScheduleKind.Once => $"une fois le {OnceLocal:dd/MM/yyyy HH:mm:ss}",
            ScheduleKind.Weekly => "les " + string.Join(", ", Enumerable.Range(0, 7).Where(d => (DaysMask & (1 << d)) != 0).Select(d => CultureInfo.GetCultureInfo("fr-FR").DateTimeFormat.GetAbbreviatedDayName((DayOfWeek)d))),
            _ => "tous les jours",
        };
        if (Kind == ScheduleKind.Once) return when + (LeadSeconds > 0 ? $" (avance {LeadSeconds} s)" : "");
        string hours = HoursMask == 0 ? "chaque heure" : "à " + string.Join(", ", Enumerable.Range(0, 24).Where(h => (HoursMask & (1 << h)) != 0).Select(h => h + "h"));
        string mins = "minute(s) " + string.Join(",", MinuteList().Select(m => m.ToString("00", CultureInfo.InvariantCulture))) + (Second > 0 ? $" +{Second} s" : "");
        string range = (FromDate, ToDate) switch { (null, null) => "", ({ } f, null) => $" à partir du {f:dd/MM/yyyy}", (null, { } t) => $" jusqu'au {t:dd/MM/yyyy}", ({ } f, { } t) => $" du {f:dd/MM/yyyy} au {t:dd/MM/yyyy}" };
        return $"{when}, {hours}, {mins}{range}{(LeadSeconds > 0 ? $" (avance {LeadSeconds} s)" : "")}";
    }
}

/// <summary>Evenement horodate : planification + actions.</summary>
public sealed class ScheduledEvent
{
    public long Id { get; init; }
    public string Name { get; init; } = "";
    public bool IsEnabled { get; init; } = true;
    public EventSchedule Schedule { get; init; } = EventSchedule.DailyAt(0, 0);
    public ActionList Actions { get; init; } = ActionList.Empty;

    public override string ToString() => $"{Name} ({Schedule.Describe()}) : {Actions.Actions.Count} action(s)";
}

/// <summary>Liaison declencheur -> actions. Key : voir <see cref="TriggerKind"/> ; "*" = toutes les cles.</summary>
public sealed class TriggerBinding
{
    public long Id { get; init; }
    public TriggerKind Kind { get; init; }
    public string Key { get; init; } = "*";
    public string? Name { get; init; }
    public bool IsEnabled { get; init; } = true;
    public ActionList Actions { get; init; } = ActionList.Empty;

    /// <summary>Correspondance de cle : exacte (insensible a la casse) ou joker "*".</summary>
    public bool Matches(string key) => Key == "*" || string.Equals(Key, key, StringComparison.OrdinalIgnoreCase);

    public override string ToString() => $"{Kind}:{Key} -> {Actions.Actions.Count} action(s)";
}
