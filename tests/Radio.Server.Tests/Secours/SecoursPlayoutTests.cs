using System.Diagnostics;
using FluentAssertions;
using Microsoft.EntityFrameworkCore;
using Radio.Audio;
using Radio.Audio.Backends;
using Radio.Automation;
using Radio.Contracts;
using Radio.Server.Core;
using Radio.Server.Core.Secours;
using Radio.Server.Data;
using Radio.Server.Encoders;
using Xunit;
using static Radio.Server.Tests.Secours.SecoursTestData;

namespace Radio.Server.Tests.Secours;

/// <summary>
/// Le moteur du secours, vrai <see cref="AutomationEngine"/> sur decodeur synthetique : position de reprise (complement ADR-0008 du 2026-10-03), reperes, gain, enchainement,
/// fin en fondu. Position calculee « exactement comme le serveur » : verifiee face a un vrai <see cref="StationPlayoutService"/> sur la meme base.
/// </summary>
public sealed class SecoursPlayoutTests
{
    private static readonly AudioFormat Fmt = new(48000, 2);

    private static SecoursOptions Options(double gainDb = 0) => new()
    {
        FfmpegPath = "ffmpeg",
        GainDb = gainDb,
        CheckFilesExist = false,
        Decoders = new ConstDecoderFactory(),
        Engine = new AudioEngineOptions(PlayerRingSeconds: 2),
    };

    private static async Task WaitUntil(Func<bool> cond, double seconds, string what)
    {
        var sw = Stopwatch.StartNew();
        while (!cond()) { if (sw.Elapsed.TotalSeconds > seconds) throw new TimeoutException(what); await Task.Delay(20); }
    }

    private static SecoursLive LiveOf(params PlaylistEntry[] lines) => Live(DateTime.UtcNow, lines);

    [Fact]
    public async Task The_on_air_line_resumes_at_the_wall_clock_position_past_its_cue_in()
    {
        await using var playout = new SecoursPlayout(Info, Options());
        var started = new List<(string Title, TimeSpan Position)>();
        playout.LineStarted += (e, p) => { lock (started) started.Add((e.Title, p)); };
        var now = DateTime.UtcNow;
        var line = OnAir(now, "A", ms: 200_000, positionSeconds: 42);
        line.Cues = line.Cues with { CueInMs = 2000 };
        playout.Start(LiveOf(line, Next()), null);

        await WaitUntil(() => { lock (started) return started.Count > 0; }, 5, "A a l'antenne");
        // Position lue dans le fichier = cue-in + 42 s ; position dans la ligne = 42 s (depuis le cue-in).
        playout.Position.TotalSeconds.Should().BeInRange(41.5, 46);
        lock (started) started.Should().ContainSingle().Which.Position.TotalSeconds.Should().BeInRange(41.5, 46);
    }

    [Fact]
    public async Task A_line_close_to_its_end_plays_its_last_seconds_and_the_next_one_leaves_at_its_segue()
    {
        // Complement ADR-0051 du 2026-11-08 : le secours ne prend pas d'avance sur la suite. Avant, sous 3 s il passait tout de suite au suivant,
        // en avance sur la fin de la ligne : le serveur de retour, cale sur la fin de la ligne, reentendait cette avance.
        await using var playout = new SecoursPlayout(Info, Options());
        var started = new List<(string Title, DateTime At)>();
        playout.LineStarted += (e, _) => { lock (started) started.Add((e.Title, DateTime.UtcNow)); };
        var now = DateTime.UtcNow;
        var line = OnAir(now, "A", ms: 60_000, positionSeconds: 58); // segue a 59,5 s : il reste 1,5 s
        playout.Start(LiveOf(line, Next("B")), null);
        await WaitUntil(() => { lock (started) return started.Count > 0; }, 3, "depart");
        lock (started) started[0].Title.Should().Be("A", "la fin de A, pas le suivant en avance");
        await WaitUntil(() => playout.Current?.Title == "B", 5, "B part");
        DateTime bAt;
        lock (started) bAt = started.Single(s => s.Title == "B").At;
        (bAt - (line.AirAnchorUtc!.Value + TimeSpan.FromSeconds(59.5))).Duration().Should().BeLessThan(TimeSpan.FromMilliseconds(400), "au segue de A, comme si l'antenne n'avait pas ete coupee");
    }

