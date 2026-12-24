using FluentAssertions;
using Xunit;

namespace Radio.Server.Tests.Airchecks;

/// <summary>
/// Les frontieres du stockage S3 des piges (ADR-0057), lues dans les sources : seul « run » cree le service, le logger, sa pompe, l'hote de station et le flux de secours n'en savent rien. Si l'un de ces tests tombe,
/// quelque chose vient de relier l'antenne a un service distant.
/// </summary>
public sealed class AircheckS3BoundariesTests
{
    private static string Text(params string[] parts)
    {
        var dir = new DirectoryInfo(AppContext.BaseDirectory);
        for (int i = 0; i < 10 && dir is not null; i++, dir = dir.Parent)
        {
            string candidate = Path.Combine(new[] { dir.FullName }.Concat(parts).ToArray());
            if (File.Exists(candidate)) return File.ReadAllText(candidate);
        }
        throw new FileNotFoundException(Path.Combine(parts));
    }

    private static string Directory_(params string[] parts)
    {
        var dir = new DirectoryInfo(AppContext.BaseDirectory);
        for (int i = 0; i < 10 && dir is not null; i++, dir = dir.Parent)
        {
            string candidate = Path.Combine(new[] { dir.FullName }.Concat(parts).ToArray());
            if (Directory.Exists(candidate)) return candidate;
        }
        throw new DirectoryNotFoundException(Path.Combine(parts));
    }

    [Fact]
    public void Only_the_run_command_creates_the_service()
    {
        string program = Text("src", "Server", "Radio.Server.Host", "Program.cs");
        const string creation = "new Radio.Server.Core.Airchecks.AircheckArchiveService(";
        int first = program.IndexOf(creation, StringComparison.Ordinal);
        first.Should().BeGreaterThan(0);
        program.IndexOf(creation, first + 1, StringComparison.Ordinal).Should().Be(-1, "une seule création");
        int run = program.IndexOf("case \"run\":", StringComparison.Ordinal);
        int end = program.IndexOf("default:", run, StringComparison.Ordinal);
        first.Should().BeInRange(run, end, "ni une commande ponctuelle, ni le flux de secours");
    }

    [Theory]
    [InlineData("src", "Server", "Radio.Server.Encoders", "AudioLogger.cs")]
    [InlineData("src", "Server", "Radio.Server.Encoders", "PcmPump.cs")]
    [InlineData("src", "Server", "Radio.Server.Api", "Hosting", "StationHost.cs")]
    [InlineData("src", "Server", "Radio.Server.Core", "StationPlayoutService.cs")]
    public void Nothing_on_the_air_path_knows_about_it(params string[] path)
        => Text(path).Should().NotContain("Core.Airchecks").And.NotContain("AircheckArchive").And.NotContain("Amazon").And.NotContain("S3");

    [Fact]
    public void The_fallback_stream_does_not_know_about_it()
    {
        foreach (string file in Directory.GetFiles(Directory_("src", "Server", "Radio.Server.Core", "Secours"), "*.cs"))
            File.ReadAllText(file).Should().NotContain("Airchecks", file).And.NotContain("Amazon", file);
    }

    /// <summary>La clé secrète S3 n'existe pas dans le chart : seule la clé de chiffrement peut y être référencée, par un Secret existant.</summary>
    [SkippableFact]
    public void The_chart_only_refers_to_an_existing_secret_for_the_encryption_key()
    {
        Skip.IfNot(Radio.Server.Tests.Hosting.HelmChartTests.HelmAvailable, "helm introuvable");
        Radio.Server.Tests.Hosting.HelmChartTests.Render().Should().NotContain("RADIO_SECRETS_KEY", "par défaut, le fichier secrets.key sur le volume de données");
        string output = Radio.Server.Tests.Hosting.HelmChartTests.Render("secretsKey.existingSecret=radio-secrets");
        Radio.Server.Tests.Hosting.HelmChartTests.Doc(output, "deployment.yaml").Should().Contain("name: RADIO_SECRETS_KEY").And.Contain("name: radio-secrets").And.Contain("key: secrets-key");
        // Une cle de ce nom dans les valeurs serait une invitation a y mettre le secret du service (OIDC a sa propre section, sans rapport).
        System.Text.RegularExpressions.Regex.IsMatch(Text("deploy", "helm", "radio-server", "values.yaml"), @"^\s*(s3|aircheck\w*|accessKey)\s*:", System.Text.RegularExpressions.RegexOptions.Multiline | System.Text.RegularExpressions.RegexOptions.IgnoreCase)
            .Should().BeFalse("le stockage S3 se règle dans l'administration, aucune valeur du chart ne le porte");
    }

    [Fact]
    public void The_encoders_project_stays_without_the_sdk()
        => Text("src", "Server", "Radio.Server.Encoders", "Radio.Server.Encoders.csproj").Should().NotContain("AWSSDK", "le logger n'a aucun moyen d'atteindre S3");
}
