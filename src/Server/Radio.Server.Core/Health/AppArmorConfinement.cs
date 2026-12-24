namespace Radio.Server.Core.Health;

/// <summary>
/// Profil AppArmor empile (<c>cri-containerd.apparmor.d//&amp;unconfined</c>) : celui que containerd donne aux processus lances par
/// <c>kubectl exec</c> sur certains hotes (Ubuntu 26.04, noyau 7.0). Il interdit a un processus de signaler ses propres threads ; le
/// ramasse-miettes .NET, qui suspend les threads par signal, arrete alors le processus sans message (code 139, dotnet/runtime#136603).
/// Le processus principal du pod garde le profil simple et n'est pas touche : seules les commandes lancees a cote le sont.
/// </summary>
public static class AppArmorConfinement
{
    /// <summary>Etiquette AppArmor du processus courant, ou null (pas Linux, pas d'AppArmor, attribut illisible).</summary>
    public static string? CurrentLabel()
    {
        if (!OperatingSystem.IsLinux()) return null;
        foreach (string path in new[] { "/proc/self/attr/apparmor/current", "/proc/self/attr/current" })
        {
            try
            {
                string label = File.ReadAllText(path).Trim('\0', ' ', '\n');
                if (label.Length > 0) return label;
            }
            catch (Exception e) when (e is IOException or UnauthorizedAccessException) { }
        }
        return null;
    }

    /// <summary>Vrai pour une etiquette empilee (<c>a//&amp;b</c>, mode entre parentheses ou non).</summary>
    public static bool IsStacked(string? label) => label is not null && label.Contains("//&", StringComparison.Ordinal);
}
