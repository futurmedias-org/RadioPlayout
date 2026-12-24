using FluentAssertions;
using Microsoft.EntityFrameworkCore;
using Radio.Contracts;
using Radio.Server.Core.Encoders;
using Radio.Server.Data;
using Radio.Server.Encoders;
using Xunit;

namespace Radio.Server.Tests.Encoders;

/// <summary>
/// Profils d'encodeurs sur SQLite : options de la ligne de commande (« encoder add »), validation, aller-retour en base du codec FLAC
/// et du mount public des titres (ADR-0040).
/// </summary>
public sealed class EncoderProfileServiceTests : IDisposable
{
    private readonly TestDatabase _database = new();
    private readonly DbContextOptions<RadioDbContext> _options;
    private readonly int _stationId;

    public EncoderProfileServiceTests()
    {
        _options = _database.Options;
        using var db = Db();
        db.Database.EnsureCreated();
        var st = new Station { Code = "RADIO", Name = "Ma radio", TimeZone = "Europe/Paris" };
        db.Stations.Add(st);
        db.SaveChanges();
        _stationId = st.Id;
    }

    public void Dispose() => _database.Dispose();

    private RadioDbContext Db() => new(_options);

    /// <summary>Options telles que les produit l'analyseur de la ligne de commande (cles insensibles a la casse).</summary>
    private static Dictionary<string, string> Opts(params string[] pairs)
    {
        var d = new Dictionary<string, string>(StringComparer.OrdinalIgnoreCase);
        for (int i = 0; i < pairs.Length; i += 2) d[pairs[i]] = pairs[i + 1];
        return d;
    }

    [Fact]
    public async Task Encoder_add_with_codec_flac_round_trips_through_storage_with_the_public_mount_for_titles()
    {
        // radio-server encoder add RADIO stereotool-in --host 127.0.0.1 --port 8000 --mount /live-in --codec flac --password secret --metadata-mount live
        var svc = new EncoderProfileService(Db);
        var dto = EncoderProfileService.FromOptions(_stationId, "Ma radio", "stereotool-in",
            Opts("host", "127.0.0.1", "port", "8000", "mount", "/live-in", "codec", "flac", "password", "secret", "metadata-mount", "live"), existing: null);
        dto.Codec.Should().Be(StreamCodec.Flac);
        dto.MetadataMode.Should().Be(MetadataMode.Delayed, "mode par defaut");
        var saved = await svc.SaveAsync(dto);
        saved.Id.Should().BeGreaterThan(0);
        saved.MetadataMount.Should().Be("/live", "barre oblique ajoutee comme pour le mount");

        var stored = (await svc.GetAsync(_stationId)).Should().ContainSingle().Subject;
        stored.Should().BeEquivalentTo(saved);
        stored.Codec.Should().Be(StreamCodec.Flac);
        stored.Mount.Should().Be("/live-in");
        stored.MetadataMount.Should().Be("/live");
        stored.StreamName.Should().Be("Ma radio", "nom de la station par defaut");
        FfmpegStreamEncoder.Describe(stored.Codec, stored.BitrateKbps).Should().Be("FLAC sans perte");

        // Modification : les options absentes gardent leurs valeurs ; « --metadata-mount - » efface le mount des titres (alors --metadata off obligatoire en FLAC).
        var again = EncoderProfileService.FromOptions(_stationId, "Ma radio", "stereotool-in", Opts("metadata-mount", "-", "metadata", "off"), existing: stored);
        again.Id.Should().Be(stored.Id);
        again.Codec.Should().Be(StreamCodec.Flac);
        again.Host.Should().Be("127.0.0.1");
        again.Password.Should().Be("secret");
        again.MetadataMount.Should().BeNull();
        var saved2 = await svc.SaveAsync(again);
        saved2.MetadataMode.Should().Be(MetadataMode.Off);
        (await svc.GetAsync(_stationId)).Should().ContainSingle().Which.Should().BeEquivalentTo(saved2);
    }

