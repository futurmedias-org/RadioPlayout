using System.Net;
using System.Text.RegularExpressions;
using FluentAssertions;
using Microsoft.EntityFrameworkCore;
using Radio.Contracts;
using Radio.Server.Api;
using Radio.Server.Api.Admin;
using Radio.Server.Api.Security;
using Radio.Server.Data;
using Xunit;

namespace Radio.Server.Tests.Admin;

/// <summary>Le formulaire des droits, sans serveur : ce qu'on y lit et ce qu'il ecrit disent la meme chose, un champ absent garde l'etat precedent.</summary>
public sealed class PermissionFormTests
{
    private static readonly (string, string)[] Stations = { ("RADIO", "Radio"), ("DEUX", "Deux") };

    private static IReadOnlyList<PermissionRuleDto> RoundTrip(IReadOnlyList<PermissionRuleDto> rules, IReadOnlyList<PermissionCategory>? catalog = null)
    {
        // Ce qu'un navigateur enverrait : toutes les radios cochees, rendues depuis ces regles.
        var fields = new Dictionary<string, string>();
        foreach (var block in PermissionForm.Build(rules, catalog ?? PermissionCatalog.Categories, Stations, AccountAccess.Super))
            foreach (var cat in block.Categories)
            {
                fields[cat.FieldName] = cat.Quick;
                foreach (var row in cat.Rows) fields[row.FieldName] = row.State;
            }
        return PermissionForm.Parse(k => fields.GetValueOrDefault(k), rules, catalog ?? PermissionCatalog.Categories, Stations);
    }

    private static void SameRights(IReadOnlyList<PermissionRuleDto> a, IReadOnlyList<PermissionRuleDto> b)
    {
        var x = new AccountAccess(true, false, a);
        var y = new AccountAccess(true, false, b);
        foreach (var p in PermissionCatalog.All)
            foreach (string? station in new[] { null, "RADIO", "DEUX", "AUTRE" })
                y.Can(p.Code, station).Should().Be(x.Can(p.Code, station), $"{p.Code} {station}");
    }

    public static IEnumerable<object[]> Samples()
    {
        foreach (var role in new[] { UserRole.Observer, UserRole.Host, UserRole.Programmer, UserRole.Admin })
        {
            yield return new object[] { LegacyRoles.Rules(role, null).ToArray() };
            yield return new object[] { LegacyRoles.Rules(role, new[] { "RADIO" }).ToArray() };
            yield return new object[] { LegacyRoles.Rules(role, new[] { "RADIO", "DEUX" }).ToArray() };
        }
        yield return new object[] { Array.Empty<PermissionRuleDto>() };
        yield return new object[] { new[] { new PermissionRuleDto("antenne.*") } };
        yield return new object[] { new[] { new PermissionRuleDto("antenne.*"), new PermissionRuleDto(Perm.AntenneForcer, null, true) } };
        yield return new object[] { new[] { new PermissionRuleDto("antenne.*"), new PermissionRuleDto("antenne.*", "DEUX", true) } };
        yield return new object[] { new[] { new PermissionRuleDto("*") } };
        yield return new object[] { new[] { new PermissionRuleDto(Perm.AntenneVoir, null, true), new PermissionRuleDto(Perm.AntenneVoir, "RADIO") } };
        yield return new object[] { new[] { new PermissionRuleDto("stations.*", "RADIO") } };
    }

    [Theory]
    [MemberData(nameof(Samples))]
    public void Reading_and_sending_the_form_keeps_the_rights(PermissionRuleDto[] rules)
    {
        var back = RoundTrip(rules);
        SameRights(rules, back);
        PermissionCatalog.Normalize(back).Should().BeEquivalentTo(back, "ce que le formulaire écrit se relit");
        SameRights(back, RoundTrip(back));
    }

