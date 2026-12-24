using System.IO;
using System.Security.Cryptography;
using FluentAssertions;
using Radio.Client.Core;
using Radio.Client.Core.Api;
using Radio.Client.Presentation.ViewModels;
using Radio.Contracts;
using Xunit;

namespace Radio.Client.Tests;

/// <summary>
/// Le second facteur de bout en bout contre un radio-server lance a part, sur une base jetable (ignore sans RADIO_LIVE_SERVER) : le vrai ecran de connexion et le vrai client HTTP du poste, leurs DTO
/// generes face au JSON reel du serveur ; l'appli du telephone est simulee ici par le calcul RFC 6238, a partir de la cle affichee.
/// <code>
/// $env:RADIO_LIVE_SERVER = "http://127.0.0.1:18080"; $env:RADIO_LIVE_TOTP_USER = "…"; $env:RADIO_LIVE_TOTP_PASSWORD = "…"   # compte sans telephone relie
/// dotnet test tests/Radio.Client.Tests --filter FullyQualifiedName~LiveServerSecondFactorTests
/// </code>
/// </summary>
public sealed class LiveServerSecondFactorTests
{
    private static string Env(string name) => Environment.GetEnvironmentVariable(name) is { Length: > 0 } v ? v : throw new InvalidOperationException($"{name} manquant");

    private static ClientConfig Config() => new()
    {
        ServerUrl = Env("RADIO_LIVE_SERVER"),
        StoragePath = Path.Combine(Path.GetTempPath(), "radio-connect-tests", Guid.NewGuid().ToString("N"), "client.json"),
        ClientName = "essai-second-facteur",
    };

    private static ConnectViewModel Screen(ClientConfig config) => new(config) { Username = Env("RADIO_LIVE_TOTP_USER"), Password = Env("RADIO_LIVE_TOTP_PASSWORD") };

    private static byte[] FromBase32(string text)
    {
        const string alphabet = "ABCDEFGHIJKLMNOPQRSTUVWXYZ234567";
        var bytes = new List<byte>();
        int buffer = 0, bits = 0;
        foreach (char c in text)
        {
            if (c == ' ') continue;
            buffer = (buffer << 5) | alphabet.IndexOf(c);
            bits += 5;
            if (bits < 8) continue;
            bytes.Add((byte)(buffer >> (bits - 8)));
            bits -= 8;
            buffer &= (1 << bits) - 1;
        }
        return bytes.ToArray();
    }

    /// <summary>Ce que l'appli du telephone afficherait au pas donne (RFC 6238, SHA-1, 30 s, 6 chiffres).</summary>
    private static string PhoneCode(byte[] secret, long step)
    {
        var counter = BitConverter.GetBytes(step);
        if (BitConverter.IsLittleEndian) Array.Reverse(counter);
        var mac = HMACSHA1.HashData(secret, counter);
        int offset = mac[^1] & 0x0F;
        int value = ((mac[offset] & 0x7F) << 24) | (mac[offset + 1] << 16) | (mac[offset + 2] << 8) | mac[offset + 3];
        return (value % 1_000_000).ToString("D6", System.Globalization.CultureInfo.InvariantCulture);
    }

    private static long StepNow() => DateTimeOffset.UtcNow.ToUnixTimeSeconds() / 30;

    [LiveServerFact]
    public async Task The_real_screen_enrolls_on_the_real_server_then_asks_the_code_and_resumes_without_it()
    {
        // Premiere connexion : instructions, QR code, un mauvais code, le bon, les codes de secours.
        var config = Config();
        var vm = Screen(config);
        await vm.LoginCommand.ExecuteAsync(null);
        vm.Status.Should().BeEmpty();
        vm.Step.Should().Be(ConnectStep.Enroll, "ce compte n'a pas de telephone relie");
        vm.IsAuthenticated.Should().BeFalse();
        vm.QrRows.Should().NotBeEmpty();
        vm.QrRows![0].Length.Should().Be(vm.QrRows.Count);
        vm.Enrollment!.OtpAuthUri.Should().StartWith("otpauth://totp/");
        var secret = FromBase32(vm.Enrollment.Secret);

        string wrong = PhoneCode(secret, StepNow() + 5);
        vm.TotpCode = wrong;
        await vm.SubmitCodeCommand.ExecuteAsync(null);
        vm.Status.Should().Be(TotpGuide.EnrollInvalid);
        vm.Step.Should().Be(ConnectStep.Enroll);

        long firstStep = StepNow();
        vm.TotpCode = PhoneCode(secret, firstStep);
        await vm.SubmitCodeCommand.ExecuteAsync(null);
        vm.HasError.Should().BeFalse(vm.Status);
        vm.Step.Should().Be(ConnectStep.RecoveryCodes);
        var recovery = vm.RecoveryCodesText.Split('\n');
        recovery.Should().HaveCount(10);
        vm.FinishRecoveryCodesCommand.Execute(null);
        vm.IsAuthenticated.Should().BeTrue();
        string token = config.SessionToken!;
        token.Should().NotBeNullOrEmpty();

        // Reprise au demarrage du poste : le jeton conserve, sans code.
        var resumed = new ConnectViewModel(config);
        await resumed.TryResumeAsync();
        resumed.IsAuthenticated.Should().BeTrue(resumed.Status);
        resumed.Step.Should().Be(ConnectStep.Credentials);

        // Connexion suivante : le code ; le meme code est refuse (anti-rejeu), celui du pas suivant passe (tolerance).
        var second = Screen(Config());
        await second.LoginCommand.ExecuteAsync(null);
        second.Step.Should().Be(ConnectStep.Code);
        second.Password.Should().BeEmpty();
        second.TotpCode = PhoneCode(secret, firstStep);
        await second.SubmitCodeCommand.ExecuteAsync(null);
        second.Status.Should().BeOneOf(TotpGuide.CodeReplayed, TotpGuide.CodeInvalid);
        second.IsAuthenticated.Should().BeFalse();
        second.TotpCode = PhoneCode(secret, StepNow() + 1);
        await second.SubmitCodeCommand.ExecuteAsync(null);
        second.HasError.Should().BeFalse(second.Status);
        second.IsAuthenticated.Should().BeTrue();

        // Code de secours, une fois : il dit ce qu'il en reste.
        var third = Screen(Config());
        await third.LoginCommand.ExecuteAsync(null);
        third.TotpCode = recovery[0];
        await third.SubmitCodeCommand.ExecuteAsync(null);
        third.HasError.Should().BeFalse(third.Status);
        third.IsAuthenticated.Should().BeTrue();
        third.InfoText.Should().Contain("Il vous en reste 9");
        var fourth = Screen(Config());
        await fourth.LoginCommand.ExecuteAsync(null);
        fourth.TotpCode = recovery[0];
        await fourth.SubmitCodeCommand.ExecuteAsync(null);
        fourth.IsAuthenticated.Should().BeFalse("un code de secours ne sert qu'une fois");
        fourth.Status.Should().Be(TotpGuide.CodeInvalid);
    }
}
