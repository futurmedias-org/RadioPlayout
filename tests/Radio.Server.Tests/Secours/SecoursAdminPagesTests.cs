using System.Net;
using System.Text.RegularExpressions;
using FluentAssertions;
using Microsoft.EntityFrameworkCore;
using Radio.Server.Data;
using Radio.Server.Tests.Admin;
using Radio.Server.Tests.Hosting;
using Xunit;

namespace Radio.Server.Tests.Secours;

/// <summary>
/// Incident reel : la sortie locale d'une station a ete desactivee depuis l'administration, le secours est reste deux heures sans source et rien ne le disait. La sortie est marquee, la perdre
/// demande un second geste qui dit la consequence, et le tableau de bord dit que le secours est inactif et pourquoi. RADIO est couverte, AUTRE non.
/// </summary>
public sealed class SecoursAdminPagesTests : IAsyncLifetime
{
    private readonly TestDatabase _database = new();
    private HostingTestBed _bed = null!;

    public async Task InitializeAsync()
    {
        _bed = new HostingTestBed(_database) { SecoursStations = "RADIO" };
        if (!_bed.Available) return;
        await _bed.SeedAsync("RADIO", "AUTRE");
        await _bed.StartAsync();
        await HostingTestBed.EventuallyAsync(async () =>
        {
            using var db = _database.Db();
            return await db.EncoderProfiles.CountAsync() == 2;
        }, "les sorties de l'Icecast maison sont creees", 30);
    }

    public async Task DisposeAsync()
    {
        await _bed.DisposeAsync();
        _database.Dispose();
    }

    private async Task<AdminBrowser> SignedInAsync()
    {
        var b = new AdminBrowser(_bed.Api!.BaseAddress);
        (await b.LoginAsync("admin", "motdepasse1")).StatusCode.Should().Be(HttpStatusCode.Redirect);
        return b;
    }

    private async Task<long> FeedIdAsync(string code = "RADIO")
    {
        using var db = _database.Db();
        int station = await db.Stations.Where(s => s.Code == code).Select(s => s.Id).SingleAsync();
        return await db.EncoderProfiles.Where(p => p.StationId == station).Select(p => p.Id).SingleAsync();
    }

    private async Task<bool> EnabledAsync(long id)
    {
        using var db = _database.Db();
        return await db.EncoderProfiles.Where(p => p.Id == id).Select(p => p.IsEnabled).SingleAsync();
    }

