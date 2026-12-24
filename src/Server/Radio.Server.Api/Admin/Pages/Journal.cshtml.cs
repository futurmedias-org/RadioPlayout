using System.Globalization;
using Microsoft.AspNetCore.Mvc;
using Radio.Contracts;
using Radio.Server.Core.Administration;

namespace Radio.Server.Api.Admin.Pages;

/// <summary>
/// Journal d'audit (administrateur) : actions sensibles des postes, de l'API et de cette administration (connexions, comptes, sorties, Stereo
/// Tool, piges, stations, mediatheque…), plus recentes d'abord, filtrees par periode (jours locaux du serveur), compte, action, station et issue.
/// Lecture seule : la consultation elle-meme n'est pas auditee (elle ne change rien).
/// </summary>
[Need(Perm.ServeurJournal)]
public sealed class JournalModel : AdminPageModel
{
    public override string Title => "Journal d'audit";
    public override string Nav => "journal";

    [BindProperty(SupportsGet = true, Name = "du")] public DateOnly? From { get; set; }
    [BindProperty(SupportsGet = true, Name = "au")] public DateOnly? To { get; set; }
    [BindProperty(SupportsGet = true, Name = "compte")] public string? Account { get; set; }
    [BindProperty(SupportsGet = true, Name = "action")] public string? ActionFilter { get; set; }
    [BindProperty(SupportsGet = true, Name = "station")] public int? StationId { get; set; }
    [BindProperty(SupportsGet = true, Name = "issue")] public string? Outcome { get; set; }
    [BindProperty(SupportsGet = true, Name = "nombre")] public int Take { get; set; } = 200;

    public List<AuditEntryDto> Entries { get; private set; } = new();
    public List<string> Actions { get; private set; } = new();
    public List<StationInfo> AllStations { get; private set; } = new();
    public static readonly int[] TakeChoices = { 100, 200, 500, 1000 };

    public async Task OnGetAsync()
    {
        var today = DateOnly.FromDateTime(DateTime.Now);
        From ??= today.AddDays(-7);
        To ??= today;
        if (To < From) (From, To) = (To, From);
        Take = TakeChoices.Contains(Take) ? Take : 200;
        // Jours locaux du serveur, fin incluse.
        var fromUtc = From.Value.ToDateTime(TimeOnly.MinValue, DateTimeKind.Local).ToUniversalTime();
        var toUtc = To.Value.AddDays(1).ToDateTime(TimeOnly.MinValue, DateTimeKind.Local).ToUniversalTime();
        bool? success = Outcome switch { "ok" => true, "refus" => false, _ => null };
        Entries = await Audit.QueryAsync(fromUtc, toUtc, string.IsNullOrWhiteSpace(Account) ? null : Account.Trim(), string.IsNullOrWhiteSpace(ActionFilter) ? null : ActionFilter.Trim(),
            StationId, success, Take, HttpContext.RequestAborted);
        Actions = await Audit.ActionsAsync(HttpContext.RequestAborted);
        AllStations = await new StationAdminService(Api.Db).ListAsync(HttpContext.RequestAborted);
    }

    public string StationLabel(int? id) => id is { } i ? AllStations.FirstOrDefault(s => s.Id == i)?.Code ?? $"#{i}" : "—";

    public static string Day(DateOnly? d) => d?.ToString("yyyy-MM-dd", CultureInfo.InvariantCulture) ?? "";
}