    [Fact]
    public void Quick_choices_write_what_they_say()
    {
        string?[] none = Array.Empty<string?>();
        IReadOnlyList<PermissionRuleDto> Send(params (string Key, string Value)[] fields) => PermissionForm.Parse(k => fields.FirstOrDefault(f => f.Key == k).Value, Array.Empty<PermissionRuleDto>(), PermissionCatalog.Categories, Stations);
        Send(("c|*|antenne", "all")).Should().ContainSingle().Which.Should().Be(new PermissionRuleDto("antenne.*"));
        Send(("c|*|antenne", "none")).Should().BeEmpty();
        Send(("c|RADIO|antenne", "all")).Should().ContainSingle().Which.Should().Be(new PermissionRuleDto("antenne.*", "RADIO"));
        Send(("c|RADIO|antenne", "none")).Should().ContainSingle().Which.Should().Be(new PermissionRuleDto("antenne.*", "RADIO", true));
        Send(("c|RADIO|antenne", "inherit")).Should().BeEmpty();
        Send(("c|*|antenne", "custom"), ("p|*|antenne.voir", "allow"), ("p|*|antenne.forcer", "deny"), ("p|*|antenne.piloter", "inherit"))
            .Should().BeEquivalentTo(new[] { new PermissionRuleDto(Perm.AntenneVoir), new PermissionRuleDto(Perm.AntenneForcer, null, true) });
        // Le detail ne compte que si le choix rapide est « personnalisé ».
        Send(("c|*|antenne", "none"), ("p|*|antenne.voir", "allow")).Should().BeEmpty();
    }

    [Fact]
    public void A_missing_field_keeps_the_previous_state_and_what_the_actor_lacks_is_greyed()
    {
        var rules = new[] { new PermissionRuleDto(Perm.AntenneForcer, "RADIO"), new PermissionRuleDto(Perm.AntenneVoir, "RADIO") };
        var actor = new AccountAccess(true, false, new[] { new PermissionRuleDto(Perm.AntenneVoir, "RADIO"), new PermissionRuleDto(Perm.AntennePiloter, "RADIO") });
        var blocks = PermissionForm.Build(rules, PermissionCatalog.Categories, Stations, actor);
        var radio = blocks.Single(b => b.Station == "RADIO").Categories.Single(c => c.Category.Code == "antenne");
        radio.Rows.Single(r => r.Permission.Code == Perm.AntenneForcer).CanAllow.Should().BeTrue("déjà accordé : on peut le laisser");
        radio.Rows.Single(r => r.Permission.Code == Perm.AntennePiloter).CanAllow.Should().BeTrue();
        radio.Rows.Single(r => r.Permission.Code == Perm.AntenneHeures).CanAllow.Should().BeFalse("pas détenu : grisé");
        radio.CanChooseAll.Should().BeFalse();
        blocks.Single(b => b.Station == "DEUX").Categories.Single(c => c.Category.Code == "antenne").Rows.Should().OnlyContain(r => !r.CanAllow);
        // Le navigateur n'envoie pas une radio desactivee cochee : l'etat precedent reste.
        var back = PermissionForm.Parse(k => k == radio.FieldName ? "custom" : null, rules, PermissionCatalog.Categories, Stations);
        back.Should().BeEquivalentTo(rules);
    }

    [Fact]
    public void Server_wide_permissions_have_no_place_in_a_station_block_and_stay_out_of_it()
    {
        var blocks = PermissionForm.Build(Array.Empty<PermissionRuleDto>(), PermissionCatalog.Categories, Stations, AccountAccess.Super);
        blocks[0].Station.Should().BeNull();
        var radio = blocks.Single(b => b.Station == "RADIO");
        radio.Categories.Should().NotContain(c => c.Category.Code == "comptes" || c.Category.Code == "serveur");
        radio.Categories.SelectMany(c => c.Rows).Should().OnlyContain(r => r.Permission.Scope == PermissionScope.Station);
        radio.Categories.Single(c => c.Category.Code == "stations").Rows.Should().NotContain(r => r.Permission.Code == Perm.StationsCreer);
        radio.Categories.Should().OnlyContain(c => c.Quick == PermissionForm.Inherit);
        blocks[0].Categories.Should().OnlyContain(c => c.Quick == PermissionForm.QuickNone);
    }

    [Fact]
    public void A_rule_on_a_vanished_station_or_application_stays_visible_or_kept()
    {
        var rules = new[] { new PermissionRuleDto(Perm.AntenneVoir, "PARTIE"), new PermissionRuleDto("applications.ancien") };
        PermissionForm.Build(rules, PermissionCatalog.Categories, Stations, AccountAccess.Super).Should().Contain(b => b.Station == "PARTIE");
        RoundTrip(rules).Should().Contain(new PermissionRuleDto("applications.ancien"));
        // Le joker des applications, sur un serveur qui en declare : il devient la categorie.
        var withApps = PermissionCatalog.WithApplications(new[] { ("wiki", "Wiki") });
        var joker = new[] { new PermissionRuleDto("applications.*") };
        RoundTrip(joker, withApps).Should().Contain(new PermissionRuleDto("applications.*"));
        // Sans application declaree : il reste tel quel.
        RoundTrip(joker).Should().Contain(new PermissionRuleDto("applications.*"));
    }
}

