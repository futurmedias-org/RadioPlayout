using System.Net;
using FluentAssertions;
using Microsoft.EntityFrameworkCore;
using Radio.Client.Core.Api;
using Radio.Contracts;
using Radio.Server.Api;
using Radio.Server.Api.Hosting;
using Radio.Server.Data;
using Xunit;

namespace Radio.Server.Tests.Hosting;

/// <summary>
/// Mode une station (« run CODE », RADIO_STATION) inchange par l'ADR-0049 : une seule station a l'antenne, montee comme le fait « run »
/// (<see cref="StationHost"/> + <see cref="SingleStationHosting"/>) ; les autres stations repondent 404 « station_not_hosted » ; l'activation
/// en base ne coupe pas l'antenne tenue ; ni nouvel essai ni suppression de la station tenue ; pas de dossier de mediatheque ajoute.
/// </summary>
public sealed class SingleStationModeTests : IAsyncLifetime
{
    private readonly TestDatabase _database = new();
    private HostingTestBed _bed = null!;
    private StationHost? _host;
    private ApiServer? _api;

    public async Task InitializeAsync()
    {
        _bed = new HostingTestBed(_database);
        if (!_bed.Available) return;
        await _bed.SeedAsync("RADIO", "AUTRE");
        Station row;
        using (var db = _database.Db()) row = await db.Stations.AsNoTracking().SingleAsync(s => s.Code == "RADIO");
        _host = await StationHost.StartAsync(row, _bed.Options(multi: false), _database.Db);
        _api = await ApiServer.StartAsync(new ApiOptions("127.0.0.1", 0, "secret-de-test-suffisamment-long"),
            new ApiContext
            {
                Db = _database.Db,
                Hosting = new SingleStationHosting(_host.Runtime),
                VoiceTrackRoot = Path.Combine(_bed.Root, "vt"),
                ServerVersion = "test",
                MediaRoot = _bed.MediaRoot,
                Icecast = _bed.Options().Icecast
            });
    }

    public async Task DisposeAsync()
    {
        if (_api is not null) await _api.DisposeAsync();
        if (_host is not null) await _host.DisposeAsync();
        await _bed.DisposeAsync();
        _database.Dispose();
    }

    [SkippableFact]
    public async Task One_station_on_air_the_others_answer_station_not_hosted()
    {
        Skip.If(_api is null, "ffmpeg introuvable");
        using var admin = new ApiClient(_api!.BaseAddress);
        await admin.LoginAsync("admin", "motdepasse1", "test");
        (await admin.GetAsync<StationStateDto>("/api/stations/RADIO/state")).StationCode.Should().Be("RADIO");
        var act = () => admin.GetAsync<StationStateDto>("/api/stations/AUTRE/state");
        var error = (await act.Should().ThrowAsync<ApiException>()).Which;
        error.Status.Should().Be(HttpStatusCode.NotFound);
        error.Error!.Error.Should().Be("station non tenue par ce serveur");
        error.Error.Detail.Should().Be("ce processus tient RADIO, pas AUTRE", "meme texte qu'avant le contrat 1.15");
        error.Error.Code.Should().Be(ApiErrorCodes.StationNotHosted);

        var health = await admin.HealthAsync();
        health.Station.Should().Be("RADIO");
        health.AirState.Should().NotBeNull();
        health.HostingMode.Should().Be("single");
        health.HostedStations.Should().Equal("RADIO");

        var stations = await admin.GetAsync<List<StationSummaryDto>>("/api/stations");
        stations.Single(s => s.Code == "RADIO").Should().Match<StationSummaryDto>(s => s.Hosted == true && s.State == StationHostingStates.OnAir);
        var autre = stations.Single(s => s.Code == "AUTRE");
        autre.Hosted.Should().BeFalse();
        autre.State.Should().Be(StationHostingStates.Stopped);
        autre.StateReason.Should().Contain("mode une station");
        stations.Single(s => s.Code == "RADIO").StreamUrl.Should().Be("https://flux.example.org/radio", "sortie « web » creee aussi en mode une station quand l'Icecast maison est connu");

        // L'activation en base ne coupe pas l'antenne tenue ; pas de nouvel essai ni de suppression de la station tenue.
        await admin.PutAsync<StationHostingDto>("/api/stations/RADIO", new StationUpdateRequest(IsEnabled: false));
        (await admin.GetAsync<StationStateDto>("/api/stations/RADIO/state")).StationCode.Should().Be("RADIO");
        var retry = () => admin.PostAsync<StationHostingDto>("/api/stations/AUTRE/retry", null);
        (await retry.Should().ThrowAsync<ApiException>()).Which.Status.Should().Be(HttpStatusCode.Conflict);
        var delete = () => admin.DeleteAsync<bool>("/api/stations/RADIO?confirm=RADIO");
        (await delete.Should().ThrowAsync<ApiException>()).Which.Error!.Detail.Should().Contain("arrêtez ce serveur");
        // Une station creee en mode une station reste en base, sans demarrer ici.
        var created = await admin.PostAsync<StationHostingDto>("/api/stations", new StationCreateRequest("NOUVELLE"));
        created.State.Should().Be(StationHostingStates.Stopped);

        // Pas de dossier de mediatheque ajoute en mode une station : les chemins ne changent pas.
        using var db = _database.Db();
        (await db.ScanRoots.AnyAsync()).Should().BeFalse();
        Directory.Exists(Path.Combine(_bed.MediaRoot, "RADIO")).Should().BeFalse();
        _api.Hub.Should().NotBeNull("un seul WebSocket : celui de la station tenue");
    }
}
