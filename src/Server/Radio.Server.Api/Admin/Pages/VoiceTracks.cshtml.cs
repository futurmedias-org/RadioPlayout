using System.Globalization;
using Microsoft.AspNetCore.Mvc;
using Radio.Contracts;
using Radio.Server.Core.Scheduling;
using Radio.Server.Core.VoiceTracking;

namespace Radio.Server.Api.Admin.Pages;

/// <summary>
/// Voice tracks (complement ADR-0014 du 2026-11-02), sous la programmation, lecture seule pour tout compte connecte : les 7 prochains jours de
/// la station (heure de la station), voix a enregistrer par jour et par heure, liste des emplacements vides avec ce qui les entoure (precedent
/// → suivant). L'enregistrement se fait au poste, qui a un micro ; la page dit seulement ce qu'il reste a faire. Meme lecture que
/// <c>GET S/log/voicetracks</c> (<see cref="VoiceTrackScheduleService"/>).
/// </summary>
[Need(Perm.VoixVoir)]
public sealed class VoiceTracksModel : StationPageModel
{
    public const int Days = 7;
    private static readonly CultureInfo Fr = CultureInfo.GetCultureInfo("fr-FR");

    public override string Title => "Voice tracks";
    public override string Nav => "voicetracks";

    public VoiceTrackScheduleDto? Schedule { get; private set; }

    /// <summary>Emplacements encore vides, dans l'ordre d'antenne, avec leur journee.</summary>
    public List<VoiceTrackScheduleItemDto> Pending { get; } = new();

    public async Task<IActionResult> OnGetAsync()
    {
        if (await LoadStationAsync() is { } err) return err;
        if (Station is not { } st) return Page();
        var tz = GridResolver.FindTimeZone(st.TimeZone);
        var today = DateOnly.FromDateTime(TimeZoneInfo.ConvertTimeFromUtc(DateTime.UtcNow, tz));
        Schedule = await new VoiceTrackScheduleService(Api.Db).GetAsync(st.Id, today, today.AddDays(Days - 1), ct: HttpContext.RequestAborted);
        Pending.AddRange(Schedule.Days.SelectMany(d => d.Hours).SelectMany(h => h.Items).Where(i => i.State == VoiceTrackScheduleState.ToRecord));
        return Page();
    }

    /// <summary>« mardi 01/12 ».</summary>
    public static string DayLabel(DateOnly d) => d.ToString("dddd dd/MM", Fr);

    /// <summary>Heure de la station (« 07:12:30 »).</summary>
    public string At(DateTime utc) => Ui.InZone(utc, Station?.TimeZone ?? "UTC")[6..];

    /// <summary>Journee de la station d'un instant (« mardi 01/12 »).</summary>
    public string DayOf(DateTime utc)
        => DayLabel(DateOnly.FromDateTime(TimeZoneInfo.ConvertTimeFromUtc(DateTime.SpecifyKind(utc, DateTimeKind.Utc), GridResolver.FindTimeZone(Station?.TimeZone))));

    /// <summary>« 2 min 05 s », « 20 s ».</summary>
    public static string Seconds(int ms)
    {
        int s = (int)Math.Round(Math.Max(0, ms) / 1000.0, MidpointRounding.AwayFromZero);
        return s >= 60 ? $"{s / 60} min {s % 60:00} s" : $"{s} s";
    }

    /// <summary>Ligne voisine : « Artiste – Titre », ou le titre seul ; « — » sans voisin.</summary>
    public static string Name(VoiceTrackContextDto? c) => c is null ? "—" : string.IsNullOrWhiteSpace(c.Artist) ? c.Title : $"{c.Artist} – {c.Title}";
}