/// <summary>La page d'un compte en conditions reelles : Kestrel, SQLite, cookie, antiforgery ; ce que le balisage rendu envoie, comme un navigateur.</summary>
public sealed class AccountRightsPageTests : IAsyncLifetime
{
    private readonly TestDatabase _database = new();
    private ApiServer _api = null!;

    private RadioDbContext Db() => new(_database.Options);

    public async Task InitializeAsync()
    {
        using (var db = Db())
        {
            await db.Database.EnsureCreatedAsync();
            db.Stations.AddRange(new Station { Code = "RADIO", Name = "Radio Une", TimeZone = "Europe/Paris" }, new Station { Code = "DEUX", Name = "Radio Deux", TimeZone = "Europe/Paris" });
            await db.SaveChangesAsync();
        }
        var users = new UserService(Db);
        await users.UpsertAsync(new UserUpsertRequest("racine", "Racine", "motdepasse-0", UserRole.Admin, true, null));
        await users.UpsertAsync(new UserUpsertRequest("julie", "Julie", "motdepasse-1", UserRole.Host, true, new[] { "RADIO" }));
        await users.ChangeAsync(new UserUpsertRequest("chef", "Chef", "motdepasse-2", UserRole.Observer, true, null, false, new[]
        {
            new PermissionRuleDto("comptes.*"), new PermissionRuleDto(Perm.AntenneVoir, "RADIO"), new PermissionRuleDto(Perm.AntennePiloter, "RADIO"),
        }));
        await users.ChangeAsync(new UserUpsertRequest("neuf", "Neuf", "motdepasse-3", UserRole.Observer, true, null, false, Array.Empty<PermissionRuleDto>()));
        _api = await ApiServer.StartAsync(new ApiOptions("127.0.0.1", 0, "secret-de-test-suffisamment-long", LoginThrottle: new LoginThrottleOptions(MaxFailuresPerAccount: 1000, MaxFailuresPerAddress: 1000)),
            new ApiContext { Db = Db, VoiceTrackRoot = Path.GetTempPath(), ServerVersion = "test", MediaRoot = Path.GetTempPath() });
    }

    public async Task DisposeAsync()
    {
        await _api.DisposeAsync();
        _database.Dispose();
    }

    private async Task<AdminBrowser> SignedInAsync(string user, string password)
    {
        var b = new AdminBrowser(_api.BaseAddress);
        (await b.LoginAsync(user, password)).StatusCode.Should().Be(HttpStatusCode.Redirect);
        return b;
    }

    private async Task<UserDto> AccountAsync(string name) => (await new UserService(Db).ListAsync()).Single(u => u.Username == name);

    private static string Flash(string html) => WebUtility.HtmlDecode(Regex.Match(html, "<div class=\"flash[^\"]*\"[^>]*>.*?<div>(.*?)</div>", RegexOptions.Singleline).Groups[1].Value);

    /// <summary>Envoie le formulaire des droits tel que rendu, en changeant ces champs.</summary>
    private static async Task<HttpResponseMessage> SendRightsAsync(AdminBrowser b, string account, params (string Name, string Value)[] changes)
    {
        string page = "/admin/comptes/" + account;
        string html = await b.PageAsync(page);
        var fields = AdminBrowser.FormFields(html, "c|*|antenne");
        foreach (var (name, value) in changes)
        {
            fields.RemoveAll(f => f.Name == name);
            if (value.Length > 0) fields.Add((name, value));
        }
        string token = AdminBrowser.Token(html);
        var content = new FormUrlEncodedContent(fields.Select(f => new KeyValuePair<string, string>(f.Name, f.Value)).Append(new("__af", token)));
        return await b.Http.PostAsync($"{page}?handler=Rights", content);
    }