    [Fact]
    public async Task A_line_with_less_than_a_second_left_gives_way_to_the_next_one()
    {
        await using var playout = new SecoursPlayout(Info, Options());
        var now = DateTime.UtcNow;
        playout.Start(LiveOf(OnAir(now, "A", ms: 60_000, positionSeconds: 58.8), Next("B")), null); // il reste 0,7 s
        await WaitUntil(() => playout.Current is not null, 5, "depart");
        playout.Current!.Title.Should().Be("B", "une fin de moins d'une seconde n'est pas relancee");
        playout.Position.TotalSeconds.Should().BeLessThan(1);
    }

    [Fact]
    public async Task Lines_chain_at_their_segue_and_a_log_hour_follows_the_playlist()
    {
        await using var playout = new SecoursPlayout(Info, Options());
        var now = DateTime.UtcNow;
        var hour = new DateTime(now.Year, now.Month, now.Day, now.Hour, 0, 0, DateTimeKind.Utc).AddHours(1);
        var fromLog = Next("Du log", 0, ms: 30_000);
        fromLog.Timing = EntryTiming.Normal;
        playout.Start(LiveOf(OnAir(now, "A", ms: 8_000, positionSeconds: 3), Next("B", ms: 6_000)), Plan(now, new SecoursLogHour(hour, new[] { fromLog })));
        await WaitUntil(() => playout.Current?.Title == "A", 5, "A");
        await WaitUntil(() => playout.Current?.Title == "B", 8, "B enchaine au segue de A");
        await WaitUntil(() => playout.Current?.Title == "Du log", 10, "la ligne du log suit");
    }

    [Fact]
    public async Task Hours_added_during_the_outage_are_not_inserted_twice_and_do_not_reuse_an_id()
    {
        await using var playout = new SecoursPlayout(Info, Options());
        var now = DateTime.UtcNow;
        var hour = now.Date.AddHours(now.Hour + 1);
        var hours = new[] { new SecoursLogHour(hour, new[] { Next("Du log", 0, ms: 30_000) }) };
        playout.Start(LiveOf(OnAir(now, "A", ms: 8_000, positionSeconds: 1)), null);
        playout.AddHours(hours);
        playout.AddHours(hours);
        await WaitUntil(() => playout.Current?.Title == "A", 5, "A");
        var field = typeof(SecoursPlayout).GetField("_playlist", System.Reflection.BindingFlags.NonPublic | System.Reflection.BindingFlags.Instance)!;
        var lines = ((Playlist)field.GetValue(playout)!).Snapshot();
        lines.Should().HaveCount(2);
        lines.Select(l => l.Id).Should().OnlyHaveUniqueItems();
    }

    [Fact]
    public async Task The_gain_and_the_limiter_apply_to_what_reaches_the_encoder()
    {
        async Task<float> PeakWith(double gainDb)
        {
            await using var playout = new SecoursPlayout(Info, Options(gainDb));
            playout.Start(LiveOf(OnAir(DateTime.UtcNow, "A", positionSeconds: 5)), null);
            await WaitUntil(() => playout.Current?.Title == "A", 5, "A");
            await Task.Delay(600); // fin du fondu d'entree
            var buffer = new float[9600];
            float peak = 0;
            var sw = Stopwatch.StartNew();
            while (sw.Elapsed.TotalSeconds < 1)
            {
                int n = playout.Pcm.Read(buffer);
                for (int i = 0; i < n; i++) peak = Math.Max(peak, Math.Abs(buffer[i]));
                await Task.Delay(20);
            }
            return peak;
        }
        (await PeakWith(0)).Should().BeApproximately(0.3f, 0.02f);
        (await PeakWith(-6)).Should().BeApproximately(0.15f, 0.02f);
        (await PeakWith(12)).Should().BeLessOrEqualTo(0.9f, "limiteur a -1 dBFS").And.BeGreaterThan(0.8f);
    }

