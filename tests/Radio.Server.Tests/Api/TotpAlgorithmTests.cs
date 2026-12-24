using System.Text;
using FluentAssertions;
using Radio.Contracts;
using Radio.Server.Api.Security;
using Xunit;

namespace Radio.Server.Tests.Api;

/// <summary>L'algorithme seul (ADR-0056) : vecteurs de la RFC 6238, base32 de la RFC 4648, tolerance, adresse otpauth, matrice du QR code, codes de secours, valeurs de RADIO_TOTP.</summary>
public sealed class TotpAlgorithmTests
{
    private static readonly byte[] RfcSecret = Encoding.ASCII.GetBytes("12345678901234567890");

    private static DateTime Utc(long unixSeconds) => DateTimeOffset.FromUnixTimeSeconds(unixSeconds).UtcDateTime;

    // RFC 6238, annexe B, lignes SHA-1 (8 chiffres).
    [Theory]
    [InlineData(59L, "94287082")]
    [InlineData(1111111109L, "07081804")]
    [InlineData(1111111111L, "14050471")]
    [InlineData(1234567890L, "89005924")]
    [InlineData(2000000000L, "69279037")]
    [InlineData(20000000000L, "65353130")]
    public void Matches_the_rfc_6238_vectors(long unix, string expected)
    {
        long step = Totp.StepAt(Utc(unix));
        Totp.Code(RfcSecret, step, digits: 8).Should().Be(expected);
        // Six chiffres : les six derniers du meme calcul.
        Totp.Code(RfcSecret, step).Should().Be(expected[2..]);
    }

    // RFC 4226, annexe D : la troncature, sans le temps.
    [Theory]
    [InlineData(0L, "755224")]
    [InlineData(1L, "287082")]
    [InlineData(9L, "520489")]
    public void Matches_the_rfc_4226_vectors(long counter, string expected) => Totp.Code(RfcSecret, counter).Should().Be(expected);

    [Fact]
    public void A_code_is_accepted_one_step_each_side_and_no_further()
    {
        var now = Utc(1_700_000_000);
        long step = Totp.StepAt(now);
        foreach (int offset in new[] { -1, 0, 1 })
            Totp.Match(RfcSecret, Totp.Code(RfcSecret, step + offset), now).Should().Be(step + offset);
        foreach (int offset in new[] { -3, -2, 2, 3 })
            Totp.Match(RfcSecret, Totp.Code(RfcSecret, step + offset), now).Should().BeNull();
    }

    [Theory]
    [InlineData("")]
    [InlineData("12345")]
    [InlineData("1234567")]
    [InlineData("12345a")]
    [InlineData("١٢٣٤٥٦")] // chiffres arabes-indiens : char.IsDigit dirait oui
    public void Anything_but_six_ascii_digits_never_matches(string code)
        => Totp.Match(RfcSecret, code, Utc(1_700_000_000)).Should().BeNull();

    // RFC 4648, paragraphe 10, sans bourrage.
    [Theory]
    [InlineData("", "")]
    [InlineData("f", "MY")]
    [InlineData("fo", "MZXQ")]
    [InlineData("foo", "MZXW6")]
    [InlineData("foob", "MZXW6YQ")]
    [InlineData("fooba", "MZXW6YTB")]
    [InlineData("foobar", "MZXW6YTBOI")]
    public void Base32_follows_rfc_4648(string text, string expected)
    {
        Totp.ToBase32(Encoding.ASCII.GetBytes(text)).Should().Be(expected);
        Totp.FromBase32(expected).Should().Equal(Encoding.ASCII.GetBytes(text));
    }

    [Fact]
    public void Base32_round_trips_and_reads_what_a_person_recopied()
    {
        var secret = Totp.NewSecret();
        secret.Should().HaveCount(Totp.SecretBytes);
        string key = Totp.ToBase32(secret);
        Totp.FromBase32(key).Should().Equal(secret);
        Totp.FromBase32(Totp.GroupKey(key).ToLowerInvariant()).Should().Equal(secret);
    }

    [Fact]
    public void Otpauth_uri_names_the_issuer_and_escapes_the_account()
    {
        string uri = Totp.OtpAuthUri("julie martin", "ABCDEF");
        uri.Should().Be("otpauth://totp/Radio%20Playout:julie%20martin?secret=ABCDEF&issuer=Radio%20Playout");
    }

