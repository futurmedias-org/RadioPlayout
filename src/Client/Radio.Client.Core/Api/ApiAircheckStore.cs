using System.Globalization;
using Radio.Contracts;

namespace Radio.Client.Core.Api;

/// <summary>Piges via l'API du serveur : liste, telechargement en flux (sans delai global, reprise par plage HTTP), retention et qualite.</summary>
public sealed class ApiAircheckStore : IAircheckStore
{
    private readonly ApiClient _api;
    private readonly string _code;

    public ApiAircheckStore(ApiClient api, string stationCode) { _api = api; _code = stationCode; }

    private string Base => $"/api/stations/{_code}/airchecks";

    private static string Iso(DateOnly d) => d.ToString("yyyy-MM-dd", CultureInfo.InvariantCulture);

    public async Task<IReadOnlyList<AircheckDayDto>> ListAsync(DateOnly from, DateOnly to, CancellationToken ct = default)
        => await _api.GetAsync<List<AircheckDayDto>>($"{Base}?from={Iso(from)}&to={Iso(to)}", ct);

    public Task DownloadAsync(DateOnly date, int hour, string targetPath, IProgress<double>? progress = null, CancellationToken ct = default)
        => _api.DownloadFileAsync($"{Base}/{Iso(date)}/{hour}", targetPath, progress, ct);

    /// <summary>?ecoute=true : le serveur juge piges.ecouter et note une ecoute ; un serveur de moins de 1.21 l'ignore.</summary>
    public Task FetchForListeningAsync(DateOnly date, int hour, string targetPath, IProgress<double>? progress = null, CancellationToken ct = default)
        => _api.DownloadFileAsync($"{Base}/{Iso(date)}/{hour}?ecoute=true", targetPath, progress, ct);

    public Task<AircheckSettingsDto> GetSettingsAsync(CancellationToken ct = default) => _api.GetAsync<AircheckSettingsDto>($"{Base}/settings", ct);

    public Task<AircheckSettingsDto> SaveSettingsAsync(int retentionDays, int? bitrateKbps = null, CancellationToken ct = default)
        => _api.PutAsync<AircheckSettingsDto>($"{Base}/settings", new AircheckSettingsUpdateDto(retentionDays, bitrateKbps), ct);
}
