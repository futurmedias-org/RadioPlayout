using System.Text.RegularExpressions;
using Avalonia.Headless.XUnit;
using Avalonia.Media;
using FluentAssertions;
using Xunit;

namespace Radio.Client.Desktop.Tests;

/// <summary>Chaque icone du jeu embarque (Design/Icons.axaml, genere depuis Lucide) se lit comme geometrie Avalonia.</summary>
public sealed class IconTests
{
    public static string IconsFile([System.Runtime.CompilerServices.CallerFilePath] string here = "")
        => Path.GetFullPath(Path.Combine(Path.GetDirectoryName(here)!, "..", "..", "src", "Client", "Radio.Client.Desktop", "Design", "Icons.axaml"));

    [AvaloniaFact]
    public void Every_icon_path_parses()
    {
        var text = File.ReadAllText(IconsFile());
        var failures = new List<string>();
        var matches = Regex.Matches(text, "<StreamGeometry x:Key=\"(?<k>[^\"]+)\">(?<d>[^<]+)</StreamGeometry>");
        matches.Count.Should().BeGreaterThan(80);
        foreach (Match m in matches)
        {
            try { StreamGeometry.Parse(m.Groups["d"].Value); }
            catch (Exception ex) { failures.Add($"{m.Groups["k"].Value} : {ex.Message} — {m.Groups["d"].Value}"); }
        }
        failures.Should().BeEmpty();
    }
}
