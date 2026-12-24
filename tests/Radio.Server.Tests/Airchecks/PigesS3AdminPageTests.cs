using System.Net;
using System.Security.Cryptography;
using FluentAssertions;
using Microsoft.EntityFrameworkCore;
using Radio.Contracts;
using Radio.Server.Api;
using Radio.Server.Api.Security;
using Radio.Server.Core.Airchecks;
using Radio.Server.Core.Security;
using Radio.Server.Data;
using Radio.Server.Tests.Admin;
using Radio.Server.Tests.Alerts;
using Xunit;

namespace Radio.Server.Tests.Airchecks;

/// <summary>
/// Page « Stockage S3 des piges » de l'administration web (ADR-0057), Kestrel reel, faux service S3 : droits, cle secrete jamais reaffichee, ni dans les pages, ni dans l'audit, ni au journal, ni en clair en base ; reglage pris a chaud ;
/// bouton de test et ce qu'il dit ; retrait de la configuration ; aucun envoi d'un processus sans antenne.
/// </summary>
public sealed class PigesS3AdminPageTests : IAsyncLifetime
{
    private const string Page = "/admin/piges/s3";
    private readonly TestDatabase _database = new();
    private readonly CapturedLog _log = new();
    private readonly string _root = Path.Combine(Path.GetTempPath(), "radio-s3-page-" + Guid.NewGuid().ToString("N"));
    private readonly ServerSecretBox _box = ServerSecretBox.FromKey(RandomNumberGenerator.GetBytes(32));
    private FakeS3 _s3 = null!;
    private ApiServer _api = null!;

    private RadioDbContext Db() => _database.Db();

    public async Task InitializeAsync()
    {
        _s3 = await FakeS3.StartAsync();
        using (var db = Db())
        {
            await db.Database.EnsureCreatedAsync();
            db.Stations.Add(new Station { Code = "DEMO", Name = "Radio de démonstration", TimeZone = "Europe/Paris" });
            await db.SaveChangesAsync();
        }
        var users = new UserService(Db);
        await users.UpsertAsync(new UserUpsertRequest("admin", "Admin", "motdepasse1", UserRole.Admin, true, null));
        await users.UpsertAsync(new UserUpsertRequest("limite", "Administrateur limité", "motdepasse2", UserRole.Admin, true, new[] { "DEMO" }));
        await users.UpsertAsync(new UserUpsertRequest("prog", "Programmateur", "motdepasse3", UserRole.Programmer, true, null));
        _api = await StartApiAsync(_box);
    }

    private Task<ApiServer> StartApiAsync(ServerSecretBox? box, AircheckArchiveService? archive = null)
        => ApiServer.StartAsync(new ApiOptions("127.0.0.1", 0, "secret-de-test-suffisamment-long"),
            new ApiContext { Db = Db, VoiceTrackRoot = Path.Combine(_root, "vt"), ServerVersion = "test", Secrets = box, AircheckArchive = archive }, _log.Factory());

    public async Task DisposeAsync()
    {
        await _api.DisposeAsync();
        await _s3.DisposeAsync();
        _database.Dispose();
        try { Directory.Delete(_root, true); } catch (Exception) { }
    }

    private async Task<AdminBrowser> SignedInAsync(string user = "admin", string password = "motdepasse1", ApiServer? api = null)
    {
        var b = new AdminBrowser((api ?? _api).BaseAddress);
        (await b.LoginAsync(user, password)).StatusCode.Should().Be(HttpStatusCode.Redirect);
        return b;
    }

    private (string, string)[] Form(string? secret = FakeS3.SecretKey, bool enabled = true, string? endpoint = null, string bucket = FakeS3.Bucket, string prefix = "piges", int keep = 48, int mbps = 16, string accessKey = FakeS3.AccessKey)
    {
        var fields = new List<(string, string)>
        {
            ("Input.Endpoint", endpoint ?? _s3.Endpoint), ("Input.Region", "test-region-1"), ("Input.Bucket", bucket), ("Input.Prefix", prefix), ("Input.AccessKey", accessKey), ("Input.SecretKey", secret ?? ""),
            ("Input.LocalKeepHours", keep.ToString(System.Globalization.CultureInfo.InvariantCulture)), ("Input.MaxUploadMbps", mbps.ToString(System.Globalization.CultureInfo.InvariantCulture)), ("Input.PathStyle", "true"),
        };
        if (enabled) fields.Add(("Input.Enabled", "true"));
        return fields.ToArray();
    }

