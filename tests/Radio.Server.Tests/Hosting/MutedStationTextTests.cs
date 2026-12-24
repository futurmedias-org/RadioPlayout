using System.Net;
using FluentAssertions;
using Radio.Contracts;
using Radio.Server.Core.Health;
using Radio.Server.Tests.Api;
using Xunit;

namespace Radio.Server.Tests.Hosting;

/// <summary>
/// Une station muette : son niveau vaut moins l'infini. Le controle Silence affichait « -Infinity dBFS », et GET S/silence levait une erreur (l'infini n'existe pas en JSON). Ni texte, ni API,
/// ni /metrics ne le montrent.
/// </summary>
public sealed class MutedStationTextTests : IAsyncLifetime
{
    private readonly TestDatabase _database = new();
    private HostingTestBed _bed = null!;

    [Theory]
    [InlineData(double.NegativeInfinity, "aucun son en ce moment")]
    [InlineData(double.NaN, "aucun son en ce moment")]
    [InlineData(-130.0, "aucun son en ce moment")]
    [InlineData(-12.4, "-12 dBFS")]
    [InlineData(-0.2, "0 dBFS")]
    [InlineData(0.0, "0 dBFS")]
    public void A_level_is_written_for_a_human(double level, string expected) => AudioLevelText.Describe(level).Should().Be(expected);

    public async Task InitializeAsync()
    {
        _bed = new HostingTestBed(_database) { MetricsPort = MetricsPortTests.FreePort() };
        if (!_bed.Available) return;
        await _bed.SeedAsync("MUETTE");
        await _bed.StartAsync();
    }

    public async Task DisposeAsync()
    {
        await _bed.DisposeAsync();
        _database.Dispose();
    }

    [SkippableFact]
    public async Task A_muted_station_shows_no_infinity_in_health_api_or_metrics()
    {
        Skip.IfNot(_bed.Available, "ffmpeg introuvable");
        await HostingTestBed.EventuallyAsync(() => _bed.Manager!.Get("MUETTE")?.Silence is { } s && double.IsNegativeInfinity(s.LevelDbfs), "la station muette mesure l'infini", 15);
        var runtime = _bed.Manager!.Get("MUETTE")!;

        runtime.Health!.Evaluate().Checks.Single(c => c.Name == "silence").Message.Should().NotContain("Infinity").And.NotContain("∞").And.NotContain("NaN");

        using var admin = await _bed.LoginAsync();
        var silence = await admin.GetAsync<SilenceStateDto>("/api/stations/MUETTE/silence");
        double.IsFinite(silence.LevelDbfs).Should().BeTrue();
        silence.LevelDbfs.Should().Be(LevelsDto.Floor, "la meme convention que les niveaux du WebSocket");

        using var http = new HttpClient();
        var metrics = await http.GetAsync($"http://127.0.0.1:{_bed.MetricsPort}/metrics");
        metrics.StatusCode.Should().Be(HttpStatusCode.OK);
        string text = await metrics.Content.ReadAsStringAsync();
        text.Should().NotContain("Infinity").And.NotContain("NaN").And.NotContain("Inf\n");
        PrometheusText.Parse(text).Value("radio_station_air_peak_dbfs", ("station", "MUETTE"), ("channel", "left")).Should().Be(LevelsDto.Floor);
    }
}
