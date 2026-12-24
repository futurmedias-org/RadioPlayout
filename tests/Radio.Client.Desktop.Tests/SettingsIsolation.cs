using System.IO;
using System.Runtime.CompilerServices;

namespace Radio.Client.Desktop.Tests.Setup;

/// <summary>
/// Aucun test n'ecrit dans le profil de l'utilisateur (%LocalAppData%\RadioPlayout) : le dossier des reglages du poste est redirige vers un
/// dossier temporaire par RADIO_SETTINGS_DIR (lu par ClientFolders, ConsoleMapping) avant le premier test, sauf si l'appelant l'a deja pose.
/// </summary>
internal static class SettingsIsolation
{
    [ModuleInitializer]
    internal static void Isolate()
    {
        if (Environment.GetEnvironmentVariable("RADIO_SETTINGS_DIR") is { Length: > 0 }) return;
        string dir = Path.Combine(Path.GetTempPath(), "radio-tests-settings", "Radio.Client.Desktop.Tests-" + Environment.ProcessId);
        Directory.CreateDirectory(dir);
        Environment.SetEnvironmentVariable("RADIO_SETTINGS_DIR", dir);
    }
}