    [Fact]
    public async Task The_page_shows_categories_quick_choices_detail_and_station_exceptions_without_any_inline_style()
    {
        using var b = await SignedInAsync("racine", "motdepasse-0");
        string html = WebUtility.HtmlDecode(await b.PageAsync("/admin/comptes/julie"));
        html.Should().Contain("Ce que ce compte peut faire").And.Contain("Toutes les stations").And.Contain("Radio Une").And.Contain("Personnalisé").And.Contain("Autoriser").And.Contain("Refuser").And.Contain("Hériter");
        foreach (var category in PermissionCatalog.Categories) html.Should().Contain(category.Label);
        html.Should().Contain("Forcer la prise d'antenne").And.Contain("Copier les droits");
        html.Should().NotContain("style=").And.NotContain("<script").And.NotContain("Animateur").And.NotContain("Rôle");
        // Le resume dit ce que le compte peut faire reellement.
        html.Should().Contain("Antenne").And.Contain("— RADIO :").And.Contain("Voir l'antenne");
    }

    [Fact]
    public async Task Saving_the_form_as_rendered_changes_nothing()
    {
        using var b = await SignedInAsync("racine", "motdepasse-0");
        var before = await AccountAsync("julie");
        (await SendRightsAsync(b, "julie")).StatusCode.Should().Be(HttpStatusCode.Redirect);
        var after = await AccountAsync("julie");
        foreach (var p in PermissionCatalog.All)
            foreach (string? s in new[] { null, "RADIO", "DEUX" })
                after.Access().Can(p.Code, s).Should().Be(before.Access().Can(p.Code, s), $"{p.Code} {s}");
        after.Role.Should().Be(UserRole.Host);
        after.AllowedStations.Should().Equal("RADIO");
    }

    [Fact]
    public async Task Quick_choice_custom_detail_and_a_station_exception_all_apply_and_are_audited()
    {
        using var b = await SignedInAsync("racine", "motdepasse-0");
        var r = await SendRightsAsync(b, "neuf", ("c|*|antenne", "all"), ("c|*|piges", "custom"), ("p|*|piges.ecouter", "allow"), ("p|*|piges.telecharger", "deny"), ("c|DEUX|antenne", "none"), ("c|RADIO|cartwall", "all"));
        r.StatusCode.Should().Be(HttpStatusCode.Redirect);
        var neuf = (await AccountAsync("neuf")).Access();
        neuf.Can(Perm.AntenneForcer, "RADIO").Should().BeTrue();
        neuf.Can(Perm.AntenneVoir, "DEUX").Should().BeFalse("le refus de la station gagne");
        neuf.Can(Perm.PigesEcouter, "DEUX").Should().BeTrue();
        neuf.Can(Perm.PigesTelecharger, "RADIO").Should().BeFalse();
        neuf.Can(Perm.CartwallModifier, "RADIO").Should().BeTrue();
        neuf.Can(Perm.CartwallModifier, "DEUX").Should().BeFalse();

        string html = WebUtility.HtmlDecode(await b.PageAsync("/admin/comptes/neuf"));
        Flash(html).Should().Contain("moins d'une minute");
        html.Should().Contain("toutes les stations sauf DEUX");
        using var db = Db();
        var audit = await db.Audit.AsNoTracking().Where(a => a.Action == "user.upsert" && a.User == "racine").ToListAsync();
        audit.Should().ContainSingle(a => a.Success && a.Details!.Contains("allow antenne.*") && a.Details.Contains("deny antenne.* @DEUX") && a.Details.Contains("règles : 0 →"));
    }

    [Fact]
    public async Task Copying_from_another_account_gives_its_rules_never_the_flag_and_passes_the_guard()
    {
        using var racine = await SignedInAsync("racine", "motdepasse-0");
        (await racine.PostAsync("/admin/comptes/neuf", "/admin/comptes/neuf?handler=Copy", ("CopyFrom", "julie"))).StatusCode.Should().Be(HttpStatusCode.Redirect);
        (await AccountAsync("neuf")).Rules.Should().BeEquivalentTo((await AccountAsync("julie")).Rules);
        (await racine.PageAsync("/admin/comptes/neuf")).Should().NotContain("<option value=\"racine\"", "le drapeau ne se copie pas : pas de super administrateur dans la liste");

        // Chef ne detient pas tout ce que julie a : la copie est refusee, rien ne change.
        await new UserService(Db).ChangeAsync(new UserUpsertRequest("neuf", "Neuf", null, UserRole.Observer, true, null, false, Array.Empty<PermissionRuleDto>()));
        using var chef = await SignedInAsync("chef", "motdepasse-2");
        await chef.PostAsync("/admin/comptes/neuf", "/admin/comptes/neuf?handler=Copy", ("CopyFrom", "julie"));
        Flash(await chef.PageAsync("/admin/comptes/neuf")).Should().Contain("ne pouvez accorder que ce que vous détenez");
        (await AccountAsync("neuf")).Rules.Should().BeEmpty();
    }

