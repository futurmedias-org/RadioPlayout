using FluentAssertions;
using Radio.Audio;
using Radio.Audio.Backends;
using Radio.Audio.Decoding;
using Radio.Automation;
using Radio.Client.Core;
using Radio.Client.Presentation.Services;
using Radio.Contracts;
using Xunit;

namespace Radio.Client.Desktop.Tests;

/// <summary>
/// Studio local : <see cref="LocalAirController"/> applique la regle partagee au moteur d'automation reel du poste. Le titre a
/// l'antenne enchaine dans moins de 20 s : son suivant ne se retire ni ne se deplace plus ; une ligne qui part dans plus de 20 s se retire.
/// </summary>
public sealed class LocalAirGuardTests : IDisposable
{
    private static readonly AudioFormat Fmt = new(8000, 2);
    private readonly AudioEngine _audio;
    private readonly Radio.Audio.Mixing.MixBus _bus;
    private readonly string _dir = Path.Combine(Path.GetTempPath(), "radio-local-guard-tests", Guid.NewGuid().ToString("N"));

    public LocalAirGuardTests()
    {
        _audio = new AudioEngine(Fmt, new NullAudioBackend(), new SilenceDecoders(), new AudioEngineOptions(PlayerRingSeconds: 1));
        _bus = _audio.CreateBus("ON AIR");
        _audio.OpenOutput(_bus, new AudioOutputSettings(AudioApi.Null, null, Fmt, 10));
    }

    public void Dispose()
    {
        _audio.Dispose();
        try { Directory.Delete(_dir, true); } catch (Exception) { }
    }

    /// <summary>« silence:N » : N frames de silence (le moteur n'a pas besoin d'un vrai fichier).</summary>
    internal sealed class SilenceDecoders : IAudioDecoderFactory
    {
        public bool Supports(string path) => true;
        public IAudioDecoder Open(string path, AudioFormat target) => new Silence(target, long.Parse(path.Split(':')[1], System.Globalization.CultureInfo.InvariantCulture));

        private sealed class Silence : IAudioDecoder
        {
            private readonly long _total;
            private long _left;
            public Silence(AudioFormat format, long frames) { Format = format; _total = _left = frames; }
            public AudioFormat Format { get; }
            public TimeSpan? TotalDuration => TimeSpan.FromSeconds(_total / (double)Format.SampleRate);
            public void Seek(TimeSpan position) => _left = Math.Max(0, _total - Format.FramesFromDuration(position));
            public int Read(Span<float> interleaved, int frames)
            {
                int n = (int)Math.Min(frames, _left);
                interleaved[..(n * Format.Channels)].Clear();
                _left -= n;
                return n;
            }
            public void Dispose() { }
        }
    }

    /// <summary>Serveur bouchonne : accorde l'antenne au studio, etat vide en AUTO.</summary>
    internal sealed class GrantingLink : IStationLink
    {
        private static readonly AirLockDto Held = new(1, LockHolderKind.Client, "poste-test", "Studio test", DateTime.UtcNow.AddMinutes(5), false);
        public Task<StationStateDto> GetStateAsync(CancellationToken ct = default)
            => Task.FromResult(new StationStateDto(1, "RADIO", DateTime.UtcNow, Held, 0, false, Array.Empty<PlaylistEntryDto>(), null, 0, 0, 0, Array.Empty<string>()));
        public Task<HeartbeatResponse> HeartbeatAsync(HeartbeatRequest request, CancellationToken ct = default) => Task.FromResult(new HeartbeatResponse(true, DateTime.UtcNow, Held, true, null));
        public Task<LockResult> RequestControlAsync(string clientId, string clientName, bool force, CancellationToken ct = default) => Task.FromResult(new LockResult(true, Held, Guid.NewGuid(), null));
        public Task<bool> ReleaseControlAsync(string clientId, Guid token, CancellationToken ct = default) => Task.FromResult(true);
        public Task<int> PushAsRunAsync(IReadOnlyList<AsRunDto> items, CancellationToken ct = default) => Task.FromResult(items.Count);
    }

    private static PlaylistEntry Line(string title, int seconds) => new() { Title = title, Kind = ItemKind.Music, FilePath = $"silence:{seconds * 8000}", DurationMs = seconds * 1000 };

