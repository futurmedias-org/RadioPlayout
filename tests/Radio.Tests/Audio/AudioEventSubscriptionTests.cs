using System.Diagnostics;
using FluentAssertions;
using Radio.Audio;
using Radio.Audio.Backends;
using Radio.Audio.Events;
using Xunit;

namespace Radio.Tests.Audio;

/// <summary>Chaque moteur a sa file d'evenements : ce que l'un lit, l'autre le recoit quand meme.</summary>
public sealed class AudioEventSubscriptionTests
{
    private static readonly AudioFormat Fmt = new(48000, 2);

    private static bool WaitFor(AudioEventSubscription subscription, AudioEventKind kind, int ms = 2000)
    {
        var sw = Stopwatch.StartNew();
        while (sw.ElapsedMilliseconds < ms)
        {
            if (subscription.Reader.TryRead(out var e)) { if (e.Kind == kind) return true; }
            else Thread.Sleep(2);
        }
        return false;
    }

    [Fact]
    public void Every_subscriber_receives_every_event_whatever_the_others_read()
    {
        using var engine = new AudioEngine(Fmt, new NullAudioBackend(), new SyntheticDecoderFactory());
        using var first = engine.SubscribeEvents();
        using var second = engine.SubscribeEvents();
        engine.OpenOutput(engine.CreateBus("b"), new AudioOutputSettings(AudioApi.Null, null, Fmt, 20));

        WaitFor(first, AudioEventKind.OutputStarted).Should().BeTrue();
        WaitFor(second, AudioEventKind.OutputStarted).Should().BeTrue("le premier abonne l'a deja lu, le second le recoit quand meme");
    }

    [Fact]
    public void A_subscriber_only_sees_what_is_published_after_it_subscribed()
    {
        using var engine = new AudioEngine(Fmt, new NullAudioBackend(), new SyntheticDecoderFactory());
        engine.OpenOutput(engine.CreateBus("b"), new AudioOutputSettings(AudioApi.Null, null, Fmt, 20));
        using var late = engine.SubscribeEvents();

        WaitFor(late, AudioEventKind.OutputStarted, 200).Should().BeFalse("un moteur neuf ne doit pas recevoir les evenements d'avant lui : les players se reutilisent");
    }

    [Fact]
    public void Disposing_a_subscription_ends_its_queue_and_leaves_the_others()
    {
        using var engine = new AudioEngine(Fmt, new NullAudioBackend(), new SyntheticDecoderFactory());
        var gone = engine.SubscribeEvents();
        using var kept = engine.SubscribeEvents();
        gone.Dispose();
        gone.Dispose();

        engine.OpenOutput(engine.CreateBus("b"), new AudioOutputSettings(AudioApi.Null, null, Fmt, 20));

        WaitFor(kept, AudioEventKind.OutputStarted).Should().BeTrue();
        gone.Reader.TryRead(out _).Should().BeFalse();
        gone.Reader.Completion.IsCompleted.Should().BeTrue();
    }

    [Fact]
    public void The_shared_stream_still_works_beside_subscribers()
    {
        using var engine = new AudioEngine(Fmt, new NullAudioBackend(), new SyntheticDecoderFactory());
        using var subscription = engine.SubscribeEvents();
        engine.OpenOutput(engine.CreateBus("b"), new AudioOutputSettings(AudioApi.Null, null, Fmt, 20));

        WaitFor(subscription, AudioEventKind.OutputStarted).Should().BeTrue();
        var sw = Stopwatch.StartNew();
        bool found = false;
        while (sw.ElapsedMilliseconds < 1000 && !found)
            if (engine.Events.TryRead(out var e) && e.Kind == AudioEventKind.OutputStarted) found = true;
        found.Should().BeTrue();
    }
}