    [Fact]
    public void Validation_refuses_flac_without_a_public_mount_unknown_codecs_and_shoutcast_combinations()
    {
        var flacNoMount = EncoderProfileService.FromOptions(_stationId, "Ma radio", "in", Opts("host", "127.0.0.1", "mount", "/live-in", "codec", "flac", "password", "x"), null);
        var act = () => EncoderProfileService.Validate(flacNoMount);
        act.Should().Throw<ArgumentException>().WithMessage("*FLAC*--metadata-mount*");

        var flacOff = flacNoMount with { MetadataMode = MetadataMode.Off };
        var ok = () => EncoderProfileService.Validate(flacOff);
        ok.Should().NotThrow("sans titres, un flux FLAC n'a pas besoin de mount public");

        var unknown = () => EncoderProfileService.FromOptions(_stationId, "Ma radio", "in", Opts("codec", "wav"), null);
        unknown.Should().Throw<ArgumentException>().WithMessage("*wav*mp3, aac, opus ou flac*");
        var numeric = () => EncoderProfileService.FromOptions(_stationId, "Ma radio", "in", Opts("codec", "3"), null);
        numeric.Should().Throw<ArgumentException>("un numero d'enum n'est pas un nom de codec");
        var badMode = () => EncoderProfileService.FromOptions(_stationId, "Ma radio", "in", Opts("metadata", "later"), null);
        badMode.Should().Throw<ArgumentException>().WithMessage("*off, immediate ou delayed*");

        var shoutFlac = EncoderProfileService.FromOptions(_stationId, "Ma radio", "sc", Opts("kind", "shoutcast", "host", "h", "codec", "flac", "password", "x", "metadata", "off"), null);
        var sc = () => EncoderProfileService.Validate(shoutFlac);
        sc.Should().Throw<ArgumentException>().WithMessage("*SHOUTcast*");
        var shoutMount = EncoderProfileService.FromOptions(_stationId, "Ma radio", "sc", Opts("kind", "shoutcast", "host", "h", "password", "x", "metadata-mount", "/live"), null);
        var sm = () => EncoderProfileService.Validate(shoutMount);
        sm.Should().Throw<ArgumentException>().WithMessage("*--metadata-mount*Icecast*");
    }

    /// <summary>ADR-0041 : --source traite|brut va jusqu'a la base et revient ; une option absente garde le signal deja enregistre ; mot inconnu refuse.</summary>
    [Fact]
    public async Task Encoder_signal_source_round_trips_and_defaults_to_processed()
    {
        var service = new EncoderProfileService(Db);
        var dry = EncoderProfileService.FromOptions(_stationId, "Ma radio", "controle", Opts("host", "127.0.0.1", "mount", "/brut", "password", "x", "source", "brut"), null);
        dry.SignalSource.Should().Be(EncoderSignalSource.Dry);
        var stored = await service.SaveAsync(dry);
        (await service.GetAsync(_stationId)).Single().SignalSource.Should().Be(EncoderSignalSource.Dry);
        EncoderProfileService.FromOptions(_stationId, "Ma radio", "controle", Opts("bitrate", "96"), stored).SignalSource.Should().Be(EncoderSignalSource.Dry, "option absente : signal garde");
        EncoderProfileService.FromOptions(_stationId, "Ma radio", "controle", Opts("source", "traité"), stored).SignalSource.Should().Be(EncoderSignalSource.Processed);
        EncoderProfileService.FromOptions(_stationId, "Ma radio", "neuf", Opts("host", "h"), null).SignalSource.Should().Be(EncoderSignalSource.Processed, "traite par defaut");
        var bad = () => EncoderProfileService.FromOptions(_stationId, "Ma radio", "x", Opts("source", "mixte"), null);
        bad.Should().Throw<ArgumentException>().WithMessage("*traité ou brut*");
        Radio.Server.Core.Encoders.StereoToolService.ParseHint("abc:2400", "abc").Should().Be(2400);
        Radio.Server.Core.Encoders.StereoToolService.ParseHint("abc:2400", "def").Should().BeNull("latence d'un autre preset");
        // Complement ADR-0041 du 2026-10-03 : la derniere latence calibree vaut pour un preset ET un -l (la faible latence change le retard).
        string key = Radio.Server.Core.Encoders.StereoToolService.HintKey("abc", 0);
        key.Should().Be("abc/l0");
        Radio.Server.Core.Encoders.StereoToolService.ParseHint($"{key}:2400", key).Should().Be(2400);
        Radio.Server.Core.Encoders.StereoToolService.ParseHint($"{key}:2400", Radio.Server.Core.Encoders.StereoToolService.HintKey("abc", 2048)).Should().BeNull("autre -l");
        Radio.Server.Core.Encoders.StereoToolService.ParseHint("abc:2400", key).Should().BeNull("valeur d'avant le complement (sans -l) : ignoree");
    }
}