    [Fact]
    public async Task Studio_local_refuses_to_remove_the_line_leaving_within_20_s_and_removes_one_further_away()
    {
        await using var session = new ClientSession(new GrantingLink(), new ClientSessionOptions("poste-test", "Studio test", 1, Path.Combine(_dir, "cache"), Path.Combine(_dir, "asrun.jsonl"),
            Automation: new AutomationOptions(CheckFilesExist: false)), _audio, _bus);
        (await session.TakeAirAsync()).Granted.Should().BeTrue();
        var engine = session.LocalEngine!;
        engine.Mode.Should().Be(Radio.Automation.PlayoutMode.Auto);
        // Six titres de 25 s : quel que soit celui a l'antenne (une machine chargee peut en sauter un), son suivant part dans moins de 20 s des
        // que le reste passe sous 18 s, et le suivant du suivant jamais avant 25 s.
        for (int n = 1; n <= 6; n++) engine.Playlist.Insert(int.MaxValue, Line($"Titre {n}", 25));
        var ids = engine.Playlist.Snapshot().Select(e => e.Id).ToArray();

        // Le titre part (geste direct sur le moteur : le verrou de transport du controleur n'est pas le sujet ici).
        engine.PlayNext();
        for (int i = 0; i < 2000 && !(engine.Current is not null && engine.CurrentRemaining < TimeSpan.FromSeconds(18)); i++) await Task.Delay(20);
        engine.Current.Should().NotBeNull();
        engine.CurrentRemaining.Should().BeLessThan(TimeSpan.FromSeconds(18));
        int k = Array.IndexOf(ids, engine.Current!.Id);
        k.Should().BeLessThan(3, "il reste au moins trois titres apres celui a l'antenne");
        long next = ids[k + 1], far = ids[k + 2], last = ids[k + 3];
        string nextTitle = $"Titre {k + 2}";

        var air = new LocalAirController(session);
        (await air.RemoveAsync(next)).Should().Contain(nextTitle).And.Contain("moins de 20 secondes", "le suivant enchaine dans moins de 20 s");
        (await air.MoveAsync(next, k + 3)).Should().Contain("moins de 20 secondes");
        (await air.MoveAsync(last, k + 1)).Should().Contain("plus rien ne peut passer avant lui", "rien ne passe devant la ligne qui part");
        engine.Playlist.Snapshot().Select(e => e.Id).Should().Equal(ids, "rien n'a bouge");

        (await air.RemoveAsync(far)).Should().BeNull("une ligne qui part dans plus de 20 s se retire");
        engine.Playlist.Snapshot().Select(e => e.Id).Should().NotContain(far).And.Contain(next);

        // Insertion demandee devant la ligne qui part : jamais refusee, recalee juste apres elle, et le recalage se dit.
        air.EntryFactory = _ => Task.FromResult<PlaylistEntry?>(Line("Insérée", 60));
        (await air.InsertAtAsync(42, k + 1)).Should().BeNull("une insertion n'est jamais refusee");
        air.LastNotice.Should().Contain(nextTitle).And.Contain("moins de 20 secondes");
        var titles = engine.Playlist.Snapshot().Select(e => e.Title).ToList();
        titles.IndexOf("Insérée").Should().Be(titles.IndexOf(nextTitle) + 1, "juste apres la ligne qui part, jamais devant");
    }

    [Fact]
    public async Task Studio_local_recycling_never_puts_the_copy_before_the_line_leaving_within_20_s()
    {
        await using var session = new ClientSession(new GrantingLink(), new ClientSessionOptions("poste-test", "Studio test", 1, Path.Combine(_dir, "cache"), Path.Combine(_dir, "asrun.jsonl"),
            Automation: new AutomationOptions(CheckFilesExist: false)), _audio, _bus);
        (await session.TakeAirAsync()).Granted.Should().BeTrue();
        var engine = session.LocalEngine!;
        // Une ligne deja jouee en tete, puis six titres de 25 s (meme raisonnement que le test precedent pour le suivant qui part).
        var old = engine.Playlist.Insert(0, new PlaylistEntry { Title = "Ancien", Kind = ItemKind.Music, FilePath = "silence:8000", DurationMs = 1000, Status = EntryStatus.Played });
        for (int n = 1; n <= 6; n++) engine.Playlist.Insert(int.MaxValue, Line($"Titre {n}", 25));

        engine.PlayNext();
        for (int i = 0; i < 2000 && !(engine.Current is not null && engine.CurrentRemaining < TimeSpan.FromSeconds(18)); i++) await Task.Delay(20);
        engine.Current.Should().NotBeNull();
        engine.CurrentRemaining.Should().BeLessThan(TimeSpan.FromSeconds(18));
        var before = engine.Playlist.Snapshot().ToList();
        int k = before.FindIndex(e => e.Id == engine.Current!.Id);
        k.Should().BeLessThan(5, "il reste au moins deux titres apres celui a l'antenne");
        string nextTitle = before[k + 1].Title;

        var air = new LocalAirController(session);
        (await air.RecycleAsync(old.Id)).Should().BeNull("un recyclage n'est jamais refuse pour une ligne jouee");
        air.LastNotice.Should().Contain(nextTitle).And.Contain("moins de 20 secondes", "le recalage se dit");
        var titles = engine.Playlist.Snapshot().Select(e => e.Title).ToList();
        titles.LastIndexOf("Ancien").Should().Be(titles.IndexOf(nextTitle) + 1, "la copie passe juste apres la ligne qui part, jamais devant");
        titles.Count(t => t == "Ancien").Should().Be(2, "l'original garde son historique");

        (await air.RecycleAsync(before[k + 2].Id)).Should().Be("Seul un élément déjà joué peut être recyclé.");
    }
}