    [Fact]
    public async Task An_account_is_created_without_any_right_or_by_copy()
    {
        using var b = await SignedInAsync("racine", "motdepasse-0");
        var created = await b.PostAsync("/admin/comptes", "/admin/comptes?handler=Create", ("NewUsername", "sans"), ("NewPassword", "motdepasse-9"), ("NewConfirm", "motdepasse-9"));
        created.Headers.Location!.OriginalString.Should().Be("/admin/comptes/sans");
        var sans = await AccountAsync("sans");
        sans.Rules.Should().BeEmpty();
        sans.IsSuperAdmin.Should().Be(false);
        sans.AllowedStations.Should().Equal(LegacyRoles.NoStation);
        WebUtility.HtmlDecode(await b.PageAsync("/admin/comptes/sans")).Should().Contain("aucun droit");
        using var nouveau = await SignedInAsync("sans", "motdepasse-9");
        WebUtility.HtmlDecode(await nouveau.PageAsync("/admin")).Should().Contain("aucune station");
        (await nouveau.PageAsync("/admin/telecharger")).Should().Contain("Télécharger", "ouvert à tout compte connecté");
        (await nouveau.GetAsync("/admin/comptes")).Headers.Location!.OriginalString.Should().StartWith(PageAccessFilter.RefusalPath);

        await b.PostAsync("/admin/comptes", "/admin/comptes?handler=Create", ("NewUsername", "copie"), ("NewCopyFrom", "julie"), ("NewPassword", "motdepasse-9"), ("NewConfirm", "motdepasse-9"));
        (await AccountAsync("copie")).Rules.Should().BeEquivalentTo((await AccountAsync("julie")).Rules);
    }

    [Fact]
    public async Task Only_a_super_administrator_sees_or_sends_the_flag_and_the_last_one_is_kept()
    {
        using var chef = await SignedInAsync("chef", "motdepasse-2");
        string asChef = await chef.PageAsync("/admin/comptes/julie");
        asChef.Should().NotContain("name=\"SuperInput\"");
        Regex.IsMatch(asChef, "name=\"c\\|\\*\\|antenne\"[^>]*value=\"all\"[^>]*disabled|value=\"all\"[^>]*name=\"c\\|\\*\\|antenne\"[^>]*disabled").Should().BeTrue("tout accorder demande de tout détenir : grisé");
        // Un formulaire forge : le serveur ignore le drapeau venu d'ailleurs que d'un super administrateur.
        await chef.PostAsync("/admin/comptes/julie", "/admin/comptes/julie?handler=Rights", ("SuperInput", "true"));
        (await AccountAsync("julie")).IsSuperAdmin.Should().Be(false);
        // Super administrateur : hors de portee, formulaire compris.
        string target = WebUtility.HtmlDecode(await chef.PageAsync("/admin/comptes/racine"));
        target.Should().Contain("Seul un super administrateur peut modifier un super administrateur").And.NotContain("name=\"c|*|antenne\"");
        await chef.PostAsync("/admin/comptes/racine", "/admin/comptes/racine?handler=Password", ("ResetPassword", "pirate-pirate"), ("ResetConfirm", "pirate-pirate"));
        (await new UserService(Db).CheckPasswordAsync("racine", "motdepasse-0")).Should().NotBeNull();
        await chef.PostAsync("/admin/comptes/racine", "/admin/comptes/racine?handler=Delete", ("ConfirmDelete", "true"));
        (await AccountAsync("racine")).IsEnabled.Should().BeTrue();

        using var racine = await SignedInAsync("racine", "motdepasse-0");
        (await racine.PageAsync("/admin/comptes/julie")).Should().Contain("name=\"SuperInput\"");
        await SendRightsAsync(racine, "julie", ("SuperInput", "true"));
        (await AccountAsync("julie")).IsSuperAdmin.Should().Be(true);
        WebUtility.HtmlDecode(await racine.PageAsync("/admin/comptes/julie")).Should().Contain("Super administrateur : tous les droits");
        // Retire : ses regles redeviennent effectives.
        await SendRightsAsync(racine, "julie", ("SuperInput", ""));
        (await AccountAsync("julie")).IsSuperAdmin.Should().Be(false);
        (await AccountAsync("julie")).Access().Can(Perm.AntennePiloter, "RADIO").Should().BeTrue();
    }

