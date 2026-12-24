using FluentAssertions;
using Radio.Automation;
using Radio.Contracts;
using Radio.Server.Core.Encoders;
using Radio.Server.Core.Secours;
using Xunit;
using static Radio.Server.Tests.Secours.SecoursTestData;

namespace Radio.Server.Tests.Secours;

/// <summary>Bascule et retour (ADR-0051), avec faux encodeur, faux moteur et faux statut : tout se decide dans un tour, a partir d'un releve d'Icecast et d'un instantane.</summary>
public sealed class SecoursStationTests
{
    private static readonly DateTime T0 = new(2026, 11, 5, 12, 0, 0, DateTimeKind.Utc);
    private readonly ManualClock _clock = new(T0);
    private readonly FakeFactory _factory = new();
    private SecoursOptions _options = new()
    {
        FfmpegPath = "ffmpeg",
        Icecast = new HouseIcecastOptions("icecast-local"),
        ReturnDelay = TimeSpan.FromSeconds(3),
        ReturnFade = TimeSpan.FromSeconds(1),
        InitialGrace = TimeSpan.FromSeconds(10),
    };

    private SecoursStation New(Func<CancellationToken, Task<SecoursLive>>? refresh = null) => new(Info, _options, _factory, _clock, refresh: refresh);
    private static IcecastStatusSample Up => IcecastStatusSample.With(T0, "/radio");
    private static IcecastStatusSample Down => IcecastStatusSample.With(T0);
    private static IcecastStatusSample Silent => IcecastStatusSample.Unreachable(T0, "injoignable");

    private async Task<SecoursStation> InStandbyAsync(SecoursLive? live = null)
    {
        var s = New();
        s.Update(live ?? Live(_clock.UtcNow));
        await s.TickAsync(Up);
        s.State.Should().Be(SecoursState.Standby);
        return s;
    }

    [Fact]
    public async Task Standby_keeps_a_permanent_silent_output_on_the_secours_mount_with_the_format_of_the_local_output()
    {
        var s = await InStandbyAsync();
        var output = _factory.Outputs.Should().ContainSingle().Subject;
        output.Started.Should().BeTrue();
        output.Source.Should().BeNull("rien de branche : la pompe de l'encodeur fait du silence au rythme reel");
        var p = output.Profile;
        p.Mount.Should().Be("/radio-secours");
        p.Host.Should().Be("icecast-local");
        (p.Codec, p.BitrateKbps, p.SampleRate, p.Channels).Should().Be((StreamCodec.Mp3, 128, 48000, 2), "le repli d'Icecast exige le meme format");
        p.IsPublic.Should().BeFalse();
        p.MetadataMode.Should().Be(MetadataMode.Immediate);
        p.MetadataMount.Should().BeNull();
        p.User.Should().Be("source");
        p.Password.Should().Be("motdepasse");
        _factory.Playouts.Should().BeEmpty("rien a jouer tant que la source est la");
    }

    [Fact]
    public async Task Losing_the_source_starts_the_engine_on_the_latest_snapshot_and_plugs_it_into_the_output()
    {
        var s = await InStandbyAsync();
        var plan = Plan(_clock.UtcNow, new SecoursLogHour(T0.AddHours(1), new[] { Next("Heure suivante", 0) }));
        s.Update(plan);
        var latest = Live(_clock.UtcNow, new[] { OnAir(_clock.UtcNow, "Dernier titre"), Next() });
        s.Update(latest);

        await s.TickAsync(Down);

        s.State.Should().Be(SecoursState.OnAir);
        var playout = _factory.Playouts.Should().ContainSingle().Subject;
        playout.StartedWith.Should().BeSameAs(latest);
        playout.StartedPlan.Should().BeSameAs(plan);
        _factory.Outputs.Single().Source.Should().BeSameAs(playout.Pcm);
    }

    [Fact]
    public async Task An_unreachable_icecast_is_not_a_lost_source()
    {
        var s = await InStandbyAsync();
        await s.TickAsync(Silent);
        s.State.Should().Be(SecoursState.Standby);
        _factory.Playouts.Should().BeEmpty();
    }