    private static Task<HttpResponseMessage> PostAsync(AdminBrowser b, string handler, params (string, string)[] form) => b.PostAsync(Page, Page + "?handler=" + handler, form);

    private void SecretIsNowhere(params string[] pages)
    {
        foreach (var page in pages) page.Should().NotContain(FakeS3.SecretKey);
        _log.All.Should().NotContain(FakeS3.SecretKey, "ni au journal");
        using var db = Db();
        db.Audit.AsNoTracking().Select(a => a.Details).ToList().Should().NotContain(d => d != null && d.Contains(FakeS3.SecretKey), "ni a l'audit");
        db.ServerSettings.AsNoTracking().Select(s => s.Value).ToList().Should().NotContain(v => v.Contains(FakeS3.SecretKey), "ni en clair en base");
    }

    // ------------------------------------------------------------------ droits

    [Fact]
    public async Task Without_a_session_the_page_sends_to_the_login()
    {
        using var b = new AdminBrowser(_api.BaseAddress);
        var r = await b.GetAsync(Page);
        r.StatusCode.Should().Be(HttpStatusCode.Redirect);
        r.Headers.Location!.ToString().Should().StartWith("/admin/login");
    }

    [Theory]
    [InlineData("prog", "motdepasse3")]
    [InlineData("limite", "motdepasse2")]
    public async Task Only_an_administrator_of_the_whole_server_gets_in(string user, string password)
    {
        using var b = await SignedInAsync(user, password);
        var r = await b.GetAsync(Page);
        r.StatusCode.Should().Be(HttpStatusCode.Redirect);
        r.Headers.Location!.ToString().Should().StartWith("/admin/refus");
        (await b.PageAsync("/admin/mon-compte")).Should().NotContain(Page, "pas d'entrée de menu");

        // Pas non plus en contournant la page : le refus precede le formulaire.
        string token = AdminBrowser.Token(await b.PageAsync("/admin/mon-compte"));
        var post = await b.Http.PostAsync(Page + "?handler=Save", new FormUrlEncodedContent(new[] { new KeyValuePair<string, string>("__af", token), new("Input.Endpoint", _s3.Endpoint), new("Input.SecretKey", FakeS3.SecretKey) }));
        post.StatusCode.Should().Be(HttpStatusCode.Redirect);
        post.Headers.Location!.ToString().Should().StartWith("/admin/refus");
        using var db = Db();
        (await db.ServerSettings.AnyAsync(s => s.Key == AircheckS3SettingsStore.SettingKey)).Should().BeFalse();
    }

    [Fact]
    public async Task The_administrator_sees_the_menu_entry_and_short_instructions()
    {
        using var b = await SignedInAsync();
        (await b.PageAsync("/admin")).Should().Contain($"href=\"{Page}\"");
        string page = WebUtility.HtmlDecode(await b.PageAsync(Page));
        page.Should().Contain("<title>Stockage S3 des piges");
        page.Should().Contain("Comment faire").And.Contain("lire, écrire, lister et effacer").And.Contain("Tester");
        page.Should().Contain("Adresse du service").And.Contain("Région").And.Contain("Bucket").And.Contain("Préfixe").And.Contain("Clé d'accès").And.Contain("Clé secrète").And.Contain("Style de chemin").And.Contain("Conservation locale");
        page.Should().Contain("n'envoie pas de piges", "ce processus n'a pas d'antenne : la page le dit");
        page.Should().NotContain("style=\"", "CSP sans style en ligne");
    }

    // ------------------------------------------------------------------ enregistrement

    [Fact]
    public async Task Saving_encrypts_the_secret_audits_without_it_and_never_shows_it_again()
    {
        using var b = await SignedInAsync();
        var saved = await PostAsync(b, "Save", Form());
        saved.StatusCode.Should().Be(HttpStatusCode.Redirect);

        string page = await b.PageAsync(Page);
        page.Should().Contain("name=\"Input.SecretKey\" type=\"password\" value=\"\"").And.Contain("inchangée");
        page.Should().Contain(FakeS3.AccessKey, "la clé d'accès est un identifiant, pas un secret");
        SecretIsNowhere(page);

        using (var db = Db())
        {
            string stored = (await db.ServerSettings.AsNoTracking().SingleAsync(s => s.Key == AircheckS3SettingsStore.SettingKey)).Value;
            stored.Should().Contain("v1.", "chiffrée");
            var audit = await db.Audit.AsNoTracking().SingleAsync(a => a.Action == "airchecks.s3.save");
            audit.Details.Should().Contain(FakeS3.Bucket).And.Contain("actif").And.Contain("conservation locale 48 h").And.NotContain(FakeS3.AccessKey);
        }
        var loaded = await new AircheckS3SettingsStore(Db, _box).LoadAsync();
        loaded.Settings!.SecretKey.Should().Be(FakeS3.SecretKey);
        loaded.Settings.ToString().Should().NotContain(FakeS3.SecretKey, "ToString finit toujours par aller au journal un jour");
    }

