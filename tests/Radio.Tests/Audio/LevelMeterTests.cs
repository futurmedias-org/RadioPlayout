using FluentAssertions;
using Radio.Audio;
using Radio.Audio.Mixing;
using Xunit;

namespace Radio.Tests.Audio;

/// <summary>Vumetre de bus : crete et RMS exacts sur un signal connu, silence apres une prise muette.</summary>
public class LevelMeterTests
{
    private static readonly AudioFormat Fmt = new(48000, 2);

    private static void WriteSine(BusTap tap, double amplitudeL, double amplitudeR, int frames, double hz = 1000)
    {
        var block = new float[frames * 2];
        for (int i = 0; i < frames; i++)
        {
            double s = Math.Sin(2 * Math.PI * hz * i / Fmt.SampleRate);
            block[2 * i] = (float)(s * amplitudeL);
            block[2 * i + 1] = (float)(s * amplitudeR);
        }
        tap.Write(block, frames);
    }

    [Fact]
    public void Peak_and_rms_match_a_known_sine()
    {
        var tap = new BusTap("levels", Fmt, Fmt.SampleRate * 2 * 4);
        var now = new DateTime(2026, 9, 21, 12, 0, 0, DateTimeKind.Utc);
        var meter = new LevelMeter(tap, utcNow: () => now);
        WriteSine(tap, 0.1, 0.5, 4800); // -20 dBFS a gauche, -6 dBFS a droite, 100 ms
        meter.Tick();
        var s = meter.Snapshot;
        s.PeakLeftDbfs.Should().BeApproximately(-20, 0.5);
        s.PeakRightDbfs.Should().BeApproximately(-6.02, 0.5);
        s.RmsLeftDbfs.Should().BeApproximately(-23.01, 0.5, "RMS d'une sinusoide = crete - 3,01 dB");
        s.RmsRightDbfs.Should().BeApproximately(-9.03, 0.5);
        s.AtUtc.Should().Be(now);
    }

    [Fact]
    public void A_muted_tap_falls_back_to_silence_after_half_a_second_and_keeps_the_last_reading_before()
    {
        var tap = new BusTap("levels", Fmt, Fmt.SampleRate * 2 * 4);
        var now = new DateTime(2026, 9, 21, 12, 0, 0, DateTimeKind.Utc);
        var meter = new LevelMeter(tap, utcNow: () => now);
        WriteSine(tap, 0.25, 0.25, 2400);
        meter.Tick();
        now = now.AddMilliseconds(200);
        meter.Tick();
        meter.Snapshot.PeakLeftDbfs.Should().BeApproximately(-12.04, 0.5, "pas encore de silence declare");
        now = now.AddMilliseconds(400);
        meter.Tick();
        meter.Snapshot.PeakLeftDbfs.Should().Be(double.NegativeInfinity);
        meter.Snapshot.RmsRightDbfs.Should().Be(double.NegativeInfinity);
    }

    [Fact]
    public void Db_conversion_is_safe_for_zero_and_negative_input()
    {
        LevelMeter.Db(1).Should().Be(0);
        LevelMeter.Db(0).Should().Be(double.NegativeInfinity);
        LevelMeter.Db(-1).Should().Be(double.NegativeInfinity);
        LevelMeter.Db(0.5).Should().BeApproximately(-6.02, 0.01);
    }
}
