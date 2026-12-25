using System.Net;
using Microsoft.Extensions.Logging.Abstractions;
using Radio.Client.Core;
using Radio.Client.Core.Api;
using Radio.Contracts;
using Radio.Server.Api;
using Radio.Server.Api.Security;
using Radio.Server.Core.Security;
using Radio.Server.Data;

/// <summary>
/// Le vrai client C# (<see cref="ApiClient"/>) contre un serveur : <c>client &lt;http&gt; &lt;https&gt;</c>, ou <c>client self</c> pour le serveur C# lui-même. Attend les comptes « julie »
/// (motdepasse1) et « admin » (motdepasse2), la station DEMO et la double authentification.
/// </summary>
internal static class ClientRun
{
    public static async Task<int> RunAsync(string[] args)
    {
        if (args[0] != "self") return await AgainstAsync(new Uri(args[0]), new Uri(args[1]));
        using var db = new TempDb();
        using (var ctx = db.Db())
        {
            ctx.Stations.Add(new Station { Code = "DEMO", Name = "Radio de démonstration" });
            await ctx.SaveChangesAsync();
        }
        var users = new UserService(db.Db);
        await users.UpsertAsync(new UserUpsertRequest("julie", "Julie", "motdepasse1", UserRole.Host, true, new[] { "DEMO" }));
        await users.UpsertAsync(new UserUpsertRequest("admin", "Admin", "motdepasse2", UserRole.Admin, true, null));
        await using var api = await ApiServer.StartAsync(new ApiOptions("127.0.0.1", 0, Tls: "auto", TlsPort: 0, TlsDirectory: Path.Combine(db.Dir, "tls"), Totp: true, TotpReverify: TimeSpan.FromHours(2)),
            new ApiContext { Db = db.Db, VoiceTrackRoot = Path.Combine(db.Dir, "vt"), ServerVersion = "test", Secrets = ServerSecretBox.FromKey(Scenario.SecretsKey) }, NullLoggerFactory.Instance);
        return await AgainstAsync(api.BaseAddress, api.HttpsAddress!);
    }

    private static async Task<int> AgainstAsync(Uri http, Uri https)
    {
        int failures = 0;
        void Check(string name, bool ok)
        {
            Console.WriteLine((ok ? "ok    " : "ECHEC ") + name);
            if (!ok) failures++;
        }
        async Task<ApiException?> Refused(Func<Task> run)
        {
            try { await run(); return null; }
            catch (ApiException e) { return e; }
        }
        static string Code(string secret) => Totp.Code(Totp.FromBase32(secret), Totp.StepAt(DateTime.UtcNow));

        string config = Path.Combine(Directory.CreateTempSubdirectory("reference-client-").FullName, "client.json");
        var policy = new ServerCertificatePolicy(new ClientConfig(), persist: () => { });
        using var c = new ApiClient(http);
        var version = await c.VersionAsync();
        Check("version", version.Contract == ContractVersion.Full && version.Stations.Contains("DEMO"));
        var health = await c.HealthAsync();
        Check("santé et TLS annoncé", health.Status == "Ok" && health.Tls is { SelfSigned: true } tls && tls.Port == https.Port);

        policy.Expect(https.Host, https.Port, health.Tls!.FingerprintSha256);
        using var s = new ApiClient(https, certificates: policy);
        Check("mauvais mot de passe", await Refused(() => s.LoginAsync("julie", "faux", "poste")) is { IsUnauthorized: true });
        var first = await Refused(() => s.LoginAsync("julie", "motdepasse1", "poste", remember: true));
        Check("téléphone à relier", first is { IsSecondFactorRequired: true, Code: ApiErrorCodes.TotpEnrollmentRequired });
        var enrollment = await s.BeginTotpEnrollmentAsync(first!.Error!.Challenge!);
        Check("clé et image", enrollment.QrRows.Count > 20 && enrollment.OtpAuthUri.StartsWith("otpauth://totp/"));
        Check("mauvais code", await Refused(() => s.ConfirmTotpEnrollmentAsync(first.Error.Challenge!, "abc", "poste")) is { Code: ApiErrorCodes.TotpInvalid });
        var confirmed = await s.ConfirmTotpEnrollmentAsync(first.Error.Challenge!, Code(enrollment.Secret), "poste", remember: true);
        Check("codes de secours", confirmed.RecoveryCodes.Count == 10 && s.IsAuthenticated && confirmed.Login.RenewalToken is not null);
        Check("échéance du code", s.SecondFactorMinutes == 120 && s.SecondFactorDueUtc > DateTime.UtcNow.AddMinutes(100));
        Check("stations", (await s.StationsAsync()).Single().Code == "DEMO" && s.User?.Username == "julie");
        Check("droit manquant", await Refused(() => s.GetAsync<List<UserDto>>("/api/users")) is { Status: HttpStatusCode.Forbidden });
        string before = s.Token!;
        await s.RefreshAsync();
        Check("jeton renouvelé", s.Token is not null && s.IssuedUtc is not null && before.Length > 0);
        Check("code redemandé, avec un code de secours", (await s.ConfirmSessionCodeAsync(confirmed.RecoveryCodes[0])).RecoveryCodesLeft == 9);

        using (var again = new ApiClient(https, certificates: policy))
        {
            await again.ResumeSessionAsync(confirmed.Login.RenewalToken!, "poste");
            Check("session reprise sans mot de passe", again.IsAuthenticated && again.User?.Username == "julie");
            Check("déconnexion", await again.LogoutAsync(confirmed.Login.RenewalToken));
        }
        Check("session terminée partout", await Refused(() => s.RefreshAsync()) is { IsSessionEnded: true });
        var second = await Refused(() => s.LoginAsync("julie", "motdepasse1", "poste"));
        Check("code demandé", second is { IsSecondFactorRequired: true, Code: ApiErrorCodes.TotpRequired });
        Check("entrée par code de secours", (await s.VerifyTotpAsync(second!.Error!.Challenge!, confirmed.RecoveryCodes[1], "poste")).RecoveryCodesLeft == 8);

        using var a = new ApiClient(https, certificates: policy);
        var enroll = await Refused(() => a.LoginAsync("admin", "motdepasse2", "poste"));
        var key = await a.BeginTotpEnrollmentAsync(enroll!.Error!.Challenge!);
        await a.ConfirmTotpEnrollmentAsync(enroll.Error.Challenge!, Code(key.Secret), "poste");
        var paul = await a.PutAsync<UserDto>("/api/users", new UserUpsertRequest("paul", "Paul", "motdepasse3", UserRole.Programmer, true, new[] { "DEMO" }));
        Check("compte créé", paul is { Username: "paul", Role: UserRole.Programmer } && paul.Rules!.Count > 0);
        Check("liste des comptes", (await a.GetAsync<List<UserDto>>("/api/users")).Count == 3);
        Check("compte refusé", await Refused(() => a.PutAsync<UserDto>("/api/users", new UserUpsertRequest("x", "x", "court", UserRole.Host, true, null))) is { Status: HttpStatusCode.BadRequest });
        Check("compte supprimé", await a.DeleteAsync<bool>("/api/users/paul"));
        Check("journal", (await a.GetAsync<List<AuditEntryDto>>("/api/audit?take=100")).Any(e => e.Action == "user.delete"));
        await a.LogoutAsync();
        Console.WriteLine(failures == 0 ? "client satisfait" : $"{failures} échec(s)");
        return failures;
    }
}