    [Fact]
    public async Task An_empty_secret_keeps_the_stored_one_and_a_new_one_replaces_it()
    {
        using var b = await SignedInAsync();
        await PostAsync(b, "Save", Form());
        await PostAsync(b, "Save", Form(secret: null, keep: 12));
        var store = new AircheckS3SettingsStore(Db, _box);
        var loaded = await store.LoadAsync();
        loaded.Settings!.SecretKey.Should().Be(FakeS3.SecretKey);
        loaded.Settings.LocalKeepHours.Should().Be(12);
        using (var db = Db())
            (await db.Audit.AsNoTracking().Where(a => a.Action == "airchecks.s3.save").OrderBy(a => a.Id).ToListAsync()).Last().Details.Should().NotContain("clé secrète modifiée");

        await PostAsync(b, "Save", Form(secret: "autre-cle-secrete-0123456789"));
        (await store.LoadAsync()).Settings!.SecretKey.Should().Be("autre-cle-secrete-0123456789");
        using var db2 = Db();
        (await db2.Audit.AsNoTracking().Where(a => a.Action == "airchecks.s3.save").OrderBy(a => a.Id).ToListAsync()).Last().Details.Should().Contain("clé secrète modifiée").And.NotContain("autre-cle-secrete");
    }

    [Theory]
    [InlineData("pas-une-adresse")]
    [InlineData("ftp://s3.exemple.org")]
    [InlineData("https://cle:SECRETE@s3.exemple.org")]
    [InlineData("https://s3.exemple.org/chemin")]
    [InlineData("https://s3.exemple.org/?a=b")]
    public async Task A_refused_address_is_not_saved_and_not_copied_into_the_message(string endpoint)
    {
        using var b = await SignedInAsync();
        var r = await PostAsync(b, "Save", Form(endpoint: endpoint));
        r.StatusCode.Should().Be(HttpStatusCode.OK);
        string page = WebUtility.HtmlDecode(await r.Content.ReadAsStringAsync());
        page.Should().Contain("Adresse du service refusée");
        SecretIsNowhere(page);
        using var db = Db();
        (await db.ServerSettings.AnyAsync(s => s.Key == AircheckS3SettingsStore.SettingKey)).Should().BeFalse();
        (await db.Audit.AsNoTracking().SingleAsync(a => a.Action == "airchecks.s3.save")).Details.Should().NotContain("SECRETE");
    }

    [Fact]
    public async Task A_page_rendered_after_an_error_does_not_contain_the_typed_secret()
    {
        using var b = await SignedInAsync();
        var r = await PostAsync(b, "Save", Form(bucket: "x"));
        r.StatusCode.Should().Be(HttpStatusCode.OK);
        string page = WebUtility.HtmlDecode(await r.Content.ReadAsStringAsync());
        page.Should().Contain("Nom de bucket refusé");
        SecretIsNowhere(page);
    }

    [Fact]
    public async Task Without_an_encryption_key_nothing_is_ever_stored_in_clear()
    {
        await using var api = await StartApiAsync(ServerSecretBox.Unavailable("Aucune clé de chiffrement : définissez RADIO_SECRETS_KEY."));
        using var b = await SignedInAsync(api: api);
        string shown = WebUtility.HtmlDecode(await b.PageAsync(Page));
        shown.Should().Contain("ne peut pas être enregistrée").And.Contain("RADIO_SECRETS_KEY");
        var r = await PostAsync(b, "Save", Form());
        string page = WebUtility.HtmlDecode(await r.Content.ReadAsStringAsync());
        page.Should().Contain("Clé secrète non enregistrée");
        SecretIsNowhere(page);
        using var db = Db();
        (await db.ServerSettings.AnyAsync(s => s.Key == AircheckS3SettingsStore.SettingKey)).Should().BeFalse();
    }