    [Fact]
    public async Task At_startup_the_source_gets_a_grace_period_before_being_declared_lost()
    {
        var s = New();
        s.Update(Live(_clock.UtcNow));
        await s.TickAsync(Down);
        s.State.Should().Be(SecoursState.Waiting);
        _clock.Advance(TimeSpan.FromSeconds(9));
        await s.TickAsync(Down);
        _factory.Playouts.Should().BeEmpty("serveur et secours peuvent demarrer ensemble");
        _clock.Advance(TimeSpan.FromSeconds(2));
        await s.TickAsync(Down);
        s.State.Should().Be(SecoursState.OnAir, "la source n'est toujours pas la : les auditeurs sont deja sur le secours");
    }

    [Fact]
    public async Task The_source_coming_back_ends_the_outage_after_a_delay_and_a_fade()
    {
        var s = await InStandbyAsync();
        await s.TickAsync(Down);
        var playout = _factory.Playouts.Single();

        await s.TickAsync(Up);
        s.State.Should().Be(SecoursState.Returning);
        playout.Faded.Should().BeNull("Icecast a deja ramene les auditeurs ; le moteur attend de voir si la source tient");

        _clock.Advance(TimeSpan.FromSeconds(3));
        await s.TickAsync(Up);
        s.State.Should().Be(SecoursState.Fading);
        playout.Faded.Should().Be(TimeSpan.FromSeconds(1));
        playout.Disposed.Should().BeFalse();

        _clock.Advance(TimeSpan.FromSeconds(1));
        await s.TickAsync(Up);
        s.State.Should().Be(SecoursState.Standby);
        playout.Disposed.Should().BeTrue();
        _factory.Outputs.Single().Source.Should().BeNull("retour au silence");
        _factory.Outputs.Single().Disposed.Should().BeFalse("l'encodeur reste la pour la prochaine fois");
    }

    [Fact]
    public async Task A_source_that_falls_again_during_the_delay_finds_the_same_engine_still_playing()
    {
        var s = await InStandbyAsync();
        await s.TickAsync(Down);
        await s.TickAsync(Up);
        s.State.Should().Be(SecoursState.Returning);
        await s.TickAsync(Down);
        s.State.Should().Be(SecoursState.OnAir);
        _factory.Playouts.Should().ContainSingle("pas de nouveau depart : le titre continue");
        _factory.Playouts.Single().Disposed.Should().BeFalse();
    }

    [Fact]
    public async Task A_source_lost_after_the_end_of_an_outage_starts_a_new_engine()
    {
        var s = await InStandbyAsync();
        await s.TickAsync(Down);
        await s.TickAsync(Up);
        _clock.Advance(TimeSpan.FromSeconds(3));
        await s.TickAsync(Up);
        _clock.Advance(TimeSpan.FromSeconds(1));
        await s.TickAsync(Up);
        await s.TickAsync(Down);
        s.State.Should().Be(SecoursState.OnAir);
        _factory.Playouts.Should().HaveCount(2);
    }

    [Fact]
    public async Task If_the_database_is_gone_at_loss_time_the_engine_starts_on_what_it_has()
    {
        var known = Live(_clock.UtcNow);
        var s = New(refresh: _ => throw new InvalidOperationException("base injoignable"));
        s.Update(known);
        await s.TickAsync(Up);
        await s.TickAsync(Down);
        s.State.Should().Be(SecoursState.OnAir);
        _factory.Playouts.Single().StartedWith.Should().BeSameAs(known);
    }

    [Fact]
    public async Task A_fresh_snapshot_read_at_loss_time_wins_over_the_previous_one()
    {
        var fresh = Live(_clock.UtcNow, new[] { OnAir(_clock.UtcNow, "Note par l'arret propre") });
        var s = New(refresh: _ => Task.FromResult(fresh));
        s.Update(Live(_clock.UtcNow));
        await s.TickAsync(Up);
        await s.TickAsync(Down);
        _factory.Playouts.Single().StartedWith.Should().BeSameAs(fresh);
    }

    [Fact]
    public async Task A_refresh_that_hangs_does_not_hold_the_takeover()
    {
        _options = _options with { LossRefreshTimeout = TimeSpan.FromMilliseconds(50) };
        var s = New(refresh: async ct => { await Task.Delay(Timeout.Infinite, ct); return Live(_clock.UtcNow); });
        s.Update(Live(_clock.UtcNow));
        await s.TickAsync(Up);
        var watch = System.Diagnostics.Stopwatch.StartNew();
        await s.TickAsync(Down);
        watch.ElapsedMilliseconds.Should().BeLessThan(2000);
        s.State.Should().Be(SecoursState.OnAir);
    }