    [Fact]
    public async Task The_final_fade_does_not_start_the_next_line()
    {
        await using var playout = new SecoursPlayout(Info, Options());
        playout.Start(LiveOf(OnAir(DateTime.UtcNow, "A", positionSeconds: 5), Next("B")), null);
        await WaitUntil(() => playout.Current?.Title == "A", 5, "A");
        playout.FadeOut(TimeSpan.FromMilliseconds(200));
        await WaitUntil(() => playout.Current is null, 3, "fin du fondu");
        await Task.Delay(500);
        playout.Current.Should().BeNull("en AUTO, B serait parti tout seul");
    }

    [Fact]
    public async Task A_command_line_is_skipped_and_never_runs_on_the_secours()
    {
        await using var playout = new SecoursPlayout(Info, Options());
        playout.Start(LiveOf(PlaylistEntry.CommandEntry("Stop"), Next("B")), null);
        await WaitUntil(() => playout.Current?.Title == "B", 5, "la commande sautee, B part");
    }

    [Fact]
    public async Task The_position_is_the_same_as_the_server_restart_on_the_same_database()
    {
        using var database = new TestDatabase();
        RadioDbContext Db() => database.Db();
        int stationId;
        using (var db = Db())
        {
            db.Database.EnsureCreated();
            var st = new Station { Code = "RADIO", Name = "Ma radio", TimeZone = "UTC" };
            db.Stations.Add(st);
            db.SaveChanges();
            stationId = st.Id;
        }
        // Un serveur a tourne puis s'est arrete brutalement : la ligne est restee « a l'antenne » avec son ancre.
        var anchor = DateTime.UtcNow.AddSeconds(-37);
        await using (var writer = new DurableWriter(Db))
        {
            var pl = await new PlaylistStore(stationId, Db, writer).LoadAsync();
            var line = Next("A", 0, ms: 200_000);
            line.Status = EntryStatus.Playing;
            line.StartedAtUtc = anchor;
            line.AirAnchorUtc = anchor;
            pl.Append(line);
            pl.Append(Next("B", 0));
            (await writer.FlushAsync(TimeSpan.FromSeconds(5))).Should().BeTrue();
        }

        // Le secours lit la base en lecture seule et reprend...
        var readOnly = RadioDbReadOnly.Guarded(database.Options);
        var reader = new SecoursReader(() => new RadioDbContext(readOnly));
        var live = await reader.ReadLiveAsync(stationId, DateTime.UtcNow);
        live.OnAirLine!.Title.Should().Be("A");
        await using var playout = new SecoursPlayout(new SecoursStationInfo(stationId, "RADIO", "Ma radio", TimeZoneInfo.Utc), Options());
        playout.Start(live, null);
        await WaitUntil(() => playout.Current?.Title == "A", 5, "A sur le secours");

        // ... et un vrai serveur relance sur la meme base reprend de son cote.
        using var audio = new AudioEngine(Fmt, new NullAudioBackend(), new ConstDecoderFactory(), new AudioEngineOptions(PlayerRingSeconds: 2));
        var bus = audio.CreateBus("ON AIR");
        audio.OpenOutput(bus, new AudioOutputSettings(AudioApi.Null, null, Fmt, 10));
        await using var writer2 = new DurableWriter(Db, interval: TimeSpan.FromMilliseconds(50));
        await using var service = new StationPlayoutService(stationId, "RADIO", Db, audio, bus, new AirLockService(Db), writer2, options:
            new StationPlayoutOptions("srv:server", "Serveur", CheckInterval: TimeSpan.FromMilliseconds(100), Automation: new AutomationOptions(CheckFilesExist: false)));
        await service.StartAsync();
        await WaitUntil(() => service.Engine.Current?.Title == "A", 5, "A sur le serveur");
        await Task.Delay(200);

        double delta = Math.Abs((service.Engine.CurrentPosition - playout.Position).TotalSeconds);
        delta.Should().BeLessThan(0.75, $"meme calcul (serveur {service.Engine.CurrentPosition}, secours {playout.Position})");
        playout.Position.TotalSeconds.Should().BeInRange(36.5, 45);
    }

