using System.IO;
using FluentAssertions;
using Radio.Client.Core;

namespace Radio.Client.Tests;

/// <summary>
/// Une session gardee comme le fait « Rester connecté » face a un serveur anterieur a 1.23 (contrat 1.23) : le jeton porteur dans le coffre du poste (session.dat a cote de client.json),
/// plus jamais en clair dans client.json. Le dossier de la configuration est celui du test.
/// </summary>
internal static class KeptSessions
{
    public static void Keep(ClientConfig config, string bearer, string user = "julie")
    {
        config.StoragePath ??= Path.Combine(Path.GetTempPath(), "radio-connect-tests", Guid.NewGuid().ToString("N"), "client.json");
        config.StaySignedIn = true;
        SessionVault.For(config).Save(new RememberedSession(config.ServerUrl, user, null, bearer, DateTime.UtcNow)).Should().BeTrue("le coffre s'écrit dans le dossier du test");
    }

    public static RememberedSession? Kept(ClientConfig config) => SessionVault.For(config).Load();
}
