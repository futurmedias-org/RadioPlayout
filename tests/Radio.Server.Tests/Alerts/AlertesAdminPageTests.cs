using System.Net;
using System.Text.RegularExpressions;
using FluentAssertions;
using Microsoft.AspNetCore.Http;
using Microsoft.EntityFrameworkCore;
using Radio.Contracts;
using Radio.Server.Api;
using Radio.Server.Api.Security;
using Radio.Server.Core.Alerts;
using Radio.Server.Data;
using Radio.Server.Tests.Admin;
using Xunit;

namespace Radio.Server.Tests.Alerts;

/// <summary>
/// Page « Alertes » de l'administration web (ADR-0053), Kestrel reel, faux Discord local : droits, adresse jamais reaffichee, ni dans les pages, ni dans l'audit, ni au journal ;
/// validation stricte (rien n'est appele quand l'adresse est refusee), « Envoyer un test » et son resultat.
/// </summary>
public sealed class AlertesAdminPageTests : IAsyncLifetime
{
    private readonly TestDatabase _database = new();
    private readonly CapturedLog _log = new();
    private readonly string _root = Path.Combine(Path.GetTempPath(), "radio-alertes-" + Guid.NewGuid().ToString("N"));
    private FakeDiscord _discord = null!;
    private ApiServer _api = null!;

    private RadioDbContext Db() => _database.Db();

    public async Task InitializeAsync()
    {
        _discord = await FakeDiscord.StartAsync();
        using (var db = Db())
        {
            await db.Database.EnsureCreatedAsync();
            db.Stations.AddRange(new Station { Code = "DEMO", Name = "Radio de démonstration", TimeZone = "Europe/Paris" }, new Station { Code = "AUTRE", Name = "Autre radio", TimeZone = "Europe/Paris" });
            await db.SaveChangesAsync();
        }
        var users = new UserService(Db);
        await users.UpsertAsync(new UserUpsertRequest("admin", "Admin", "motdepasse1", UserRole.Admin, true, null));
        await users.UpsertAsync(new UserUpsertRequest("limite", "Administrateur limité", "motdepasse2", UserRole.Admin, true, new[] { "DEMO" }));
        await users.UpsertAsync(new UserUpsertRequest("prog", "Programmateur", "motdepasse3", UserRole.Programmer, true, null));
        _api = await ApiServer.StartAsync(new ApiOptions("127.0.0.1", 0, "secret-de-test-suffisamment-long"),
            new ApiContext { Db = Db, VoiceTrackRoot = Path.Combine(_root, "vt"), ServerVersion = "test", AlertClient = _discord.Client() }, _log.Factory());
    }

    public async Task DisposeAsync()
    {
        await _api.DisposeAsync();
        await _discord.DisposeAsync();
        _database.Dispose();
        try { Directory.Delete(_root, true); } catch (Exception) { }
    }

    private async Task<AdminBrowser> SignedInAsync(string user = "admin", string password = "motdepasse1")
    {
        var b = new AdminBrowser(_api.BaseAddress);
        (await b.LoginAsync(user, password)).StatusCode.Should().Be(HttpStatusCode.Redirect);
        return b;
    }

    private static (string, string)[] Form(string name = "Salon technique", string? url = null, string scope = "all", string[]? stations = null, string[]? events = null, string severity = "Warning", int group = 300, bool enabled = true)
    {
        var fields = new List<(string, string)> { ("Input.Name", name), ("Input.Url", url ?? ""), ("Input.Scope", scope), ("Input.MinSeverity", severity), ("Input.GroupSeconds", group.ToString(System.Globalization.CultureInfo.InvariantCulture)) };
        if (enabled) fields.Add(("Input.IsEnabled", "true"));
        foreach (var s in stations ?? Array.Empty<string>()) fields.Add(("Input.Stations", s));
        foreach (var e in events ?? new[] { "silence", "sortie" }) fields.Add(("Input.Events", e));
        return fields.ToArray();
    }

