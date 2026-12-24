using System.Diagnostics;
using FluentAssertions;
using Microsoft.EntityFrameworkCore;
using Radio.Contracts;
using Radio.Server.Api.Hosting;
using Radio.Server.Core;
using Radio.Server.Core.Encoders;
using Radio.Server.Data;
using Xunit;

namespace Radio.Server.Tests.Hosting;

/// <summary>
/// Ordre de demarrage d'une station avec Stereo Tool (ADR-0051, complement du 2026-11-05) : retard et niveau poses avant le premier bloc du routeur, antenne jamais
/// retenue, source connectee apres le retard. Bus muet ici (aucune playlist), binaire absent : l'attente va jusqu'a sa borne, calculee sur le retard deja pose.
/// </summary>
public sealed class OutputStartOrderTests : IAsyncLifetime
{
    private readonly TestDatabase _database = new();
    private HostingTestBed _bed = null!;

    public async Task InitializeAsync()
    {
        _bed = new HostingTestBed(_database);
        if (_bed.Available) await _bed.SeedAsync("RADIO");
    }

    public async Task DisposeAsync()
    {
        await _bed.DisposeAsync();
        _database.Dispose();
    }

    [SkippableFact]
    public async Task The_host_returns_on_air_with_delay_and_level_already_set_and_the_output_connects_after_the_delay()
    {
        Skip.IfNot(_bed.Available, "ffmpeg introuvable");
        const int delayMs = 4000;
        var options = _bed.Options(multi: false);
        var settings = new ServerSettingsStore(_database.Db);
        await StereoToolSettings.EnableAsync(settings, new StereoToolStore(options.StereoToolRoot, "RADIO"), "RADIO", Path.Combine(_bed.Root, "absent", "stereo_tool_cmd"), webPort: 0, delayMs: delayMs);
        await StereoToolSettings.SetOutputGainAsync(settings, "RADIO", -6);
        Station row;
        using (var db = _database.Db()) row = await db.Stations.AsNoTracking().SingleAsync(s => s.Code == "RADIO");

        var sw = Stopwatch.StartNew();
        await using var host = await StationHost.StartAsync(row, options, _database.Db);
        var encoders = host.Runtime.Encoders!;

        encoders.Router.OutputDelayFrames.Should().Be(delayMs * 48L, "le retard commun est posé avant que le routeur ne parte");
        encoders.Router.ProcessedGainDb.Should().Be(-6, "le niveau aussi");
        _bed.Icecast.SourceConnections.Should().Be(0, "l'hôte a rendu la main : la source attend encore son son");
        encoders.Statuses.Should().ContainSingle().Which.State.Should().Be(EncoderState.Connecting);

        await HostingTestBed.EventuallyAsync(() => host.Service.State == ServerAirState.OnAir, "le moteur prend l'antenne sans attendre les sorties", 3);
        _bed.Icecast.SourceConnections.Should().Be(0, "à l'antenne, la source attend encore la fin du retard");

        await HostingTestBed.EventuallyAsync(() => _bed.Icecast.LiveMounts.Contains("/radio"), "la source finit par prendre le montage");
        sw.ElapsedMilliseconds.Should().BeGreaterThanOrEqualTo(delayMs, "pas avant la fin du retard");
    }
}
