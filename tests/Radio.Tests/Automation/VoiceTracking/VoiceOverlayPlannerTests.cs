using FluentAssertions;
using Radio.Automation;
using Radio.Automation.VoiceTracking;
using Radio.Contracts;
using Xunit;
using static Radio.Tests.Automation.VoiceTracking.VoiceTrackTestData;

namespace Radio.Tests.Automation.VoiceTracking;

/// <summary>Voix posee pendant un element (complement ADR-0014 du 2026-10-01) : plan, bornes, reglages de son, modele de playlist.</summary>
public class VoiceOverlayPlannerTests
{
    private static readonly VoiceTrackOptions Options = new();

    [Fact]
    public void Offset_is_the_host_position_at_record_start_plus_the_trimmed_head()
    {
        var host = Entry(1, "Titre", 200_000, 197_000);
        var plan = VoiceOverlayPlanner.Build(host, Recording(12_000, leadingMs: 1_000, trailingMs: 2_000), hostPositionAtRecordStartMs: 89_000, fallbackOffsetMs: 0, new VoiceOverlaySound(), Options);

        var o = plan.Overlay;
        o.CueInMs.Should().Be(850, "1 s de silence moins 150 ms de marge");
        o.CueOutMs.Should().Be(10_250, "12 s moins 2 s de silence plus 250 ms de marge");
        o.OffsetMs.Should().Be(89_850, "la voix devient audible 850 ms apres le debut de la prise");
        o.Title.Should().Be("VT : pendant Titre");
        o.DuckDb.Should().Be(-12);
        o.DuckDownMs.Should().Be(400);
        o.DuckUpMs.Should().Be(800);
        o.GainDb.Should().Be(0);
        plan.Warnings.Should().BeEmpty();
    }

    [Fact]
    public void Offset_is_clamped_to_the_host_and_an_overflowing_voice_is_explained()
    {
        var host = Entry(1, "Court", 30_000, 28_000);
        var plan = VoiceOverlayPlanner.Build(host, Recording(10_000), hostPositionAtRecordStartMs: 25_000, 0, new VoiceOverlaySound(), Options);
        plan.Overlay.OffsetMs.Should().Be(25_000);
        plan.Warnings.Should().ContainSingle().Which.Should().Be("La voix dépasse la fin de « Court » de 7,0 s : elle continue seule sur le suivant, qui n'est pas baissé.");

        var late = VoiceOverlayPlanner.Revise(plan, host, 99_000);
        late.Overlay.OffsetMs.Should().Be(28_000, "jamais apres le depart du suivant");
        var early = VoiceOverlayPlanner.Revise(plan, host, -5_000);
        early.Overlay.OffsetMs.Should().Be(0);
        early.Warnings.Should().BeEmpty("la voix tient maintenant dans l'hote : l'avertissement de placement est recalcule");
        VoiceOverlayPlanner.OffsetRange(host).Should().Be((0, 28_000));
    }

    [Fact]
    public void Revise_keeps_trim_warnings_and_recomputes_placement_warnings()
    {
        var host = Entry(1, "Court", 30_000, 28_000);
        var plan = VoiceOverlayPlanner.Build(host, Recording(10_000, leadingMs: 6_000), 20_000, 0, new VoiceOverlaySound(), Options);
        plan.Warnings.Should().Contain(w => w.StartsWith("Silence de tête"));
        var moved = VoiceOverlayPlanner.Revise(plan, host, 1_000);
        moved.Warnings.Should().ContainSingle(w => w.StartsWith("Silence de tête"));
        moved.Warnings.Should().NotContain(w => w.StartsWith("La voix dépasse"));
    }

    [Fact]
    public void Without_host_playback_the_fallback_offset_is_used()
    {
        var host = Entry(1, "Titre", 200_000, 197_000);
        var plan = VoiceOverlayPlanner.Build(host, Recording(5_000), hostPositionAtRecordStartMs: null, fallbackOffsetMs: 90_000, new VoiceOverlaySound(-6, 100, 1_000, 3), Options);
        plan.Overlay.OffsetMs.Should().Be(90_000);
        plan.Overlay.DuckDb.Should().Be(-6);
        plan.Overlay.GainDb.Should().Be(3);
    }

    [Fact]
    public void Sound_settings_are_clamped_to_their_bounds()
    {
        var host = Entry(1, "Titre", 200_000, 197_000);
        var o = VoiceOverlayPlanner.Build(host, Recording(5_000), 1_000, 0, new VoiceOverlaySound(-60, -5, 99_000, 40), Options).Overlay;
        o.DuckDb.Should().Be(-30);
        o.DuckDownMs.Should().Be(0);
        o.DuckUpMs.Should().Be(5_000);
        o.GainDb.Should().Be(12);
        VoiceOverlayPlanner.WithSound(o, new VoiceOverlaySound(0, 400, 800, -3)).DuckDb.Should().Be(0, "0 dB : la voix passe sans baisser l'element");
    }

    [Fact]
    public void Imported_file_plays_entirely_at_the_given_offset()
    {
        var host = Entry(1, "Titre", 200_000, 197_000);
        var plan = VoiceOverlayPlanner.FromFile(host, @"C:\vt\liner.wav", 7_500, 60_000, new VoiceOverlaySound(), "Liner été");
        plan.Overlay.CueInMs.Should().Be(0);
        plan.Overlay.CueOutMs.Should().Be(7_500);
        plan.Overlay.OffsetMs.Should().Be(60_000);
        plan.Overlay.Title.Should().Be("Liner été");
        plan.Overlay.VoiceMs.Should().Be(7_500);
    }