    private Task<HttpResponseMessage> SaveAsync(AdminBrowser b, int id = 0, params (string, string)[] form)
        => b.PostAsync("/admin/alertes/webhook" + (id > 0 ? "?id=" + id : ""), "/admin/alertes/webhook?handler=Save" + (id > 0 ? "&id=" + id : ""), form);

    private async Task<List<AuditRow>> AuditAsync()
    {
        using var db = Db();
        return await db.Audit.AsNoTracking().Where(a => a.Action.StartsWith("alert.")).OrderBy(a => a.Id).ToListAsync();
    }

    private async Task<AlertWebhookRow> SingleRowAsync()
    {
        using var db = Db();
        return await db.AlertWebhooks.AsNoTracking().SingleAsync();
    }

    private void SecretIsNowhereElse(params string[] pages)
    {
        foreach (var page in pages) page.Should().NotContain(FakeDiscord.Token).And.NotContain("112233445566778899");
        _log.All.Should().NotContain(FakeDiscord.Token, "ni au journal").And.NotContain("112233445566778899");
        using var db = Db();
        var audit = db.Audit.AsNoTracking().Select(a => a.Details).ToList();
        audit.Should().NotContain(d => d != null && (d.Contains(FakeDiscord.Token) || d.Contains("112233445566778899")), "ni à l'audit");
    }

    // ------------------------------------------------------------------ droits

    [Theory]
    [InlineData("/admin/alertes")]
    [InlineData("/admin/alertes/webhook")]
    public async Task Without_a_session_the_page_sends_to_the_login(string path)
    {
        using var b = new AdminBrowser(_api.BaseAddress);
        var r = await b.GetAsync(path);
        r.StatusCode.Should().Be(HttpStatusCode.Redirect);
        r.Headers.Location!.ToString().Should().StartWith("/admin/login");
    }

    [Theory]
    [InlineData("prog", "motdepasse3")]
    [InlineData("limite", "motdepasse2")]
    public async Task Only_an_administrator_of_the_whole_server_gets_in(string user, string password)
    {
        using var b = await SignedInAsync(user, password);
        foreach (var path in new[] { "/admin/alertes", "/admin/alertes/webhook" })
        {
            var r = await b.GetAsync(path);
            r.StatusCode.Should().Be(HttpStatusCode.Redirect);
            r.Headers.Location!.ToString().Should().StartWith("/admin/refus");
        }
        (await b.PageAsync("/admin/mon-compte")).Should().NotContain("/admin/alertes", "pas d'entrée de menu");

        // Pas non plus en contournant la page : le refus precede le formulaire.
        string token = AdminBrowser.Token(await b.PageAsync("/admin/mon-compte"));
        var post = await b.Http.PostAsync("/admin/alertes/webhook?handler=Save", new FormUrlEncodedContent(new[] { new KeyValuePair<string, string>("__af", token), new("Input.Name", "x"), new("Input.Url", FakeDiscord.Url()) }));
        post.StatusCode.Should().Be(HttpStatusCode.Redirect);
        post.Headers.Location!.ToString().Should().StartWith("/admin/refus");
        using var db = Db();
        (await db.AlertWebhooks.CountAsync()).Should().Be(0);
    }

    [Fact]
    public async Task The_administrator_sees_the_menu_entry_and_the_catalog()
    {
        using var b = await SignedInAsync();
        (await b.PageAsync("/admin")).Should().Contain("href=\"/admin/alertes\"");
        string page = WebUtility.HtmlDecode(await b.PageAsync("/admin/alertes"));
        page.Should().Contain("Aucun webhook");
        foreach (var e in AlertEvents.All) page.Should().Contain(e.Label).And.Contain(e.Help);
        page.Should().Contain("<title>Alertes");
        string form = await b.PageAsync("/admin/alertes/webhook");
        foreach (var e in AlertEvents.All) form.Should().Contain($"value=\"{e.Key}\"");
    }

    [Fact]
    public async Task A_form_without_its_antiforgery_token_is_refused()
    {
        using var b = await SignedInAsync();
        var r = await b.Http.PostAsync("/admin/alertes/webhook?handler=Save", new FormUrlEncodedContent(new[] { new KeyValuePair<string, string>("Input.Name", "x") }));
        r.StatusCode.Should().Be(HttpStatusCode.BadRequest);
    }

