using System.Net;
using FluentAssertions;
using Microsoft.EntityFrameworkCore;
using Radio.Contracts;
using Radio.Server.Data;
using Radio.Server.Tests.Admin;
using Xunit;

namespace Radio.Server.Tests.Hosting;

/// <summary>
/// Page Stations de l'administration web avec plusieurs stations (ADR-0049) : etat et raison de chacune, flux, encodeurs, derniers incidents ;
/// creation a chaud, desactivation, nouvel essai d'une station en erreur, suppression avec le code tape ; CSP stricte, ni style ni script.
/// </summary>
public sealed class StationsAdminPageTests : IAsyncLifetime
{
    private readonly TestDatabase _database = new();
    private HostingTestBed _bed = null!;

    public async Task InitializeAsync()
    {
        _bed = new HostingTestBed(_database);
        if (!_bed.Available) return;
        await _bed.SeedAsync("RADIO", "PANNE");
        using (var db = _database.Db())
        {
            db.Incidents.Add(new IncidentRow { StationId = (await db.Stations.SingleAsync(s => s.Code == "RADIO")).Id, AtUtc = DateTime.UtcNow.AddMinutes(-3), Kind = "silence", Message = "Silence de 11 s à l'antenne" });
            await db.SaveChangesAsync();
        }
        _bed.FailingCode = "PANNE";
        await _bed.StartAsync();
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

    [SkippableFact]
    public async Task Stations_page_shows_states_reasons_streams_encoders_and_incidents_and_manages_stations()
    {
        Skip.IfNot(_bed.Available, "ffmpeg introuvable");
        using var b = await SignedInAsync();
        await HostingTestBed.EventuallyAsync(() => _bed.Icecast.LiveMounts.Contains("/radio"), "flux RADIO connecte");
        var response = await b.GetAsync("/admin/stations");
        response.Headers.GetValues("Content-Security-Policy").Single().Should().Be(Radio.Server.Api.Admin.AdminWeb.ContentSecurityPolicy);
        string raw = await response.Content.ReadAsStringAsync();
        raw.Should().NotContain("style=").And.NotContain("<script", "CSP : ni style en ligne ni script");
        var html = WebUtility.HtmlDecode(raw);
        html.Should().Contain("Plusieurs stations").And.Contain("À L'ANTENNE").And.Contain("EN ERREUR");
        html.Should().Contain("démarrage en échec : dossier de la station inaccessible (essai)");
        html.Should().Contain("https://flux.example.org/radio").And.Contain("EN DIFFUSION").And.Contain("Silence de 11 s à l'antenne");
        html.Should().Contain("Réessayer").And.Contain("Tapez « PANNE » pour confirmer");

        // Nouvel essai, la cause levee : a l'antenne.
        _bed.FailingCode = null;
        (await b.PostAsync("/admin/stations", "/admin/stations?handler=Retry", ("Code", "PANNE"))).StatusCode.Should().Be(HttpStatusCode.Redirect);
        (await _bed.HostingOfAsync(await _bed.LoginAsync(), "PANNE")).State.Should().Be(StationHostingStates.OnAir);

        // Creation : elle demarre a chaud.
        (await b.PostAsync("/admin/stations", "/admin/stations?handler=Create", ("Code", "AUTRE"), ("Name", "Autre radio"), ("TimeZone", "Europe/Paris"))).StatusCode.Should().Be(HttpStatusCode.Redirect);
        WebUtility.HtmlDecode(await b.PageAsync("/admin/stations")).Should().Contain("elle démarre sur ce serveur dans quelques secondes");
        using var admin = await _bed.LoginAsync();
        await HostingTestBed.EventuallyAsync(async () => (await _bed.HostingOfAsync(admin, "AUTRE")).State == StationHostingStates.OnAir, "AUTRE demarre");

        // Desactivation d'un clic : arretee.
        (await b.PostAsync("/admin/stations", "/admin/stations?handler=Toggle", ("Code", "AUTRE"), ("Enabled", "false"))).StatusCode.Should().Be(HttpStatusCode.Redirect);
        await HostingTestBed.EventuallyAsync(async () => (await _bed.HostingOfAsync(admin, "AUTRE")).State == StationHostingStates.Stopped, "AUTRE s'arrete");
        WebUtility.HtmlDecode(await b.PageAsync("/admin/stations")).Should().Contain("ARRÊTÉE").And.Contain("station désactivée");

        // Suppression : le code tape doit etre exact.
        (await b.PostAsync("/admin/stations", "/admin/stations?handler=Delete", ("Code", "AUTRE"), ("ConfirmCode", "autre"))).StatusCode.Should().Be(HttpStatusCode.Redirect);
        WebUtility.HtmlDecode(await b.PageAsync("/admin/stations")).Should().Contain("Tapez exactement le code « AUTRE »");
        using (var db = _database.Db()) (await db.Stations.AnyAsync(s => s.Code == "AUTRE")).Should().BeTrue("rien n'a ete supprime");
        (await b.PostAsync("/admin/stations", "/admin/stations?handler=Delete", ("Code", "AUTRE"), ("ConfirmCode", "AUTRE"))).StatusCode.Should().Be(HttpStatusCode.Redirect);
        using (var db = _database.Db())
        {
            (await db.Stations.AnyAsync(s => s.Code == "AUTRE")).Should().BeFalse();
            (await db.Audit.AsNoTracking().Where(a => a.Action == "station.delete").ToListAsync()).Should().ContainSingle(a => a.Success && a.Details!.Contains("AUTRE"));
        }
        (await _bed.HostingOfAsync(admin, "RADIO")).State.Should().Be(StationHostingStates.OnAir, "RADIO n'a pas ete touchee");

        // Les autres pages restent par station, avec les onglets « TENUE ICI » des stations a l'antenne.
        WebUtility.HtmlDecode(await b.PageAsync("/admin/diffusion?station=PANNE")).Should().Contain("TENUE ICI");
        WebUtility.HtmlDecode(await b.PageAsync("/admin")).Should().Contain("Stations à l'antenne");
    }
    /// <summary>Meme regle que la mediatheque : la page Stations porte des formulaires, elle ne se recharge plus seule ; apres une action, le suivi n'en montre aucun.</summary>
    [SkippableFact]
    public async Task A_station_that_starts_never_reloads_the_page_with_its_forms()
    {
        Skip.IfNot(_bed.Available, "ffmpeg introuvable");
        using var b = await SignedInAsync();
        var created = await b.PostAsync("/admin/stations", "/admin/stations?handler=Create", ("Code", "SUIVIE"), ("Name", "Radio suivie"), ("TimeZone", "Europe/Paris"));
        created.StatusCode.Should().Be(HttpStatusCode.Redirect);
        string followed = created.Headers.Location!.OriginalString;
        followed.Should().Contain("suivi=", "apres une action qui demarre une station, la page la suit");

        string live = WebUtility.HtmlDecode(await b.PageAsync(followed));
        live.Should().Contain("http-equiv=\"refresh\" content=\"3\"").And.NotContain("name=\"ConfirmCode\"").And.NotContain("Créer une station").And.NotContain("name=\"TimeZone\"");

        string plain = WebUtility.HtmlDecode(await b.PageAsync("/admin/stations"));
        plain.Should().NotContain("http-equiv=\"refresh\"", "une saisie en cours ne doit pas disparaitre").And.Contain("Créer une station").And.Contain("name=\"TimeZone\"");

        using var admin = await _bed.LoginAsync();
        await HostingTestBed.EventuallyAsync(async () => (await _bed.HostingOfAsync(admin, "SUIVIE")).State == StationHostingStates.OnAir, "SUIVIE demarre", 30);
        string finished = WebUtility.HtmlDecode(await b.PageAsync("/admin/stations?suivi=1"));
        finished.Should().NotContain("http-equiv=\"refresh\"", "plus rien ne bouge : plus rien a suivre").And.Contain("Créer une station", "la page complete revient toute seule");
    }
}