    [Fact]
    public async Task A_key_that_no_longer_decrypts_is_said_and_can_be_typed_again()
    {
        using var b0 = await SignedInAsync();
        await PostAsync(b0, "Save", Form());
        await using var api = await StartApiAsync(ServerSecretBox.FromKey(RandomNumberGenerator.GetBytes(32)));
        using var b = await SignedInAsync(api: api);
        string page = WebUtility.HtmlDecode(await b.PageAsync(Page));
        page.Should().Contain("ne se déchiffre pas");
        var refused = await PostAsync(b, "Save", Form(secret: null));
        WebUtility.HtmlDecode(await refused.Content.ReadAsStringAsync()).Should().Contain("ne se déchiffre pas", "vide n'est pas possible : il n'y a plus rien à garder");
        (await PostAsync(b, "Save", Form())).StatusCode.Should().Be(HttpStatusCode.Redirect);
    }

    // ------------------------------------------------------------------ a chaud

    [Fact]
    public async Task Saving_applies_to_the_running_service_without_a_restart()
    {
        await using var archive = new AircheckArchiveService(Db, _box, new AircheckArchiveOptions { ReloadEvery = TimeSpan.FromHours(1), ScanEvery = TimeSpan.FromMilliseconds(50), ScanDelay = TimeSpan.Zero, QuietAfterWrite = TimeSpan.Zero, FirstPurgeDelay = TimeSpan.FromHours(1) });
        var catalog = new Radio.Server.Encoders.AircheckCatalog(_root, "DEMO", TimeZoneInfo.Utc);
        var day = DateOnly.FromDateTime(DateTime.UtcNow.AddDays(-2));
        string path = catalog.PathFor(day, 4);
        Directory.CreateDirectory(Path.GetDirectoryName(path)!);
        await File.WriteAllBytesAsync(path, new byte[1000]);
        archive.Attach(new ArchiveStation("DEMO", catalog, () => 30, null));
        archive.Start();
        await using var api = await StartApiAsync(_box, archive);
        using var b = await SignedInAsync(api: api);

        await Task.Delay(150);
        _s3.Objects.Should().BeEmpty("rien de configuré");
        (await PostAsync(b, "Save", Form())).StatusCode.Should().Be(HttpStatusCode.Redirect);
        var until = DateTime.UtcNow.AddSeconds(10);
        while (_s3.Objects.IsEmpty && DateTime.UtcNow < until) await Task.Delay(25);
        _s3.Objects.Should().ContainKey($"piges/DEMO/{day:yyyy-MM-dd}/04.mp3", "relecture demandée par la page, sans attendre le délai de relecture d'une heure");

        until = DateTime.UtcNow.AddSeconds(10);
        while (archive.StatusOf("DEMO")!.UploadedFiles == 0 && DateTime.UtcNow < until) await Task.Delay(25);
        string page = WebUtility.HtmlDecode(await b.PageAsync(Page));
        page.Should().Contain("DEMO").And.Contain("ACTIF").And.Contain($"DEMO_{day:yyyy-MM-dd}_04h.mp3").And.Contain("Libre sur le disque");
        page.Should().NotContain("n'envoie pas de piges");
    }

    // ------------------------------------------------------------------ bouton de test

    [Fact]
    public async Task The_test_writes_reads_lists_and_deletes_a_small_object_and_saves_nothing()
    {
        using var b = await SignedInAsync();
        var r = await PostAsync(b, "Test", Form(enabled: false));
        r.StatusCode.Should().Be(HttpStatusCode.OK);
        string page = WebUtility.HtmlDecode(await r.Content.ReadAsStringAsync());
        page.Should().Contain("Essai réussi").And.Contain("Écriture").And.Contain("Relecture").And.Contain("Inventaire").And.Contain("Effacement");
        _s3.Objects.Should().BeEmpty("l'objet d'essai est effacé");
        _s3.Requests.Where(x => x.Method == "PUT").Should().ContainSingle().Which.Path.Should().Contain("piges/.radio-test/", "sous le préfixe, à part des piges");
        SecretIsNowhere(page);
        using var db = Db();
        (await db.ServerSettings.AnyAsync(s => s.Key == AircheckS3SettingsStore.SettingKey)).Should().BeFalse("le test n'enregistre rien");
        (await db.Audit.AsNoTracking().SingleAsync(a => a.Action == "airchecks.s3.test")).Success.Should().BeTrue();
    }