    [Fact]
    public async Task While_a_studio_holds_the_air_the_stream_stays_silent_until_its_lease_ends()
    {
        var s = await InStandbyAsync(Live(_clock.UtcNow, lockKind: LockHolderKind.Client, lockUntil: T0.AddSeconds(5)));
        await s.TickAsync(Down);
        s.State.Should().Be(SecoursState.Standby);
        _factory.Playouts.Should().BeEmpty("le flux du serveur etait deja du silence : rien a reprendre");
        _clock.Advance(TimeSpan.FromSeconds(6));
        await s.TickAsync(Down);
        s.State.Should().Be(SecoursState.OnAir, "le bail passe par le serveur : il n'est plus renouvele, personne ne tient l'antenne");
    }

    [Fact]
    public async Task Nothing_to_play_means_silence_until_something_arrives()
    {
        var s = await InStandbyAsync(Live(_clock.UtcNow, Array.Empty<PlaylistEntry>()));
        await s.TickAsync(Down);
        s.State.Should().Be(SecoursState.Standby);
        _factory.Playouts.Should().BeEmpty();

        s.Update(Plan(_clock.UtcNow, new SecoursLogHour(T0.AddHours(1), new[] { Next("Heure suivante", 0) })));
        await s.TickAsync(Down);
        s.State.Should().Be(SecoursState.OnAir, "une heure du log suffit");
    }

    [Fact]
    public async Task New_log_hours_reach_the_engine_during_a_long_outage()
    {
        var s = await InStandbyAsync();
        await s.TickAsync(Down);
        var playout = _factory.Playouts.Single();
        var hours = new[] { new SecoursLogHour(T0.AddHours(2), new[] { Next("Plus tard", 0) }) };
        s.Update(new SecoursPlan(new Radio.Server.Encoders.NowPlayingOptions(), hours, _clock.UtcNow));
        await s.TickAsync(Down);
        playout.Added.Should().ContainSingle().Which.Should().BeSameAs(hours);
        await s.TickAsync(Down);
        playout.Added.Should().ContainSingle("une seule fois par lecture");
    }

    [Fact]
    public async Task The_title_follows_the_database_in_standby_and_the_engine_during_an_outage_on_the_output_and_on_relays()
    {
        var relays = new Dictionary<long, string> { [2] = "/radio" };
        var s = await InStandbyAsync(Live(_clock.UtcNow, profiles: new[] { Local(), External() }, relays: relays));
        var output = _factory.Outputs.Single();
        var relay = _factory.Relays.Single();
        await s.TickAsync(Up);
        output.Titles.Should().ContainSingle().Which.Should().Be("Artiste - A", "l'auditeur qui passe au secours a deja le bon titre");
        relay.Titles.Should().ContainSingle().Which.Should().Be("Artiste - A");

        s.Update(Live(_clock.UtcNow, new[] { OnAir(_clock.UtcNow, "B") }, new[] { Local(), External() }, relays));
        await s.TickAsync(Up);
        output.Titles.Should().Equal("Artiste - A", "Artiste - B");

        await s.TickAsync(Down);
        _factory.Playouts.Single().RaiseLine(Next("C"), TimeSpan.Zero);
        output.Titles.Last().Should().Be("Artiste - C");
        relay.Titles.Last().Should().Be("Artiste - C");

        // Pendant la coupure, l'instantane (fige sur l'ancienne ligne) ne vient pas contredire le moteur.
        await s.TickAsync(Down);
        output.Titles.Last().Should().Be("Artiste - C");
    }

    [Fact]
    public async Task Without_a_local_output_nothing_runs_and_removing_it_stops_the_encoder()
    {
        var s = New();
        s.Update(Live(_clock.UtcNow, profiles: new[] { External() }));
        await s.TickAsync(Down);
        _factory.Outputs.Should().BeEmpty("une sortie externe seule n'a pas de repli local");
        s.Primary.Should().BeNull();

        s.Update(Live(_clock.UtcNow));
        await s.TickAsync(Up);
        _factory.Outputs.Should().ContainSingle();

        s.Update(Live(_clock.UtcNow, profiles: new[] { Local(enabled: false) }));
        await s.TickAsync(Down);
        _factory.Outputs.Single().Disposed.Should().BeTrue("sortie desactivee : elle s'est tue volontairement, le secours ne la remplace pas");
        _factory.Playouts.Should().BeEmpty();
    }

