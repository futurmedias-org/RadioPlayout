namespace Radio.Client.Core;

/// <summary>
/// Dossier des reglages du poste (client.json, preferences des ecrans, cache, prises, demonstration). Par defaut
/// %LocalAppData%\RadioPlayout (macOS : ~/.local/share/RadioPlayout) ; redirige par la variable d'environnement RADIO_SETTINGS_DIR
/// ou l'option de lancement « --settings-dir &lt;dossier&gt; » (tests, essais, postes partages : rien n'est ecrit dans le profil de
/// l'utilisateur). Source unique : chaque fichier de reglage du poste se range ici.
/// </summary>
public static class ClientFolders
{
    /// <summary>Variable d'environnement qui redirige le dossier des reglages.</summary>
    public const string SettingsDirVariable = "RADIO_SETTINGS_DIR";
    /// <summary>Option de lancement : « --settings-dir D:\essai » ou « --settings-dir=D:\essai ».</summary>
    public const string SettingsDirOption = "--settings-dir";

    private static string? _override;

    /// <summary>Dossier par defaut, dans le profil de l'utilisateur.</summary>
    public static string Default => Path.Combine(Environment.GetFolderPath(Environment.SpecialFolder.LocalApplicationData), "RadioPlayout");

    /// <summary>Dossier effectif : l'option de lancement, sinon RADIO_SETTINGS_DIR, sinon le dossier par defaut.</summary>
    public static string SettingsDir => _override ?? FromEnvironment() ?? Default;

    /// <summary>Le dossier vient d'une redirection (option ou variable), pas du profil.</summary>
    public static bool IsRedirected => _override is not null || FromEnvironment() is not null;

    /// <summary>Pose le dossier pour tout le processus (option de lancement lue au demarrage).</summary>
    public static void Use(string directory) => _override = Path.GetFullPath(directory);

    /// <summary>Revient a la variable d'environnement ou au dossier par defaut (tests).</summary>
    public static void Reset() => _override = null;

    /// <summary>Valeur de RADIO_SETTINGS_DIR, null si absente ou vide.</summary>
    public static string? FromEnvironment()
        => Environment.GetEnvironmentVariable(SettingsDirVariable) is { Length: > 0 } dir ? Path.GetFullPath(dir.Trim()) : null;

    /// <summary>Dossier donne par « --settings-dir &lt;dossier&gt; » ou « --settings-dir=&lt;dossier&gt; » ; null sans option (ou option sans valeur).</summary>
    public static string? FromArguments(IReadOnlyList<string> args)
    {
        for (int i = 0; i < args.Count; i++)
        {
            string a = args[i];
            if (a.StartsWith(SettingsDirOption + "=", StringComparison.OrdinalIgnoreCase)) return Clean(a[(SettingsDirOption.Length + 1)..]);
            if (a.Equals(SettingsDirOption, StringComparison.OrdinalIgnoreCase) && i + 1 < args.Count && !args[i + 1].StartsWith("--", StringComparison.Ordinal)) return Clean(args[i + 1]);
        }
        return null;
    }

    private static string? Clean(string value) => value.Trim().Trim('"') is { Length: > 0 } v ? v : null;

    /// <summary>Un fichier du dossier des reglages (« client.json », « media-browser.json »…).</summary>
    public static string PathOf(string name) => Path.Combine(SettingsDir, name);
}