    // ------------------------------------------------------------------ secret

    [Fact]
    public async Task A_saved_address_is_masked_everywhere_and_kept_when_left_empty()
    {
        using var b = await SignedInAsync();
        var created = await SaveAsync(b, 0, Form(url: FakeDiscord.Url(), scope: "some", stations: new[] { "demo" }, severity: "Critical", group: 120));
        created.StatusCode.Should().Be(HttpStatusCode.Redirect);
        var row = await SingleRowAsync();
        row.Url.Should().Be(FakeDiscord.Url(), "stockée telle quelle en base, seul endroit");
        row.Stations.Should().Be("DEMO");
        row.Events.Should().Be("silence,sortie,!piges-envoi,!secours", "décoché : le refus reste écrit");
        row.MinSeverity.Should().Be(AlertSeverity.Critical);
        row.GroupSeconds.Should().Be(120);
        row.IsEnabled.Should().BeTrue();

        string list = await b.PageAsync("/admin/alertes");
        list.Should().Contain("Salon technique").And.Contain("…8899");
        string edit = await b.PageAsync("/admin/alertes/webhook?id=" + row.Id);
        edit.Should().Contain("…8899").And.Contain("Jamais réaffichée");
        Regex.IsMatch(edit, "name=\"Input.Url\"[^>]*value=\"\"").Should().BeTrue("le champ reste vide");

        // Modification sans adresse : elle ne bouge pas, et l'audit ne le pretend pas.
        var kept = await SaveAsync(b, row.Id, Form(name: "Salon technique 2", events: new[] { "fichier" }, enabled: false));
        kept.StatusCode.Should().Be(HttpStatusCode.Redirect);
        var after = await SingleRowAsync();
        after.Url.Should().Be(FakeDiscord.Url());
        after.Name.Should().Be("Salon technique 2");
        after.Stations.Should().BeEmpty();
        after.Events.Should().Be("fichier,!piges-envoi,!secours");
        after.IsEnabled.Should().BeFalse();

        // Nouvelle adresse : l'audit dit qu'elle change, sans la donner.
        (await SaveAsync(b, row.Id, Form(name: "Salon technique 2", url: FakeDiscord.Url("998877665544332211")))).StatusCode.Should().Be(HttpStatusCode.Redirect);
        (await SingleRowAsync()).Url.Should().Contain("998877665544332211");

        var audit = await AuditAsync();
        audit.Select(a => a.Action).Should().Equal("alert.webhook.save", "alert.webhook.save", "alert.webhook.save");
        audit[0].Details.Should().Contain("Salon technique").And.Contain("DEMO").And.Contain("(création)").And.Contain("adresse modifiée");
        audit[1].Details.Should().NotContain("adresse modifiée");
        audit[2].Details.Should().Contain("adresse modifiée");
        foreach (var a in audit) a.Details.Should().NotContain(FakeDiscord.Token).And.NotContain("998877665544332211");
        string after2 = await b.PageAsync("/admin/alertes");
        after2.Should().NotContain("998877665544332211").And.Contain("…2211");
        SecretIsNowhereElse(list, edit, after2, await b.PageAsync("/admin/journal"));
    }

