using FluentAssertions;
using Microsoft.EntityFrameworkCore;
using Radio.Contracts;
using Radio.Server.Core.Encoders;
using Radio.Server.Data;
using Xunit;

namespace Radio.Server.Tests.Hosting;

/// <summary>
/// Encodeur « web » automatique vers l'Icecast maison (ADR-0049) : cree pour une station qui n'a pas de sortie vers lui, jamais en double, jamais
/// par-dessus une sortie reglee a la main ; la sortie creee ici suit l'Icecast maison tant que personne ne l'a modifiee.
/// </summary>
public sealed class HouseIcecastTests : IDisposable
{
    private readonly TestDatabase _database = new();
    private readonly int _radio;
    private static readonly HouseIcecastOptions House = new("radio-server-icecast", 8000, "secret-source", "https://flux.example.org");

    public HouseIcecastTests()
    {
        using var db = Db();
        var st = new Station { Code = "RADIO", Name = "Ma radio" };
        db.Stations.AddRange(st, new Station { Code = "AUTRE", Name = "Autre radio" });
        db.SaveChanges();
        _radio = st.Id;
    }

    public void Dispose() => _database.Dispose();

    private RadioDbContext Db() => _database.Db();

    private Task<List<EncoderProfileDto>> ProfilesAsync() => new EncoderProfileService(Db).GetAsync(_radio);

    [Fact]
    public async Task A_station_without_output_gets_a_128k_mp3_output_to_its_lowercase_mount_once()
    {
        var icecast = new HouseIcecast(Db, House);
        var (outcome, profile) = await icecast.EnsureEncoderAsync(_radio, "RADIO", "Ma radio");
        outcome.Should().Be(HouseEncoderOutcome.Created);
        profile!.Name.Should().Be("web");
        profile.Mount.Should().Be("/radio");
        profile.Host.Should().Be("radio-server-icecast");
        profile.Port.Should().Be(8000);
        profile.Password.Should().Be("secret-source");
        profile.Codec.Should().Be(StreamCodec.Mp3);
        profile.BitrateKbps.Should().Be(128);
        profile.ServerKind.Should().Be(StreamServerKind.Icecast2);
        profile.StreamName.Should().Be("Ma radio");
        profile.IsEnabled.Should().BeTrue();

        (await icecast.EnsureEncoderAsync(_radio, "RADIO", "Ma radio")).Outcome.Should().Be(HouseEncoderOutcome.AlreadyPresent);
        (await ProfilesAsync()).Should().ContainSingle("jamais en double");
        HouseIcecast.StreamUrl(House, await ProfilesAsync()).Should().Be("https://flux.example.org/radio");
        House.PublicUrlFor("RADIO").Should().Be("https://flux.example.org/radio");
    }

    [Fact]
    public async Task An_output_set_by_hand_is_never_overwritten()
    {
        // Sortie existante vers le meme Icecast (nom complet du Service), autre point de montage, autre mot de passe : rien n'est cree ni modifie.
        var manual = await new EncoderProfileService(Db).SaveAsync(new EncoderProfileDto(0, _radio, "principal", true, StreamServerKind.Icecast2,
            "radio-server-icecast.radio.svc.cluster.local", 8000, "/direct", "source", "autre-mot-de-passe", StreamCodec.Aac, 96, 48000, 2, null, null, null, null, false,
            MetadataMode.Immediate, 0, null, null, null, EncoderSignalSource.Processed));
        var (outcome, profile) = await new HouseIcecast(Db, House).EnsureEncoderAsync(_radio, "RADIO", "Ma radio");
        outcome.Should().Be(HouseEncoderOutcome.AlreadyPresent);
        profile!.Id.Should().Be(manual.Id);
        var all = await ProfilesAsync();
        all.Should().ContainSingle().Which.Should().BeEquivalentTo(manual);
        HouseIcecast.StreamUrl(House, all).Should().Be("https://flux.example.org/direct");
    }