    [Theory]
    [InlineData("PUT", 403, "AccessDenied", "pas le droit d'écrire")]
    [InlineData("PUT", 403, "InvalidAccessKeyId", "Clé d'accès inconnue")]
    [InlineData("PUT", 403, "SignatureDoesNotMatch", "clé secrète fausse")]
    [InlineData("PUT", 404, "NoSuchBucket", "Bucket introuvable")]
    [InlineData("PUT", 501, "NotImplemented", "HTTP 501")]
    [InlineData("GET", 403, "AccessDenied", "pas le droit de lire")]
    [InlineData("LIST", 403, "AccessDenied", "pas le droit de lister")]
    [InlineData("DELETE", 403, "AccessDenied", "pas le droit d'effacer")]
    public async Task The_test_says_clearly_what_fails(string verb, int status, string code, string expected)
    {
        using var b = await SignedInAsync();
        _s3.Refuse[verb] = (status, code);
        var r = await PostAsync(b, "Test", Form());
        string page = WebUtility.HtmlDecode(await r.Content.ReadAsStringAsync());
        page.Should().Contain("Essai en échec").And.Contain(expected);
        page.Should().NotContain("message du service", "la réponse du service n'est pas recopiée");
        SecretIsNowhere(page);
        using var db = Db();
        var audit = await db.Audit.AsNoTracking().SingleAsync(a => a.Action == "airchecks.s3.test");
        audit.Success.Should().BeFalse();
        audit.Details.Should().Contain(expected);
    }

    [Fact]
    public async Task The_test_says_when_the_service_cannot_be_reached()
    {
        using var b = await SignedInAsync();
        var r = await PostAsync(b, "Test", Form(endpoint: "http://127.0.0.1:1"));
        string page = WebUtility.HtmlDecode(await r.Content.ReadAsStringAsync());
        page.Should().Contain("Essai en échec").And.Contain("refuse la connexion");
    }

    [Fact]
    public async Task The_test_uses_the_stored_secret_when_the_field_is_empty()
    {
        using var b = await SignedInAsync();
        await PostAsync(b, "Save", Form(enabled: false));
        var r = await PostAsync(b, "Test", Form(secret: null));
        WebUtility.HtmlDecode(await r.Content.ReadAsStringAsync()).Should().Contain("Essai réussi");
        var missing = await PostAsync(b, "Test", Form(secret: null, enabled: false));
        missing.StatusCode.Should().Be(HttpStatusCode.OK);
    }

    // ------------------------------------------------------------------ retrait, desactivation

    [Fact]
    public async Task Disabled_and_removed_configurations_are_explained()
    {
        using var b = await SignedInAsync();
        await PostAsync(b, "Save", Form(enabled: false));
        WebUtility.HtmlDecode(await b.PageAsync(Page)).Should().Contain("Envoi désactivé").And.Contain("restent listées et lisibles");

        using (var db = Db())
        {
            db.AircheckArchive.Add(new AircheckArchiveRow { StationCode = "DEMO", LocalDate = new DateOnly(2026, 9, 1), Hour = 4, SizeBytes = 2_000_000 });
            await db.SaveChangesAsync();
        }
        (await PostAsync(b, "Remove")).StatusCode.Should().Be(HttpStatusCode.Redirect);
        WebUtility.HtmlDecode(await b.PageAsync(Page)).Should().Contain("Envoi désactivé", "sans la case de confirmation, rien n'est retiré");

        (await PostAsync(b, "Remove", ("ConfirmRemove", "true"))).StatusCode.Should().Be(HttpStatusCode.Redirect);
        string page = WebUtility.HtmlDecode(await b.PageAsync(Page));
        page.Should().Contain("Configuration retirée").And.Contain("1 heure(s)").And.Contain("sans être listées ni lisibles");
        using var db2 = Db();
        (await db2.ServerSettings.AnyAsync(s => s.Key == AircheckS3SettingsStore.SettingKey)).Should().BeFalse();
        (await db2.AircheckArchive.CountAsync()).Should().Be(1);
        _s3.Requests.Where(r => r.Method == "DELETE").Should().BeEmpty("retirer la configuration n'efface rien");
    }

    [Fact]
    public async Task A_process_without_antenna_saves_settings_but_never_sends_anything()
    {
        using var b = await SignedInAsync();
        await PostAsync(b, "Save", Form());
        await Task.Delay(300);
        _s3.Requests.Should().BeEmpty("sans antenne, aucun service d'envoi ne tourne");
        WebUtility.HtmlDecode(await b.PageAsync(Page)).Should().Contain("n'envoie pas de piges").And.Contain("sous 30 s");
    }
}
