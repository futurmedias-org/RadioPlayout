using Radio.Contracts;
using Radio.Server.Core.Airchecks;

namespace Radio.Server.Api.Hosting;

/// <summary>
/// Relie chaque station de ce processus au stockage S3 des piges (ADR-0057), a cote d'elle : rien dans <see cref="StationHost"/>, rien dans le logger. Une station sans logger (--no-logger) garde ses piges lisibles,
/// mais n'envoie ni n'efface rien. Seul « radio-server run » cree cet observateur : les commandes ponctuelles et le flux de secours n'en ont pas.
/// </summary>
public sealed class AircheckArchiveObserver : IStationRuntimeObserver
{
    private readonly AircheckArchiveService _archive;

    public AircheckArchiveObserver(AircheckArchiveService archive) => _archive = archive;

    public Task OnStartedAsync(StationRuntime runtime)
    {
        if (runtime.Airchecks is { } catalog)
        {
            var logger = runtime.AudioLogger;
            string code = runtime.StationCode;
            _archive.Attach(new ArchiveStation(code, catalog, logger is null ? null : () => logger.RetentionDays,
                message => runtime.Service.RaiseIncident(new IncidentDto(DateTime.UtcNow, "logger", message, null, "server"))));
            catalog.RemoteHours = () => _archive.VisibleHours(code);
        }
        return Task.CompletedTask;
    }

    public Task OnStoppingAsync(StationRuntime runtime)
    {
        _archive.Detach(runtime.StationCode);
        if (runtime.Airchecks is { } catalog) catalog.RemoteHours = null;
        return Task.CompletedTask;
    }
}