    /// <summary>Incident reel : sortie locale desactivee, deux heures en attente sans encodeur avec une ligne d'information par minute. La protection avait disparu sans que rien ne le dise.</summary>
    [Fact]
    public async Task A_station_left_without_a_source_warns_once_after_a_minute_then_once_per_episode()
    {
        var log = new Alerts.CapturedLog();
        var s = new SecoursStation(Info, _options, _factory, _clock, log);
        IEnumerable<string> Warnings() => log.Lines.Where(l => l.StartsWith("Warning") && l.Contains("sans source"));
        s.Update(Live(_clock.UtcNow, profiles: new[] { Local(enabled: false) }));

        await s.TickAsync(Silent);
        _clock.Advance(TimeSpan.FromSeconds(59));
        await s.TickAsync(Silent);
        Warnings().Should().BeEmpty("un redemarrage ou une sortie qu'on retouche ne valent pas un avertissement");

        _clock.Advance(TimeSpan.FromSeconds(2));
        await s.TickAsync(Silent);
        Warnings().Should().ContainSingle().Which.Should().Contain("RADIO").And.Contain("/radio").And.Contain("désactivée ou supprimée");

        _clock.Advance(TimeSpan.FromHours(2));
        await s.TickAsync(Silent);
        Warnings().Should().ContainSingle("une seule fois par episode, meme apres deux heures");

        // Fin de l'episode : la sortie revient, la source est vue.
        s.Update(Live(_clock.UtcNow));
        await s.TickAsync(Up);
        s.State.Should().Be(SecoursState.Standby);
        await s.TickAsync(Up);
        log.Lines.Should().Contain(l => l.StartsWith("Information") && l.Contains("de nouveau une source"));

        // Nouvel episode : elle disparait encore, un nouvel avertissement.
        s.Update(Live(_clock.UtcNow, profiles: Array.Empty<EncoderProfileDto>()));
        await s.TickAsync(Silent);
        s.State.Should().Be(SecoursState.Waiting);
        _clock.Advance(TimeSpan.FromSeconds(61));
        await s.TickAsync(Silent);
        Warnings().Should().HaveCount(2);
    }

    [Fact]
    public async Task The_warning_gives_the_cause_when_the_output_exists_but_nothing_answers()
    {
        var log = new Alerts.CapturedLog();
        var s = new SecoursStation(Info, _options, _factory, _clock, log);
        s.Update(Live(_clock.UtcNow));
        await s.TickAsync(Silent);
        _clock.Advance(TimeSpan.FromSeconds(61));
        await s.TickAsync(Silent);
        log.Lines.Should().ContainSingle(l => l.StartsWith("Warning") && l.Contains("sans source")).Which.Should().Contain("icecast-local:8000").And.Contain("ne répond pas");
    }

    [Fact]
    public async Task A_source_seen_within_the_minute_never_warns()
    {
        var log = new Alerts.CapturedLog();
        var s = new SecoursStation(Info, _options, _factory, _clock, log);
        s.Update(Live(_clock.UtcNow));
        await s.TickAsync(Down);
        _clock.Advance(TimeSpan.FromSeconds(5));
        await s.TickAsync(Up);
        s.State.Should().Be(SecoursState.Standby);
        _clock.Advance(TimeSpan.FromMinutes(5));
        await s.TickAsync(Up);
        log.Lines.Should().NotContain(l => l.Contains("sans source"));
    }

    [Fact]
    public async Task A_changed_output_restarts_the_encoder_in_standby_but_not_during_an_outage()
    {
        var s = await InStandbyAsync();
        s.Update(Live(_clock.UtcNow, profiles: new[] { Local(bitrate: 192) }));
        await s.TickAsync(Up);
        _factory.Outputs.Should().HaveCount(2);
        _factory.Outputs[0].Disposed.Should().BeTrue();
        _factory.Outputs[1].Profile.BitrateKbps.Should().Be(192);

        await s.TickAsync(Down);
        s.Update(Live(_clock.UtcNow, profiles: new[] { Local(bitrate: 96) }));
        await s.TickAsync(Down);
        _factory.Outputs.Should().HaveCount(2, "on ne coupe pas ce que les auditeurs ecoutent");
    }