    [Fact]
    public async Task A_new_public_address_replaces_the_old_listen_address_of_the_created_output()
    {
        var (_, created) = await new HouseIcecast(Db, new HouseIcecastOptions("radio-server-icecast", 8000, "secret-source", "http://interne.example.org:8000")).EnsureEncoderAsync(_radio, "RADIO", "Ma radio");
        created!.Url.Should().Be("http://interne.example.org:8000/radio");

        var (outcome, refreshed) = await new HouseIcecast(Db, House).EnsureEncoderAsync(_radio, "RADIO", "Ma radio");

        outcome.Should().Be(HouseEncoderOutcome.Refreshed);
        refreshed!.Url.Should().Be("https://flux.example.org/radio");
        refreshed.Should().BeEquivalentTo(created with { Url = refreshed.Url });
        (await new HouseIcecast(Db, House).EnsureEncoderAsync(_radio, "RADIO", "Ma radio")).Outcome.Should().Be(HouseEncoderOutcome.AlreadyPresent, "une seule fois");
    }

    [Fact]
    public async Task An_output_changed_by_hand_only_gets_its_old_listen_address_replaced()
    {
        var service = new EncoderProfileService(Db);
        var manual = await service.SaveAsync(new EncoderProfileDto(0, _radio, "principal", true, StreamServerKind.Icecast2, "radio-server-icecast", 8000, "/radio", "source", "autre-mot-de-passe",
            StreamCodec.Aac, 96, 48000, 2, null, null, null, "http://interne.example.org:8000/radio", false, MetadataMode.Immediate, 0, null, null, null, EncoderSignalSource.Processed));

        var (outcome, refreshed) = await new HouseIcecast(Db, House).EnsureEncoderAsync(_radio, "RADIO", "Ma radio");

        outcome.Should().Be(HouseEncoderOutcome.Refreshed);
        refreshed.Should().BeEquivalentTo(manual with { Url = "https://flux.example.org/radio" }, "ni le mot de passe, ni le format, ni rien d'autre ne bouge");
        (await new HouseIcecast(Db, House).EnsureEncoderAsync(_radio, "RADIO", "Ma radio")).Outcome.Should().Be(HouseEncoderOutcome.AlreadyPresent);
    }

    [Theory]
    [InlineData("https://radio.example.com")]
    [InlineData("https://radio.example.com/ecouter")]
    [InlineData(null)]
    public async Task A_site_typed_by_hand_is_never_replaced(string? site)
    {
        var manual = await new EncoderProfileService(Db).SaveAsync(new EncoderProfileDto(0, _radio, "principal", true, StreamServerKind.Icecast2, "radio-server-icecast", 8000, "/radio", "source", "autre-mot-de-passe",
            StreamCodec.Aac, 96, 48000, 2, null, null, null, site, false, MetadataMode.Immediate, 0, null, null, null, EncoderSignalSource.Processed));

        var (outcome, profile) = await new HouseIcecast(Db, House).EnsureEncoderAsync(_radio, "RADIO", "Ma radio");

        outcome.Should().Be(HouseEncoderOutcome.AlreadyPresent);
        profile!.Url.Should().Be(manual.Url);
    }

    [Fact]
    public void The_listen_address_is_only_for_outputs_to_this_icecast_with_a_known_public_address()
    {
        var local = new EncoderProfileDto(1, _radio, "web", true, StreamServerKind.Icecast2, "radio-server-icecast", 8000, "/radio", "source", "x", StreamCodec.Mp3, 128, 48000, 2, null, null, null, null, false,
            MetadataMode.Delayed, 8, null, null, null, EncoderSignalSource.Processed);
        House.ListenUrl(local).Should().Be("https://flux.example.org/radio");
        House.ListenUrl(local with { Host = "flux.hebergeur.example" }).Should().BeNull("une sortie vers un hebergeur garde son adresse de serveur");
        (House with { PublicUrl = null }).ListenUrl(local).Should().BeNull();
    }