    [Theory]
    [InlineData("http://discord.com/api/webhooks/112233445566778899/jeton-secret_DE-TEST-0123456789")]
    [InlineData("https://127.0.0.1/api/webhooks/112233445566778899/jeton-secret_DE-TEST-0123456789")]
    [InlineData("https://10.0.0.1:8080/secret-interne")]
    [InlineData("https://example.org/api/webhooks/112233445566778899/jeton-secret_DE-TEST-0123456789")]
    public async Task A_refused_address_is_not_saved_nor_called_nor_copied_back(string address)
    {
        using var b = await SignedInAsync();
        var r = await SaveAsync(b, 0, Form(url: address));
        r.StatusCode.Should().Be(HttpStatusCode.OK, "la page revient avec le message");
        string html = await r.Content.ReadAsStringAsync();
        html.Should().Contain("Adresse refusée").And.NotContain(address).And.NotContain("secret-interne");
        (await Db().AlertWebhooks.CountAsync()).Should().Be(0);

        var test = await b.PostAsync("/admin/alertes/webhook", "/admin/alertes/webhook?handler=Test", Form(url: address));
        string testHtml = await test.Content.ReadAsStringAsync();
        testHtml.Should().Contain("Adresse refusée").And.NotContain(address);
        _discord.Requests.Should().BeEmpty("une adresse refusée n'est jamais appelée");

        var audit = await AuditAsync();
        audit.Should().OnlyContain(a => !a.Success);
        audit.Should().NotBeEmpty();
        foreach (var a in audit) a.Details.Should().NotContain(address).And.NotContain("secret-interne");
        _log.All.Should().NotContain(address).And.NotContain("secret-interne");
    }

    [Fact]
    public async Task The_page_validates_name_events_stations_and_delay()
    {
        using var b = await SignedInAsync();
        async Task<string> RefusedAsync(params (string, string)[] form)
        {
            var r = await SaveAsync(b, 0, form);
            r.StatusCode.Should().Be(HttpStatusCode.OK);
            return WebUtility.HtmlDecode(await r.Content.ReadAsStringAsync());
        }
        (await RefusedAsync(Form(name: "", url: FakeDiscord.Url()))).Should().Contain("Donnez un nom");
        var hidden = await RefusedAsync(Form(name: FakeDiscord.Url(), url: FakeDiscord.Url()));
        hidden.Should().Contain("ne doit pas contenir d'adresse");
        SecretIsNowhereElse(hidden);
        (await RefusedAsync(Form(url: ""))).Should().Contain("Adresse refusée", "une création exige l'adresse");
        (await RefusedAsync(Form(url: FakeDiscord.Url(), events: new[] { "inconnu" }))).Should().Contain("au moins un événement");
        (await RefusedAsync(Form(url: FakeDiscord.Url(), scope: "some", stations: new[] { "INEXISTANTE" }))).Should().Contain("au moins une station");
        (await RefusedAsync(Form(url: FakeDiscord.Url(), group: 5))).Should().Contain("Délai de regroupement");
        (await Db().AlertWebhooks.CountAsync()).Should().Be(0);

        (await SaveAsync(b, 0, Form(url: FakeDiscord.Url()))).StatusCode.Should().Be(HttpStatusCode.Redirect);
        (await RefusedAsync(Form(url: FakeDiscord.Url("998877665544332211")))).Should().Contain("s'appelle déjà");
    }

    // ------------------------------------------------------------------ test

    [Fact]
    public async Task Send_a_test_from_the_list_says_the_result()
    {
        using var b = await SignedInAsync();
        await SaveAsync(b, 0, Form(url: FakeDiscord.Url()));
        var row = await SingleRowAsync();

        var ok = await b.PostAsync("/admin/alertes", "/admin/alertes?handler=Test", ("Id", row.Id.ToString(System.Globalization.CultureInfo.InvariantCulture)));
        ok.StatusCode.Should().Be(HttpStatusCode.Redirect);
        (await b.PageAsync("/admin/alertes")).Should().Contain("Test envoyé sur « Salon technique »");
        var sent = _discord.Requests.Should().ContainSingle().Subject;
        sent.OriginalHost.Should().Be("discord.com");
        sent.Path.Should().Be("/api/webhooks/112233445566778899/" + FakeDiscord.Token);
        sent.Titles.Should().Equal("Test d'alerte");
        sent.Json.GetProperty("allowed_mentions").GetProperty("parse").GetArrayLength().Should().Be(0);

        _discord.Respond = (_, ctx, _) => FakeDiscord.Status(ctx, StatusCodes.Status404NotFound);
        await b.PostAsync("/admin/alertes", "/admin/alertes?handler=Test", ("Id", row.Id.ToString(System.Globalization.CultureInfo.InvariantCulture)));
        string failed = await b.PageAsync("/admin/alertes");
        failed.Should().Contain("Test en échec").And.Contain("webhook introuvable (404)");

        _discord.Respond = (_, ctx, _) =>
        {
            ctx.Response.Headers["Retry-After"] = "12";
            return FakeDiscord.Status(ctx, StatusCodes.Status429TooManyRequests);
        };
        await b.PostAsync("/admin/alertes", "/admin/alertes?handler=Test", ("Id", row.Id.ToString(System.Globalization.CultureInfo.InvariantCulture)));
        (await b.PageAsync("/admin/alertes")).Should().Contain("nouvel essai possible dans 12 s");

        var audit = (await AuditAsync()).Where(a => a.Action == "alert.webhook.test").ToList();
        audit.Select(a => a.Success).Should().Equal(true, false, false);
        SecretIsNowhereElse(failed);
    }