    [Fact]
    public async Task A_form_without_its_own_permission_is_refused_even_with_the_page_open()
    {
        await new UserService(Db).ChangeAsync(new UserUpsertRequest("lecteur", "Lecteur", "motdepasse-4", UserRole.Observer, true, null, false, new[] { new PermissionRuleDto(Perm.ComptesVoir) }));
        using var lecteur = await SignedInAsync("lecteur", "motdepasse-4");
        string html = WebUtility.HtmlDecode(await lecteur.PageAsync("/admin/comptes/julie"));
        html.Should().Contain("pas le droit de changer les droits").And.NotContain("Réinitialiser le mot de passe").And.NotContain("Supprimer le compte");
        html.Should().NotContain("Créer un compte");
        foreach (var (handler, fields) in new (string, (string, string)[])[]
        {
            ("Save", new[] { ("DisplayNameInput", "Piraté"), ("EnabledInput", "true") }),
            ("Rights", new[] { ("c|*|antenne", "all") }),
            ("Copy", new[] { ("CopyFrom", "chef") }),
            ("Password", new[] { ("ResetPassword", "motdepasse-pirate"), ("ResetConfirm", "motdepasse-pirate") }),
            ("TotpReset", new[] { ("ConfirmTotpReset", "true") }),
            ("Delete", new[] { ("ConfirmDelete", "true") }),
        })
        {
            var r = await lecteur.PostAsync("/admin/comptes/julie", $"/admin/comptes/julie?handler={handler}", fields);
            r.Headers.Location!.OriginalString.Should().StartWith(PageAccessFilter.RefusalPath, handler);
        }
        (await AccountAsync("julie")).DisplayName.Should().Be("Julie");
        var refusal = await lecteur.GetAsync("/admin/refus?droit=" + Perm.ComptesSupprimer);
        refusal.StatusCode.Should().Be(HttpStatusCode.Forbidden);
        WebUtility.HtmlDecode(await refusal.Content.ReadAsStringAsync()).Should().Contain("Supprimer un compte");
        // Un parametre invente n'est pas repris dans la page.
        (await (await lecteur.GetAsync("/admin/refus?droit=<script>")).Content.ReadAsStringAsync()).Should().NotContain("<script>");
    }

    [Fact]
    public async Task The_menu_shows_only_what_the_account_can_open_and_my_account_says_it()
    {
        await new UserService(Db).ChangeAsync(new UserUpsertRequest("etroit", "Étroit", "motdepasse-5", UserRole.Observer, true, null, false, new[] { new PermissionRuleDto(Perm.DiffusionSorties, "RADIO"), new PermissionRuleDto(Perm.ServeurJournal) }));
        using var b = await SignedInAsync("etroit", "motdepasse-5");
        string home = await b.PageAsync("/admin");
        home.Should().Contain("/admin/diffusion").And.Contain("/admin/journal").And.NotContain("/admin/comptes").And.NotContain("/admin/mediatheque").And.NotContain("/admin/stereotool");
        (await b.GetAsync("/admin/diffusion?station=RADIO")).StatusCode.Should().Be(HttpStatusCode.OK);
        (await b.GetAsync("/admin/diffusion?station=DEUX")).Headers.Location!.OriginalString.Should().StartWith(PageAccessFilter.RefusalPath, "le droit se juge sur la station");
        string mine = WebUtility.HtmlDecode(await b.PageAsync("/admin/mon-compte"));
        mine.Should().Contain("Ce que vous pouvez faire").And.Contain("Gérer les sorties").And.Contain("Lire le journal d'audit").And.Contain("moins d'une minute");
        mine.Should().NotContain("Rôle");
    }
}