    [Fact]
    public async Task An_output_to_another_server_on_the_same_mount_counts_and_a_taken_name_is_avoided()
    {
        var service = new EncoderProfileService(Db);
        await service.SaveAsync(new EncoderProfileDto(0, _radio, "web", true, StreamServerKind.Icecast2, "flux.hebergeur.example", 8000, "/autre-chose", "source", "x",
            StreamCodec.Mp3, 128, 48000, 2, null, null, null, null, false, MetadataMode.Delayed, 8, null, null, null, EncoderSignalSource.Processed));
        var (outcome, created) = await new HouseIcecast(Db, House).EnsureEncoderAsync(_radio, "RADIO", "Ma radio");
        outcome.Should().Be(HouseEncoderOutcome.Created, "la sortie existante ne vise pas l'Icecast maison");
        created!.Name.Should().Be("web-auto", "« web » est deja pris par une sortie reglee a la main");

        // Une autre station a deja une sortie externe sur son point de montage : rien n'est cree.
        int autre;
        using (var db = Db()) autre = (await db.Stations.SingleAsync(s => s.Code == "AUTRE")).Id;
        await service.SaveAsync(new EncoderProfileDto(0, autre, "externe", true, StreamServerKind.Icecast2, "flux.hebergeur.example", 8000, "/autre", "source", "x",
            StreamCodec.Mp3, 128, 48000, 2, null, null, null, null, false, MetadataMode.Delayed, 8, null, null, null, EncoderSignalSource.Processed));
        (await new HouseIcecast(Db, House).EnsureEncoderAsync(autre, "AUTRE", "Autre radio")).Outcome.Should().Be(HouseEncoderOutcome.AlreadyPresent);
        (await service.GetAsync(autre)).Should().ContainSingle();
    }

    [Fact]
    public async Task Without_source_password_nothing_is_created()
    {
        var (outcome, profile) = await new HouseIcecast(Db, House with { SourcePassword = null }).EnsureEncoderAsync(_radio, "RADIO", "Ma radio");
        outcome.Should().Be(HouseEncoderOutcome.NoPassword);
        profile.Should().BeNull();
        (await ProfilesAsync()).Should().BeEmpty();
    }

    [Fact]
    public async Task The_automatic_output_follows_the_house_icecast_until_someone_edits_it()
    {
        await new HouseIcecast(Db, House).EnsureEncoderAsync(_radio, "RADIO", "Ma radio");
        // Mot de passe source change (secret regenere) : la sortie automatique, jamais retouchee, suit.
        var rotated = House with { SourcePassword = "nouveau-secret" };
        var (outcome, profile) = await new HouseIcecast(Db, rotated).EnsureEncoderAsync(_radio, "RADIO", "Ma radio");
        outcome.Should().Be(HouseEncoderOutcome.Refreshed);
        profile!.Password.Should().Be("nouveau-secret");
        (await ProfilesAsync()).Should().ContainSingle();

        // Modifiee a la main (debit) : plus jamais touchee, meme si l'Icecast maison change encore.
        var edited = (await ProfilesAsync()).Single() with { BitrateKbps = 192 };
        await Task.Delay(20);
        await new EncoderProfileService(Db).SaveAsync(edited);
        (await new HouseIcecast(Db, House with { SourcePassword = "troisieme" }).EnsureEncoderAsync(_radio, "RADIO", "Ma radio")).Outcome.Should().Be(HouseEncoderOutcome.AlreadyPresent);
        var after = (await ProfilesAsync()).Single();
        after.Password.Should().Be("nouveau-secret");
        after.BitrateKbps.Should().Be(192);
    }

    [Fact]
    public void Options_are_read_from_the_radio_icecast_variables()
    {
        HouseIcecastOptions.FromConfig(_ => null).Should().BeNull("sans RADIO_ICECAST_HOST");
        var vars = new Dictionary<string, string?>
        {
            ["ICECAST_HOST"] = "radio-server-icecast",
            ["ICECAST_PORT"] = "8010",
            ["ICECAST_SOURCE_PASSWORD"] = "s3cret",
            ["ICECAST_PUBLIC_URL"] = "https://flux.example.org/",
        };
        var o = HouseIcecastOptions.FromConfig(k => vars.GetValueOrDefault(k))!;
        o.Host.Should().Be("radio-server-icecast");
        o.Port.Should().Be(8010);
        o.SourcePassword.Should().Be("s3cret");
        o.PublicUrl.Should().Be("https://flux.example.org", "barre finale retiree");
        o.SourceUser.Should().Be("source");
        HouseIcecastOptions.MountFor("Radio_2").Should().Be("/radio_2");
        o.ToString().Should().NotContain("s3cret", "jamais le mot de passe au journal");
    }
}