    [Fact]
    public void Qr_matrix_is_square_without_margin_and_has_its_finder_patterns()
    {
        var rows = Totp.QrRows(Totp.OtpAuthUri("julie", Totp.ToBase32(new byte[20])));
        int size = rows.Count;
        ((size - 17) % 4).Should().Be(0, "une version de QR code a 17 + 4 v modules de cote");
        rows.Should().OnlyContain(r => r.Length == size && r.All(c => c == '0' || c == '1'));
        string[] finder = { "1111111", "1000001", "1011101", "1011101", "1011101", "1000001", "1111111" };
        for (int y = 0; y < 7; y++)
        {
            rows[y][..7].Should().Be(finder[y], "repere en haut a gauche");
            rows[y][(size - 7)..].Should().Be(finder[y], "repere en haut a droite");
            rows[size - 7 + y][..7].Should().Be(finder[y], "repere en bas a gauche");
        }
    }

    [Fact]
    public void Recovery_codes_are_distinct_long_enough_and_tolerate_how_people_type_them()
    {
        var codes = RecoveryCodes.New();
        codes.Should().HaveCount(RecoveryCodes.Count).And.OnlyHaveUniqueItems();
        codes.Should().OnlyContain(c => c.Length == 19 && c.Count(ch => ch == '-') == 3);
        string code = codes[0];
        string canonical = RecoveryCodes.Normalize(code);
        RecoveryCodes.LooksLikeRecoveryCode(canonical).Should().BeTrue();
        RecoveryCodes.Normalize(code.ToLowerInvariant()).Should().Be(canonical);
        RecoveryCodes.Normalize(code.Replace("-", " ")).Should().Be(canonical);
        // Le papier ne distingue pas 0 et O, 1 et I ou L.
        RecoveryCodes.Normalize("O1IL").Should().Be("0111");
        RecoveryCodes.Hash(1, canonical).Should().NotBe(RecoveryCodes.Hash(2, canonical), "l'empreinte depend du compte");
        RecoveryCodes.Hash(1, canonical).Should().NotContain(canonical);
    }

    [Theory]
    [InlineData(null, true)]
    [InlineData("", true)]
    [InlineData("on", true)]
    [InlineData(" ON ", true)]
    [InlineData("off", false)]
    [InlineData("OFF", false)]
    public void Radio_totp_reads_on_and_off(string? value, bool expected) => TotpService.ParseRequired(value).Should().Be(expected);

    [Theory]
    [InlineData("0")]
    [InlineData("false")]
    [InlineData("desactive")]
    public void Radio_totp_refuses_anything_else_instead_of_guessing(string value)
    {
        var act = () => TotpService.ParseRequired(value);
        act.Should().Throw<ArgumentException>().WithMessage("*RADIO_TOTP*");
    }

    [Theory]
    [InlineData(null, false)]
    [InlineData("", false)]
    [InlineData("1", false)]
    [InlineData("1.19", false)]
    [InlineData("1.abc", false)]
    [InlineData("1.20", true)]
    [InlineData("1.21", true)]
    [InlineData("2.0", true)]
    public void Only_a_client_announcing_1_20_understands_the_second_step(string? header, bool expected) => TotpService.ClientUnderstands(header).Should().Be(expected);

    [Fact]
    public void The_contract_keeps_the_format_read_by_the_installer_packager()
    {
        ContractVersion.Full.Should().Be("1.39");
        // tools/pack-installer.sh lit Media.cs avec sed : « const int Major = N; » et « const int Minor = N; », premier resultat de chacun.
        var dir = new DirectoryInfo(AppContext.BaseDirectory);
        while (dir is not null && !File.Exists(Path.Combine(dir.FullName, "src", "Shared", "Radio.Contracts", "Media.cs"))) dir = dir.Parent;
        dir.Should().NotBeNull();
        string source = File.ReadAllText(Path.Combine(dir!.FullName, "src", "Shared", "Radio.Contracts", "Media.cs"));
        System.Text.RegularExpressions.Regex.Matches(source, @"const int Major = ([0-9]*);").Select(m => m.Groups[1].Value).Should().Equal("1");
        System.Text.RegularExpressions.Regex.Matches(source, @"const int Minor = ([0-9]*);").Select(m => m.Groups[1].Value).Should().Equal("39");
    }
}
