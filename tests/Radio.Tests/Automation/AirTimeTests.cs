using FluentAssertions;
using Radio.Automation;
using Radio.Contracts;
using Xunit;

namespace Radio.Tests.Automation;

/// <summary>Duree d'antenne effective (complement ADR-0011 du 2026-09-29) : la regle unique du depart du suivant.</summary>
public sealed class AirTimeTests
{
    private static CuePointsDto Cues(int cueIn = 0, int? cueOut = null, int? segue = null, int? fade = null) => new(cueIn, cueOut, null, null, segue, null, fade, 0);

    [Fact]
    public void Next_starts_at_the_segue_otherwise_at_the_cue_out_otherwise_at_the_end_of_the_file_never_at_a_default_mix_point()
    {
        AirTime.NextStartMs(Cues(500, 200_000, 195_000), 210_000).Should().Be(195_000);
        AirTime.NextStartMs(Cues(500, 200_000), 210_000).Should().Be(200_000, "sans segue, le suivant part au cue-out : aucun chevauchement par defaut");
        AirTime.NextStartMs(Cues(500), 210_000).Should().Be(210_000, "sans marqueur, a la fin du fichier");
        AirTime.NextStartMs(Cues(1_000, 200_000, 250_000), 210_000).Should().Be(200_000, "un segue apres le cue-out est ramene au cue-out");
        AirTime.NextStartMs(Cues(1_000, 200_000, 400), 210_000).Should().Be(1_000, "un segue avant le cue-in est ramene au cue-in");

        AirTime.LineMs(ItemKind.Music, "/m/a.flac", Cues(500, 200_000, 195_000, fade: 6_000), 210_000).Should().Be(194_500, "le fondu de sortie commence au segue et ne decale rien");
        AirTime.LineMs(ItemKind.Jingle, "/j/sur-intro.wav", Cues(0, 7_700, 300), 7_700).Should().Be(300, "jingle « sur intro » : le titre suivant part sous lui");
    }

    [Fact]
    public void Command_line_takes_no_air_time()
    {
        AirTime.LineMs(ItemKind.Command, "command:PlayNext", Cues(0, 5_000), 5_000).Should().Be(0);
        AirTime.LineMs(ItemKind.Music, "command:InsertList list=PUB15", Cues(0, 5_000), 5_000).Should().Be(0);
        PlaylistEntry.CommandEntry("PlayNext").AirLength.Should().Be(TimeSpan.Zero);
    }

    [Fact]
    public void Next_line_timing_decides_where_it_starts_after_a_line()
    {
        AirTime.NextStartAt(100_000, 180_000, EntryTiming.Normal, null).Should().Be(280_000);
        AirTime.NextStartAt(100_000, 180_000, EntryTiming.Hard, 270_000).Should().Be(270_000, "heure fixe : la ligne est coupee");
        AirTime.NextStartAt(100_000, 180_000, EntryTiming.Hard, 300_000).Should().Be(300_000, "heure fixe : trou avant elle");
        AirTime.NextStartAt(100_000, 180_000, EntryTiming.Soft, 270_000).Should().Be(280_000, "heure souple passee : au segue de la ligne");
        AirTime.NextStartAt(100_000, 180_000, EntryTiming.Soft, 300_000).Should().Be(300_000, "heure souple : jamais avant son heure");
        AirTime.NextStartAt(100_000, 180_000, EntryTiming.Hard, null).Should().Be(280_000, "sans heure, une ligne s'enchaine");

        var h = new DateTime(2026, 9, 28, 6, 0, 0, DateTimeKind.Utc);
        AirTime.NextStartAt(h, TimeSpan.FromSeconds(60), EntryTiming.Soft, h.AddSeconds(65)).Should().Be(h.AddSeconds(65));
        AirTime.NextStartAt(h, TimeSpan.FromSeconds(60), EntryTiming.Soft, h.AddSeconds(30)).Should().Be(h.AddSeconds(60));
    }

    [Fact]
    public void Effective_air_time_of_a_line_is_the_start_of_the_next_minus_its_own_start()
    {
        var h = new DateTime(2026, 9, 28, 6, 0, 0, DateTimeKind.Utc);
        var song = new PlaylistEntry { Title = "Titre", DurationMs = 200_000, Cues = Cues(0, 200_000, 194_000) };
        var normal = new PlaylistEntry { Title = "Suite", DurationMs = 180_000, Cues = Cues(0, 180_000) };
        var top = new PlaylistEntry { Title = "Top", DurationMs = 8_000, Cues = Cues(0, 8_000, null, null) with { AnchorMs = 3_000 }, Timing = EntryTiming.Hard, FixedTimeUtc = h.AddMinutes(4) };
        var soft = new PlaylistEntry { Title = "Souple", DurationMs = 8_000, Cues = Cues(0, 8_000), Timing = EntryTiming.Soft, FixedTimeUtc = h.AddMinutes(4) };

        AirTime.Effective(song, h, null).Should().Be(TimeSpan.FromMilliseconds(194_000));
        AirTime.Effective(song, h, normal).Should().Be(TimeSpan.FromMilliseconds(194_000));
        AirTime.Effective(song, h, top).Should().Be(TimeSpan.FromMinutes(4) - TimeSpan.FromSeconds(3), "le top part a son heure, ancre comprise : la ligne est coupee");
        AirTime.Effective(song, h, soft).Should().Be(TimeSpan.FromMinutes(4), "le repere souple attend son heure");
        song.AirLength.Should().Be(TimeSpan.FromMilliseconds(194_000), "PlaylistEntry mesure comme AirTime");
    }

    [Fact]
    public void Mix_editor_transition_starts_the_next_where_the_engine_will()
    {
        var prev = Cues(0, 200_000, null, 3_000);
        MixTransition.From(prev, 210_000, 3_000, Cues(0, 180_000), 180_000).PrevSegueMs.Should().Be(AirTime.NextStartMs(prev, 210_000));
    }
}