    [Fact]
    public async Task A_lossless_or_ogg_local_output_has_no_secours()
    {
        var s = New();
        s.Update(Live(_clock.UtcNow, profiles: new[] { Local(codec: StreamCodec.Opus) }));
        await s.TickAsync(Down);
        _factory.Outputs.Should().BeEmpty();
    }

    [Fact]
    public void The_local_output_is_the_one_on_the_house_icecast_at_the_station_mount()
    {
        var house = new HouseIcecastOptions("icecast-local");
        var noRelay = new Dictionary<long, string>();
        var external = External(mount: "/radio") with { Id = 5 };
        var other = Local(id: 6, mount: "/autre");
        var local = Local(id: 7);
        SecoursStation.SelectPrimary(new[] { external, other, local }, noRelay, "RADIO", house).Should().Be(local);
        SecoursStation.SelectPrimary(new[] { external, other }, noRelay, "RADIO", house).Should().Be(other, "seule sortie vers l'Icecast local");
        SecoursStation.SelectPrimary(new[] { external }, noRelay, "RADIO", house).Should().BeNull();
        SecoursStation.SelectPrimary(new[] { local with { IsEnabled = false } }, noRelay, "RADIO", house).Should().BeNull();
        SecoursStation.SelectPrimary(new[] { local }, new Dictionary<long, string> { [7] = "/x" }, "RADIO", house).Should().BeNull("une sortie relayee n'est pas une source");
        SecoursStation.SelectPrimary(new[] { external, other }, noRelay, "RADIO", null).Should().Be(external, "sans Icecast maison connu : le montage /<code>");
    }

    // ------------------------------------------------------------------ relais

    [Fact]
    public async Task Relays_run_from_the_local_mount_and_follow_the_snapshot()
    {
        var relays = new Dictionary<long, string> { [2] = "/radio" };
        var s = await InStandbyAsync(Live(_clock.UtcNow, profiles: new[] { Local(), External() }, relays: relays));
        var relay = _factory.Relays.Should().ContainSingle().Subject;
        relay.Started.Should().BeTrue();
        relay.Url.Should().Be("http://icecast-local:8000/radio");
        relay.Target.Mount.Should().Be("/flux");

        // Relais retire : arrete (le serveur reprend la sortie de son cote).
        s.Update(Live(_clock.UtcNow, profiles: new[] { Local(), External() }));
        await s.TickAsync(Up);
        relay.Disposed.Should().BeTrue();

        // Sortie modifiee : relancee.
        s.Update(Live(_clock.UtcNow, profiles: new[] { Local(), External() }, relays: relays));
        await s.TickAsync(Up);
        _factory.Relays.Should().HaveCount(2);
        s.Update(Live(_clock.UtcNow, profiles: new[] { Local(), External(mount: "/autre-flux") }, relays: relays));
        await s.TickAsync(Up);
        _factory.Relays.Should().HaveCount(3);
        _factory.Relays[1].Disposed.Should().BeTrue();
    }

    [Fact]
    public async Task A_relay_whose_format_differs_is_refused_and_not_started()
    {
        var relays = new Dictionary<long, string> { [2] = "/radio" };
        await InStandbyAsync(Live(_clock.UtcNow, profiles: new[] { Local(), External(bitrate: 192) }, relays: relays));
        _factory.Relays.Should().BeEmpty();
    }

    [Fact]
    public async Task A_relayed_output_keeps_running_during_an_outage()
    {
        var relays = new Dictionary<long, string> { [2] = "/radio" };
        var s = await InStandbyAsync(Live(_clock.UtcNow, profiles: new[] { Local(), External() }, relays: relays));
        await s.TickAsync(Down);
        var relay = _factory.Relays.Single();
        relay.Disposed.Should().BeFalse("le relais lit le montage : Icecast le passe au secours comme un auditeur");
        await s.DisposeAsync();
        relay.Disposed.Should().BeTrue();
        _factory.Outputs.Single().Disposed.Should().BeTrue();
        _factory.Playouts.Single().Disposed.Should().BeTrue();
    }
}