    [Fact]
    public async Task The_restarted_server_joins_the_secours_when_the_line_ended_during_the_stop()
    {
        // deploiement du 08/11 a 21:30, rejoue : arret propre dans les deux dernieres secondes de « Your Loving » ; le secours finit le titre,
        // enchaine le sweeper puis le titre suivant ; le serveur revient ~5 s apres. Avant : « Reprise d'antenne sur « Sweeper court J » a +00:00 », la PROD
        // reentendait le sweeper et le debut du titre. Maintenant le serveur reprend ou en est le secours : meme ligne, meme position.
        using var database = new TestDatabase();
        RadioDbContext Db() => database.Db();
        int stationId;
        using (var db = Db())
        {
            db.Database.EnsureCreated();
            var st = new Station { Code = "RADIO", Name = "Ma radio", TimeZone = "UTC" };
            db.Stations.Add(st);
            db.SaveChanges();
            stationId = st.Id;
        }
        var stop = DateTime.UtcNow;
        await using (var writer = new DurableWriter(Db))
        {
            var pl = await new PlaylistStore(stationId, Db, writer).LoadAsync();
            var line = Next("Your Loving", 0, ms: 200_000); // segue a 199,5 s
            line.Status = EntryStatus.Playing;
            line.StartedAtUtc = stop - TimeSpan.FromSeconds(197.5);
            line.AirAnchorUtc = line.StartedAtUtc;
            line.AirStoppedAtUtc = stop; // arret propre : il restait 2 s (le secours en voit un peu moins), sous les 3 s de la regle d'avant
            pl.Append(line);
            pl.Append(Next("Sweeper court J", 0, ms: 2_700)); // 2,2 s d'antenne
            pl.Append(Next("au commencement", 0, ms: 200_000));
            (await writer.FlushAsync(TimeSpan.FromSeconds(5))).Should().BeTrue();
        }

        // Le secours prend le relais a la perte de la source, sur ce que la base dit.
        var readOnly = RadioDbReadOnly.Guarded(database.Options);
        var reader = new SecoursReader(() => new RadioDbContext(readOnly));
        await using var playout = new SecoursPlayout(new SecoursStationInfo(stationId, "RADIO", "Ma radio", TimeZoneInfo.Utc), Options());
        playout.Start(await reader.ReadLiveAsync(stationId, DateTime.UtcNow), null);
        await WaitUntil(() => playout.Current?.Title == "au commencement", 8, "le secours enchaine jusqu'au titre suivant");
        await Task.Delay(1000);

        // Le serveur revient sur la meme base ; le chart dit que le secours couvre la station.
        using var audio = new AudioEngine(Fmt, new NullAudioBackend(), new ConstDecoderFactory(), new AudioEngineOptions(PlayerRingSeconds: 2));
        var bus = audio.CreateBus("ON AIR");
        audio.OpenOutput(bus, new AudioOutputSettings(AudioApi.Null, null, Fmt, 10));
        await using var writer2 = new DurableWriter(Db, interval: TimeSpan.FromMilliseconds(50));
        await using var service = new StationPlayoutService(stationId, "RADIO", Db, audio, bus, new AirLockService(Db), writer2, options:
            new StationPlayoutOptions("srv:server", "Serveur", CheckInterval: TimeSpan.FromMilliseconds(100), Automation: new AutomationOptions(CheckFilesExist: false), SecoursCovers: true));
        await service.StartAsync();
        await WaitUntil(() => service.Engine.Current is not null, 5, "le serveur reprend l'antenne");
        await Task.Delay(200);

        service.Engine.Current!.Title.Should().Be("au commencement", "le secours a deja diffuse la fin de « Your Loving » et le sweeper");
        double delta = (playout.Position - service.Engine.CurrentPosition).TotalSeconds;
        Math.Abs(delta).Should().BeLessThan(0.75, $"la ou en est le secours (serveur {service.Engine.CurrentPosition}, secours {playout.Position})");
        service.Store.Playlist.Snapshot().Single(e => e.Title == "Sweeper court J").Note.Should().Be("passé pendant l'arrêt (flux de secours)");
    }
}