    [Fact]
    public async Task Send_a_test_from_the_form_uses_the_typed_address_without_saving_anything()
    {
        using var b = await SignedInAsync();
        var r = await b.PostAsync("/admin/alertes/webhook", "/admin/alertes/webhook?handler=Test", Form(url: FakeDiscord.Url()));
        r.StatusCode.Should().Be(HttpStatusCode.OK);
        string html = await r.Content.ReadAsStringAsync();
        html.Should().Contain("Test réussi");
        _discord.Requests.Should().ContainSingle();
        (await Db().AlertWebhooks.CountAsync()).Should().Be(0, "le test n'enregistre rien");
        Regex.IsMatch(html, "name=\"Input.Url\"[^>]*value=\"\"").Should().BeTrue("l'adresse saisie n'est pas réaffichée");
        SecretIsNowhereElse(html);

        var missing = await b.PostAsync("/admin/alertes/webhook", "/admin/alertes/webhook?handler=Test", Form());
        WebUtility.HtmlDecode(await missing.Content.ReadAsStringAsync()).Should().Contain("Saisissez l'adresse");
        _discord.Requests.Should().ContainSingle("sans adresse, rien n'est appelé");
    }

    [Fact]
    public async Task A_silent_discord_gives_a_readable_failure_within_the_timeout()
    {
        using var b = await SignedInAsync();
        await SaveAsync(b, 0, Form(url: FakeDiscord.Url()));
        var row = await SingleRowAsync();
        _discord.Respond = async (_, ctx, ct) => { await Task.Delay(Timeout.Infinite, ct); };
        var r = await b.PostAsync("/admin/alertes/webhook?id=" + row.Id, "/admin/alertes/webhook?handler=Test&id=" + row.Id, Form());
        WebUtility.HtmlDecode(await r.Content.ReadAsStringAsync()).Should().Contain("Test en échec").And.Contain("n'a pas répondu");
    }

    // ------------------------------------------------------------------ suppression

    [Fact]
    public async Task Deleting_needs_the_confirmation_and_unknown_ids_answer_404()
    {
        using var b = await SignedInAsync();
        await SaveAsync(b, 0, Form(url: FakeDiscord.Url()));
        var row = await SingleRowAsync();
        string path = "/admin/alertes/webhook?id=" + row.Id;

        (await b.PostAsync(path, "/admin/alertes/webhook?handler=Delete&id=" + row.Id, ("Id", row.Id.ToString(System.Globalization.CultureInfo.InvariantCulture)))).StatusCode.Should().Be(HttpStatusCode.Redirect);
        (await Db().AlertWebhooks.CountAsync()).Should().Be(1, "sans la case cochée, rien ne part");
        (await b.PageAsync(path)).Should().Contain("Cochez la case");

        (await b.PostAsync(path, "/admin/alertes/webhook?handler=Delete&id=" + row.Id, ("ConfirmDelete", "true"))).StatusCode.Should().Be(HttpStatusCode.Redirect);
        (await Db().AlertWebhooks.CountAsync()).Should().Be(0);
        (await AuditAsync()).Last().Should().Match<AuditRow>(a => a.Action == "alert.webhook.delete" && a.Details == "Salon technique");
        (await b.GetAsync(path)).StatusCode.Should().Be(HttpStatusCode.NotFound);
    }
}
