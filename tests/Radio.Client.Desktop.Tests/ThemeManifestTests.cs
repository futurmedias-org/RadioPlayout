using System.Text.RegularExpressions;
using Avalonia;
using Avalonia.Controls;
using Avalonia.Headless.XUnit;
using Avalonia.Media;
using FluentAssertions;
using Radio.Contracts;
using Xunit;

namespace Radio.Client.Desktop.Tests;

/// <summary>
/// Le manifeste du theme (ADR-0050, Radio.Contracts) ne peut pas deriver : chaque pinceau de Design/Tokens.axaml et de Design/FluentOverrides.axaml y figure, dans le
/// meme ordre, avec la meme valeur, et rien d'autre. Ajouter ou changer un pinceau sans toucher au manifeste fait echouer ces tests.
/// </summary>
public sealed class ThemeManifestTests
{
    private static string Root()
    {
        var dir = new DirectoryInfo(AppContext.BaseDirectory);
        while (dir is not null && !File.Exists(Path.Combine(dir.FullName, "RadioPlayout.sln"))) dir = dir.Parent;
        return dir?.FullName ?? throw new InvalidOperationException("Radio.sln introuvable au-dessus de " + AppContext.BaseDirectory);
    }

    private static string Design(string file) => File.ReadAllText(Path.Combine(Root(), "src", "Client", "Radio.Client.Desktop", "Design", file));

    /// <summary>Les pinceaux d'un dictionnaire, dans l'ordre du fichier : cle et couleur (les <c>{StaticResource Color.X}</c> resolues).</summary>
    private static List<(string Key, Color Value)> Brushes(string xaml)
    {
        var colors = Regex.Matches(xaml, "<Color x:Key=\"(?<k>[^\"]+)\">(?<v>[^<]+)</Color>").ToDictionary(m => m.Groups["k"].Value, m => m.Groups["v"].Value);
        return Regex.Matches(xaml, "<SolidColorBrush x:Key=\"(?<k>[^\"]+)\" Color=\"(?<v>[^\"]+)\"").Select(m =>
        {
            string v = m.Groups["v"].Value;
            var reference = Regex.Match(v, @"\{StaticResource (?<c>[^}]+)\}");
            return (m.Groups["k"].Value, Color.Parse(reference.Success ? colors[reference.Groups["c"].Value] : v));
        }).ToList();
    }

    private static void ShouldMatch(IReadOnlyList<(string Key, Color Value)> actual, IReadOnlyList<ThemeToken> manifest)
    {
        actual.Select(a => a.Key).Should().Equal(manifest.Select(t => t.Key), "le manifeste suit le fichier, clé pour clé et dans l'ordre");
        foreach (var ((key, value), token) in actual.Zip(manifest))
            value.Should().Be(Color.Parse(token.Origin), $"valeur d'origine de {key}");
    }

    [Fact]
    public void Tokens_file_and_manifest_are_the_same_list()
    {
        var brushes = Brushes(Design("Tokens.axaml"));
        brushes.Should().HaveCount(78, "les 72 pinceaux du système de design et les 6 de l'accent, sortis des styles pour suivre le thème");
        ShouldMatch(brushes, ThemeManifest.DesignTokens);
    }

    [Fact]
    public void Fluent_overrides_file_and_manifest_are_the_same_list()
    {
        string xaml = Design("FluentOverrides.axaml");
        var brushes = Brushes(xaml);
        brushes.Should().HaveCount(14);
        ShouldMatch(brushes, ThemeManifest.FluentTokens);
        var accents = Regex.Matches(xaml, "<Color x:Key=\"(?<k>[^\"]+)\">(?<v>[^<]+)</Color>").Select(m => (m.Groups["k"].Value, Color.Parse(m.Groups["v"].Value))).ToList();
        ShouldMatch(accents, ThemeManifest.FluentAccents);
    }

    [AvaloniaFact]
    public void Every_manifest_brush_is_a_mutable_resource_of_the_application_with_its_origin_value()
    {
        foreach (var token in ThemeManifest.Brushes)
        {
            Application.Current!.TryFindResource(token.Key, out var resource).Should().BeTrue(token.Key);
            var brush = resource.Should().BeOfType<SolidColorBrush>(token.Key).Subject;
            brush.Color.Should().Be(Color.Parse(token.Origin), token.Key);
        }
        foreach (var token in ThemeManifest.FluentAccents)
        {
            Application.Current!.TryFindResource(token.Key, out var resource).Should().BeTrue(token.Key);
            resource.Should().Be(Color.Parse(token.Origin), token.Key);
        }
    }

    [Fact]
    public void Views_never_copy_a_color_token_a_copy_would_not_follow_the_theme()
    {
        string desktop = Path.Combine(Root(), "src", "Client", "Radio.Client.Desktop");
        var copies = Directory.EnumerateFiles(desktop, "*.axaml", SearchOption.AllDirectories)
            .Where(f => !f.EndsWith("Tokens.axaml", StringComparison.Ordinal) && !f.Contains(Path.DirectorySeparatorChar + "bin" + Path.DirectorySeparatorChar) && !f.Contains(Path.DirectorySeparatorChar + "obj" + Path.DirectorySeparatorChar))
            .Where(f => File.ReadAllText(f).Contains("{StaticResource Color.", StringComparison.Ordinal))
            .ToList();
        copies.Should().BeEmpty("un pinceau refait à partir d'un Color.* ne change pas de couleur à chaud : alias du Brush.* à la place");
    }
}
