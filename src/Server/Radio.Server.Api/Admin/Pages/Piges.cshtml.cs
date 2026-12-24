using Microsoft.AspNetCore.Mvc;
using Radio.Contracts;
using Radio.Server.Data;

namespace Radio.Server.Api.Admin.Pages;

/// <summary>
/// Piges (programmateur et plus) : reglages du logger d'antenne de la station tenue par ce serveur (format MP3, qualite, retention), occupation
/// du disque et etat de l'enregistrement. Memes regles que <c>PUT S/airchecks/settings</c> (<see cref="AdminOperations"/>) : appliques a la
/// prochaine heure ronde, persistes en base.
/// </summary>
[Need(Perm.PigesRegler)]
public sealed class PigesModel : StationPageModel
{
    public override string Title => "Piges";
    public override string Nav => "piges";

    public AircheckSettingsDto? Settings { get; private set; }
    public AudioLoggerStatusDto? Logger { get; private set; }
    /// <summary>Stockage S3 des piges de cette station, vu de ce processus (ADR-0057) ; ses reglages sont reserves a l'administrateur du serveur.</summary>
    public Radio.Server.Core.Airchecks.AircheckArchiveStatus? Archive { get; private set; }

    [BindProperty] public int RetentionDays { get; set; }
    [BindProperty] public int BitrateKbps { get; set; }

    private async Task<IActionResult?> LoadAsync()
    {
        if (await LoadStationAsync() is { } err) return err;
        if (HostedRuntime is { Airchecks: { } cat } r)
        {
            Settings = await AdminOperations.AircheckSettingsAsync(r, cat, new ServerSettingsStore(Api.Db));
            Logger = r.AudioLoggerStatus?.Invoke();
            Archive = Api.AircheckArchive?.StatusOf(r.StationCode);
        }
        return null;
    }

    public async Task<IActionResult> OnGetAsync() => await LoadAsync() ?? Page();

    public async Task<IActionResult> OnPostAsync()
    {
        if (await LoadAsync() is { } err) return err;
        if (HostedRuntime is not { Airchecks: { } cat } r) return Fail("Piges indisponibles pour cette station sur ce serveur.", Here);
        try
        {
            var (_, changes) = await AdminOperations.UpdateAircheckSettingsAsync(r, cat, new ServerSettingsStore(Api.Db), RetentionDays, BitrateKbps);
            await AuditAsync("airchecks.settings", Station!.Id, changes);
            return Done($"Réglages des piges enregistrés ({changes}) : ils s'appliquent à la prochaine heure ronde.", Here);
        }
        catch (OperationRefusedException ex)
        {
            await AuditAsync("airchecks.settings", Station!.Id, $"{ex.Title} : {ex.Message}", success: false);
            return Fail($"Réglage refusé ({ex.Title}) : {ex.Message}.", Here);
        }
    }
}
