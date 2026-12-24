using Radio.Client.Presentation.Services;

namespace Radio.Client.Desktop.Platform.Updates;

/// <summary>
/// Diagnostic du flux de mise a jour, sans fenetre ni antenne (ADR-0037) : « --update-check &lt;adresse du flux&gt; » dit si le poste est installe, sa
/// version et ce que propose le flux ; avec « --update-apply », telecharge et applique a la sortie, sans relance. Le vrai executable, le vrai Velopack :
/// ce qui sert aux essais de bout en bout, et ce qui reste utilisable sur un poste qui ne se met pas a jour. La variable RADIO_UPDATE_CHECK vaut l'option : le poste
/// qu'un installateur lance en fin d'installation ne recoit pas d'arguments, et ne doit pas ouvrir sa fenetre pendant un essai. Validation standard des certificats.
/// </summary>
internal static class UpdateProbe
{
    private const string CheckOption = "--update-check";
    private const string ApplyOption = "--update-apply";
    private const string CheckVariable = "RADIO_UPDATE_CHECK";

    /// <summary>Vrai si l'option est presente : le processus s'arrete la, avec <paramref name="exitCode"/>.</summary>
    public static bool TryRun(string[] args, out int exitCode)
    {
        exitCode = 0;
        int at = Array.FindIndex(args, a => a.Equals(CheckOption, StringComparison.OrdinalIgnoreCase));
        string? fromEnvironment = Environment.GetEnvironmentVariable(CheckVariable);
        if (at < 0 && string.IsNullOrWhiteSpace(fromEnvironment)) return false;
        string? feed = at < 0 ? fromEnvironment : at + 1 < args.Length ? args[at + 1] : null;
        if (string.IsNullOrWhiteSpace(feed) || feed.StartsWith("--", StringComparison.Ordinal))
        {
            Console.WriteLine($"{CheckOption} : adresse du flux attendue");
            exitCode = 2;
            return true;
        }
        bool apply = args.Contains(ApplyOption, StringComparer.OrdinalIgnoreCase);
        try { exitCode = RunAsync(feed, apply).GetAwaiter().GetResult(); }
        catch (Exception ex)
        {
            Console.WriteLine($"echec : {ex.GetType().Name} {ex.Message}");
            exitCode = 1;
        }
        return true;
    }

    private static async Task<int> RunAsync(string feed, bool apply)
    {
        var channel = new VelopackUpdateChannel();
        Console.WriteLine($"installe={channel.IsInstalled} version={channel.CurrentVersion} affichee={ClientVersion.Current}");
        if (!channel.IsInstalled) return 3;
        var candidate = await channel.CheckAsync(feed, CancellationToken.None);
        if (candidate is null)
        {
            Console.WriteLine("a jour");
            return 0;
        }
        Console.WriteLine($"candidat={candidate.Version}");
        if (!apply) return 0;
        await channel.DownloadAsync(candidate, _ => { }, CancellationToken.None);
        channel.ApplyAfterExit(candidate, restart: false);
        Console.WriteLine("telecharge, applique a la sortie");
        return 0;
    }
}