    [SkippableFact]
    public async Task The_output_that_feeds_the_secours_is_marked_and_disabling_it_takes_a_second_gesture_that_says_the_consequence()
    {
        Skip.IfNot(_bed.Available, "ffmpeg introuvable");
        using var b = await SignedInAsync();
        long feed = await FeedIdAsync();
        string sortie = $"/admin/diffusion/sortie?station=RADIO&id={feed}";

        // Liste : marquee, et le bouton mene au second geste au lieu de desactiver.
        string list = WebUtility.HtmlDecode(await b.PageAsync("/admin/diffusion?station=RADIO"));
        list.Should().Contain("ALIMENTE LE SECOURS").And.Contain("Désactiver…").And.Contain(sortie + "#desactiver").And.NotContain("name=\"Enable\" value=\"false\"");
        list.Should().NotContain("Flux de secours sans source", "tout va bien");

        // Une station qui n'est pas couverte n'en parle pas : le bouton agit tout de suite.
        string other = WebUtility.HtmlDecode(await b.PageAsync("/admin/diffusion?station=AUTRE"));
        other.Should().NotContain("SECOURS").And.Contain("name=\"Enable\" value=\"false\"");

        // Un formulaire forge, ou une page ouverte avant : pas de desactivation d'un clic.
        var forged = await b.PostAsync("/admin/diffusion?station=RADIO", "/admin/diffusion?station=RADIO&handler=Toggle", ("OutputId", feed.ToString()), ("Enable", "false"));
        forged.StatusCode.Should().Be(HttpStatusCode.Redirect);
        forged.Headers.Location!.OriginalString.Should().Contain("#desactiver");
        (await EnabledAsync(feed)).Should().BeTrue();

        // Fiche : elle dit ce qu'elle est et ce que coute de la perdre.
        string page = WebUtility.HtmlDecode(await b.PageAsync(sortie));
        page.Should().Contain("Cette sortie alimente le flux de secours").And.Contain("id=\"desactiver\"").And.Contain("rien ne prend le relais").And.Contain("name=\"ConfirmSecours\"");

        var unconfirmed = await b.PostAsync(sortie, sortie + "&handler=Disable");
        unconfirmed.StatusCode.Should().Be(HttpStatusCode.Redirect);
        (await EnabledAsync(feed)).Should().BeTrue("sans la case, rien ne change");

        var confirmed = await b.PostAsync(sortie, sortie + "&handler=Disable", ("ConfirmSecours", "true"));
        confirmed.StatusCode.Should().Be(HttpStatusCode.Redirect);
        (await EnabledAsync(feed)).Should().BeFalse();
        using (var db = _database.Db())
            (await db.Audit.AsNoTracking().Where(a => a.Action == "output.save").ToListAsync()).Should().Contain(a => a.Details!.Contains("flux de secours sans source"));

        // Les pages le disent, et le tableau de bord dit pourquoi.
        string after = WebUtility.HtmlDecode(await b.PageAsync("/admin/diffusion?station=RADIO"));
        after.Should().Contain("Flux de secours sans source").And.Contain("SECOURS SANS SOURCE").And.Contain("est désactivée");
        WebUtility.HtmlDecode(await b.PageAsync(sortie)).Should().Contain("Flux de secours sans source").And.NotContain("id=\"desactiver\"", "plus rien a perdre : elle est deja desactivee");

        string dashboard = WebUtility.HtmlDecode(await b.PageAsync("/admin?station=RADIO"));
        dashboard.Should().Contain("Secours inactif").And.Contain("La sortie").And.Contain("vers /radio est désactivée").And.Contain("n'a plus de source");
        dashboard.Should().Contain("Radio RADIO demande votre attention").And.Contain("INACTIF");
        dashboard.Should().NotContain("127.0.0.1", "aucune adresse, un compte qui ne voit pas la Diffusion lit aussi cette page");
        WebUtility.HtmlDecode(await b.PageAsync("/admin?station=AUTRE")).Should().NotContain("Secours inactif", "la fiche ne parle que de sa station").And.Contain("Flux de secours", "le tableau d'antenne, si");

        // Reactivee : tout revient, sans second geste.
        var enable = await b.PostAsync("/admin/diffusion?station=RADIO", "/admin/diffusion?station=RADIO&handler=Toggle", ("OutputId", feed.ToString()), ("Enable", "true"));
        enable.StatusCode.Should().Be(HttpStatusCode.Redirect);
        WebUtility.HtmlDecode(await b.PageAsync("/admin/diffusion?station=RADIO")).Should().Contain("Le flux de secours retrouve sa source").And.Contain("ALIMENTE LE SECOURS");
        string healthy = WebUtility.HtmlDecode(await b.PageAsync("/admin?station=RADIO"));
        healthy.Should().NotContain("Secours inactif").And.Contain("PRÊT");
    }

    [SkippableFact]
    public async Task Saving_the_form_so_that_the_secours_loses_its_source_asks_for_the_same_gesture_and_keeps_the_input()
    {
        Skip.IfNot(_bed.Available, "ffmpeg introuvable");
        using var b = await SignedInAsync();
        long feed = await FeedIdAsync();
        string sortie = $"/admin/diffusion/sortie?station=RADIO&id={feed}";
        var fields = AdminBrowser.FormFields(await b.PageAsync(sortie), "Input.Name", "Input.IsEnabled");
        fields.Should().NotContain(f => f.Name == "Input.IsEnabled", "la case decochee ne part pas");

        var refused = await b.PostAsync(sortie, sortie + "&handler=Save", fields.ToArray());
        refused.StatusCode.Should().Be(HttpStatusCode.OK);
        string html = WebUtility.HtmlDecode(await refused.Content.ReadAsStringAsync());
        html.Should().Contain("Rien n'est enregistré").And.Contain("name=\"ConfirmSecours\"").And.Contain("Je comprends");
        Regex.IsMatch(html, "name=\"Input.IsEnabled\"[^>]*checked").Should().BeFalse("ce qui a ete saisi reste");
        (await EnabledAsync(feed)).Should().BeTrue();

        // Deplacer la sortie vers un autre montage la fait sortir du repli aussi.
        var moved = fields.Where(f => f.Name != "Input.Mount").Append(("Input.Mount", "/ailleurs")).Append(("Input.IsEnabled", "true")).ToArray();
        (await b.PostAsync(sortie, sortie + "&handler=Save", moved)).StatusCode.Should().Be(HttpStatusCode.OK, "meme second geste");

        var confirmed = await b.PostAsync(sortie, sortie + "&handler=Save", fields.Append(("ConfirmSecours", "true")).ToArray());
        confirmed.StatusCode.Should().Be(HttpStatusCode.Redirect);
        (await EnabledAsync(feed)).Should().BeFalse();
    }