    [Fact]
    public void Rules_validate_files_offsets_and_settings()
    {
        var ok = new VoiceOverlayDto(5, "/srv/vt/a.wav", "VT", 10_000, 100, 9_000, 30_000);
        VoiceOverlayRules.Validate(ok, 180_000).Should().BeEmpty();
        VoiceOverlayRules.Validate(ok with { OffsetMs = 200_000 }, 180_000).Should().Contain("La voix commence après la fin de l'élément.");
        VoiceOverlayRules.Validate(ok with { CueOutMs = 50 }, 180_000).Should().Contain("Le début et la fin de la voix sont incohérents.");
        VoiceOverlayRules.Validate(ok with { DuckDb = -40 }, 180_000).Should().ContainSingle().Which.Should().StartWith("La baisse");
        VoiceOverlayRules.Validate(ok with { GainDb = 20 }, 180_000).Should().ContainSingle().Which.Should().StartWith("Le gain");
        VoiceOverlayRules.Validate(ok with { FilePath = "", MediaItemId = null }, 180_000).Should().Contain("La voix n'a pas de fichier.");
        VoiceOverlayRules.CanHost(ItemKind.Music, "a.mp3").Should().BeTrue();
        VoiceOverlayRules.CanHost(ItemKind.Voicetrack, "a.wav").Should().BeFalse();
        VoiceOverlayRules.CanHost(ItemKind.Other, "command:PlayNext").Should().BeFalse();
        new VoiceDuckDto(0).IsActive.Should().BeFalse();
        new VoiceDuckDto().IsActive.Should().BeTrue();
    }

    [Fact]
    public void Playlist_overlay_survives_ids_mapping_and_cue_revisions_but_not_recycling()
    {
        var p = new Playlist();
        var host = p.Append(Entry(0, "Hôte", 180_000, 177_000));
        var overlay = new VoiceOverlayDto(9, "/srv/vt/a.wav", "VT : pendant Hôte", 10_000, 0, 10_000, 90_000);
        p.SetOverlay(host.Id, overlay).Should().BeTrue();
        p.Snapshot()[0].Overlay.Should().Be(overlay);

        var dto = PlaylistDtoMapping.ToDto(p.Snapshot()[0]);
        dto.Overlay.Should().Be(overlay);
        PlaylistDtoMapping.FromDto(dto).Overlay.Should().Be(overlay);

        // Un VT pose apres l'hote revise ses marqueurs : la voix posee, l'origine et l'heure de log restent.
        p.Mutate(list => { list[0].Origin = EntryOrigin.Log; list[0].LogHourUtc = new DateTime(2026, 10, 1, 14, 0, 0, DateTimeKind.Utc); });
        var next = p.Append(Entry(0, "Suivant", 200_000, 197_000));
        var plan = VoiceTrackPlanner.Build(p.Snapshot()[0], p.Snapshot()[1], Recording(8_000), new VoiceTrackTimeline(170_000, 4_000, 8_000), Options);
        p.InsertVoiceTrack(host.Id, plan);
        var revised = p.Snapshot()[0];
        revised.Cues.SegueMs.Should().Be(170_000);
        revised.Overlay.Should().Be(overlay);
        revised.Origin.Should().Be(EntryOrigin.Log);
        revised.LogHourUtc.Should().NotBeNull();
        p.Snapshot()[1].Origin.Should().Be(EntryOrigin.Manual, "le VT est pose par l'animateur");

        // Termine puis recycle : la copie part sans la voix (propre a cette diffusion).
        p.Mutate(list => list[0].Status = EntryStatus.Played);
        p.Recycle(host.Id)!.Overlay.Should().BeNull();
        p.SetOverlay(host.Id, overlay).Should().BeFalse("une ligne jouee ne porte plus de voix");
        p.SetOverlay(p.Snapshot().First(e => e.Kind == ItemKind.Voicetrack).Id, overlay).Should().BeFalse("pas de voix posee sur un voice track");
        p.SetOverlay(next.Id, null).Should().BeTrue();
    }

    [Fact]
    public void Voice_track_sound_settings_set_the_voice_gain_and_the_duck()
    {
        var a = Entry(1, "A", 180_000, 177_000);
        var b = Entry(2, "B", 200_000, 197_000);
        var plan = VoiceTrackPlanner.Build(a, b, Recording(8_000), new VoiceTrackTimeline(170_000, 4_000, 8_000), Options);
        var sounded = VoiceTrackPlanner.WithSound(plan, voiceGainDb: 4.5, new VoiceDuckDto(-40, 300, 900));
        sounded.VoiceTrack.Cues.GainDb.Should().Be(4.5f);
        sounded.VoiceTrack.Duck.Should().Be(new VoiceDuckDto(-30, 300, 900));
        sounded.VoiceTrack.Cues.SegueMs.Should().Be(plan.VoiceTrack.Cues.SegueMs, "le placement ne bouge pas");
        sounded.PreviousCues.Should().Be(plan.PreviousCues);
        VoiceTrackPlanner.WithSound(plan, 0, null).VoiceTrack.Duck.Should().BeNull();

        // Le reglage suit l'insertion en playlist et le recalage.
        var p = new Playlist();
        var pa = p.Append(Entry(0, "A", 180_000, 177_000));
        p.Append(Entry(0, "B", 200_000, 197_000));
        p.InsertVoiceTrack(pa.Id, sounded).Duck.Should().Be(sounded.VoiceTrack.Duck);
        VoiceTrackPlanner.Revise(sounded, a, b, new VoiceTrackTimeline(171_000, 3_000, 8_000), Options).VoiceTrack.Duck.Should().Be(sounded.VoiceTrack.Duck);
    }
}
