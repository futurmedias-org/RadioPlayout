using System.Net;
using System.Text.RegularExpressions;
using FluentAssertions;
using Microsoft.EntityFrameworkCore;
using Radio.Contracts;
using Radio.Server.Api;
using Radio.Server.Api.Security;
using Radio.Server.Core.Scheduling;
using Radio.Server.Core.VoiceTracking;
using Radio.Server.Data;
using Radio.Server.Tests.VoiceTracking;
using Xunit;

namespace Radio.Server.Tests.Admin;

/// <summary>
/// Page « Voice tracks » de l'administration web (complement ADR-0014 du 2026-11-02), Kestrel reel en mode « donnees seules » : visible de tout
/// compte connecte (animateur compris) sur ses stations, lecture seule (aucun formulaire hormis la deconnexion, ni script ni style en ligne),
/// voix a enregistrer par jour et par heure, emplacements vides avec leur contexte precedent → suivant.
/// </summary>
public sealed class VoiceTracksAdminPageTests : IAsyncLifetime
{
    private readonly TestDatabase _database = new();
    private readonly DbContextOptions<RadioDbContext> _options;
    private readonly string _root = Path.Combine(Path.GetTempPath(), "radio-admin-vt-" + Guid.NewGuid().ToString("N"));
    private readonly DateTime _hour = GridResolver.FloorHour(DateTime.UtcNow).AddDays(1);
    private VoiceSlotTestData.Seeded _radio = null!;
    private ApiServer? _api;

    public VoiceTracksAdminPageTests()
    {
        _options = _database.Options;
    }

    private RadioDbContext Db() => new(_options);

    public async Task InitializeAsync()
    {
        using (var db = Db()) await db.Database.EnsureCreatedAsync();
        _radio = await VoiceSlotTestData.SeedAsync(Db);
        await VoiceSlotTestData.SeedAsync(Db, "AUTRE", "Autre radio");
        var sched = new SchedulingService(Db);
        await sched.GenerateAsync(_radio.StationId, _hour, _hour.AddHours(2), new GenerationOptions(Seed: 5));
        var users = new UserService(Db);
        await users.UpsertAsync(new UserUpsertRequest("julie", "Julie", "motdepasse2", UserRole.Host, true, new[] { "RADIO" }));
        await users.UpsertAsync(new UserUpsertRequest("visiteur", "Visiteur", "motdepasse3", UserRole.Observer, true, null));
        _api = await ApiServer.StartAsync(new ApiOptions("127.0.0.1", 0, "secret-de-test-suffisamment-long"),
            new ApiContext { Db = Db, VoiceTrackRoot = Path.Combine(_root, "vt"), ServerVersion = "test" });
    }

    public async Task DisposeAsync()
    {
        if (_api is not null) await _api.DisposeAsync();
        _database.Dispose();
        try { Directory.Delete(_root, true); } catch (Exception) { }
    }

    private async Task<AdminBrowser> SignedInAsync(string user, string password)
    {
        var b = new AdminBrowser(_api!.BaseAddress);
        (await b.LoginAsync(user, password)).StatusCode.Should().Be(HttpStatusCode.Redirect);
        return b;
    }

    [Fact]
    public async Task Host_sees_what_is_left_to_record_by_day_and_hour_with_context_read_only()
    {
        // Une voix deja enregistree : elle ne figure plus parmi les emplacements a enregistrer.
        var hour = (await new SchedulingService(Db).GetHourAsync(_radio.StationId, _hour))!;
        var opening = hour.Entries.Single(e => e.VoiceSlotMs == VoiceSlotTestData.OpeningMs);
        var svc = new VoiceTrackService(Db, Path.Combine(_root, "vt"));
        await svc.RegisterAndInsertAsync(VoiceSlotTestData.Take(_radio.StationId, 9_000, DateTime.UtcNow, slot: opening.Id), VoiceSlotTestData.Wav(9_000));

        using var julie = await SignedInAsync("julie", "motdepasse2");
        var nav = await julie.PageAsync("/admin");
        nav.Should().Contain("href=\"/admin/voicetracks\"", "l'animateur voit la page sous la programmation");
        string html = WebUtility.HtmlDecode(await julie.PageAsync("/admin/voicetracks"));

        html.Should().Contain("Voice tracks").And.Contain("Par jour").And.Contain("Emplacements à enregistrer");
        html.Should().NotContain("<script").And.NotContain(" style=\"");
        Regex.Matches(html, "<form").Count.Should().Be(2, "lecture seule : seuls le bouton de déconnexion et le choix du thème sont des formulaires");
        // 3 emplacements vides sur les deux heures (celui de :30 de la premiere, les deux de la seconde) : 3 lignes « À ENREGISTRER ».
        Regex.Matches(html, "pill pill-warning\">À ENREGISTRER</span>").Count.Should().Be(3);
        html.Should().Contain("3 À ENREGISTRER");
        html.Should().Contain(VoiceSlotTestData.OpeningLabel, "l'emplacement de la seconde heure, encore vide");
        html.Should().Contain("Jingle station", "son précédent");
        html.Should().Contain("20 s").And.Contain("15 s");
        var local = TimeZoneInfo.ConvertTimeFromUtc(_hour, GridResolver.FindTimeZone("Europe/Paris"));
        html.Should().Contain($"{local.Hour:00} h : 1");
        html.Should().Contain(Radio.Server.Api.Admin.Pages.VoiceTracksModel.DayLabel(DateOnly.FromDateTime(local)));
        html.Should().Contain("NON GÉNÉRÉE", "les jours sans programmation sont dits");

        // Station non autorisee : refusee.
        var other = await julie.GetAsync("/admin/voicetracks?station=AUTRE");
        other.StatusCode.Should().Be(HttpStatusCode.Redirect);
        other.Headers.Location!.OriginalString.Should().StartWith("/admin/refus");

        // Observateur : lit aussi ; station sans programmation : rien a enregistrer.
        using var visitor = await SignedInAsync("visiteur", "motdepasse3");
        var empty = WebUtility.HtmlDecode(await visitor.PageAsync("/admin/voicetracks?station=AUTRE"));
        empty.Should().Contain("Aucune voix à enregistrer").And.Contain("À JOUR");
    }
}