    [SkippableFact]
    public async Task Deleting_it_says_the_consequence_on_the_box_that_confirms()
    {
        Skip.IfNot(_bed.Available, "ffmpeg introuvable");
        using var b = await SignedInAsync();
        long feed = await FeedIdAsync();
        string sortie = $"/admin/diffusion/sortie?station=RADIO&id={feed}";
        WebUtility.HtmlDecode(await b.PageAsync(sortie)).Should().Contain("et la perte du flux de secours");
        WebUtility.HtmlDecode(await b.PageAsync($"/admin/diffusion/sortie?station=AUTRE&id={await FeedIdAsync("AUTRE")}")).Should().NotContain("alimente le flux de secours", "AUTRE n'est pas couverte").And.NotContain("perte du flux de secours");

        var delete = await b.PostAsync(sortie, sortie + "&handler=Delete", ("ConfirmDelete", "true"));
        delete.StatusCode.Should().Be(HttpStatusCode.Redirect);
        string list = WebUtility.HtmlDecode(await b.PageAsync("/admin/diffusion?station=RADIO"));
        list.Should().Contain("La station n'a plus de flux de secours").And.Contain("Aucune sortie vers /radio");
    }

    /// <summary>Une sortie externe relayee depuis ce montage (ADR-0051) tombe avec lui : le second geste le dit, avec son nom.</summary>
    [SkippableFact]
    public async Task The_second_gesture_names_the_outputs_relayed_from_this_mount()
    {
        Skip.IfNot(_bed.Available, "ffmpeg introuvable");
        using var b = await SignedInAsync();
        long feed = await FeedIdAsync();
        var outputs = new Radio.Server.Core.Encoders.EncoderProfileService(_database.Db);
        EncoderProfileRow web;
        using (var db = _database.Db()) web = await db.EncoderProfiles.AsNoTracking().SingleAsync(p => p.Id == feed);
        var external = await outputs.SaveAsync(web.ToDto() with { Id = 0, Name = "externe", Host = "flux.example.org", Mount = "/flux" });
        await outputs.SetRelayAsync(web.StationId, external.Name, "/radio");

        string page = WebUtility.HtmlDecode(await b.PageAsync($"/admin/diffusion/sortie?station=RADIO&id={feed}"));
        page.Should().Contain("La sortie « externe », relayée depuis ce montage, n'aura plus de source");
        WebUtility.HtmlDecode(await b.PageAsync("/admin/diffusion?station=RADIO")).Should().Contain("Désactiver…", "la sortie relayee n'alimente pas le secours : seule la source demande le second geste");
    }

    [SkippableFact]
    public async Task A_disabled_station_says_nothing_of_its_secours()
    {
        Skip.IfNot(_bed.Available, "ffmpeg introuvable");
        using var b = await SignedInAsync();
        using (var db = _database.Db())
        {
            int id = await db.Stations.Where(s => s.Code == "RADIO").Select(s => s.Id).SingleAsync();
            await db.EncoderProfiles.Where(p => p.StationId == id).ExecuteUpdateAsync(u => u.SetProperty(p => p.IsEnabled, false));
            await db.Stations.Where(s => s.Code == "RADIO").ExecuteUpdateAsync(u => u.SetProperty(s => s.IsEnabled, false));
        }
        WebUtility.HtmlDecode(await b.PageAsync("/admin?station=RADIO")).Should().NotContain("Secours inactif", "arretee, son secours aussi : il n'a rien a proteger");
    }

    [SkippableFact]
    public async Task An_account_limited_to_another_station_reads_nothing_about_it()
    {
        Skip.IfNot(_bed.Available, "ffmpeg introuvable");
        await new Radio.Server.Api.Security.UserService(_database.Db).UpsertAsync(new Radio.Contracts.UserUpsertRequest("limite", "Limité", "motdepasse9", Radio.Contracts.UserRole.Observer, true, new[] { "AUTRE" }));
        using (var db = _database.Db()) await db.EncoderProfiles.ExecuteUpdateAsync(u => u.SetProperty(p => p.IsEnabled, false));
        using var b = new AdminBrowser(_bed.Api!.BaseAddress);
        (await b.LoginAsync("limite", "motdepasse9")).StatusCode.Should().Be(HttpStatusCode.Redirect);
        WebUtility.HtmlDecode(await b.PageAsync("/admin")).Should().NotContain("Secours").And.NotContain("/radio");
    }
}
