using FluentAssertions;
using Radio.Contracts;
using Xunit;

namespace Radio.Server.Tests.Security;

/// <summary>Le catalogue et l'evaluation des regles, sans serveur : refuse par defaut, refus prioritaire, jokers, portee par station, passage par les anciens roles, resume en francais.</summary>
public sealed class PermissionCatalogTests
{
    private static AccountAccess Rules(params PermissionRuleDto[] rules) => new(true, false, rules);
    private static PermissionRuleDto Allow(string pattern, string? station = null) => new(pattern, station);
    private static PermissionRuleDto Deny(string pattern, string? station = null) => new(pattern, station, Deny: true);

    [Fact]
    public void Every_permission_is_unique_named_in_french_and_lives_in_its_category()
    {
        PermissionCatalog.All.Select(p => p.Code).Should().OnlyHaveUniqueItems();
        foreach (var category in PermissionCatalog.Categories)
        {
            category.Label.Should().NotBeNullOrWhiteSpace();
            category.Help.Should().NotBeNullOrWhiteSpace();
            foreach (var p in category.Permissions)
            {
                p.Code.Should().StartWith(category.Code + ".");
                p.Code.Should().MatchRegex("^[a-z_]+\\.[a-z_]+$", "un code est stable et s'écrit dans les valeurs de déploiement");
                p.Label.Should().NotBeNullOrWhiteSpace();
                p.Help.Should().NotBeNullOrWhiteSpace();
            }
        }
        // Tous les codes declares sont au catalogue, et inversement.
        var declared = typeof(Perm).GetFields().Where(f => f.IsLiteral && f.Name != nameof(Perm.Everything)).Select(f => (string)f.GetRawConstantValue()!).ToList();
        declared.Should().BeEquivalentTo(PermissionCatalog.All.Select(p => p.Code));
    }

    [Fact]
    public void The_brief_distinctions_exist()
    {
        // Ecouter et telecharger une pige, modifier et supprimer un media, piloter et forcer l'antenne : des droits distincts.
        new[] { Perm.PigesEcouter, Perm.PigesTelecharger, Perm.MediathequeModifier, Perm.MediathequeSupprimer, Perm.AntennePiloter, Perm.AntenneForcer }.Should().OnlyHaveUniqueItems();
        new[] { Perm.PigesEcouter, Perm.PigesTelecharger, Perm.MediathequeModifier, Perm.MediathequeSupprimer, Perm.AntennePiloter, Perm.AntenneForcer }.Should().OnlyContain(c => PermissionCatalog.Find(c) != null);
    }

    [Fact]
    public void Denied_by_default_and_a_disabled_account_has_nothing()
    {
        Rules().Can(Perm.AntenneVoir, "RADIO").Should().BeFalse();
        Rules().CanAnywhere(Perm.AntenneVoir).Should().BeFalse();
        Rules().CanSeeStation("RADIO").Should().BeFalse();
        new AccountAccess(false, false, new[] { Allow("*") }).Can(Perm.AntenneVoir, "RADIO").Should().BeFalse();
        new AccountAccess(false, true, Array.Empty<PermissionRuleDto>()).Can(Perm.AntenneVoir, "RADIO").Should().BeFalse("le drapeau ne sauve pas un compte désactivé");
        AccountAccess.None.CanEverywhere(Perm.AntenneVoir).Should().BeFalse();
    }

    [Fact]
    public void Exact_code_category_joker_and_everything_all_match()
    {
        Rules(Allow(Perm.AntenneVoir)).Can(Perm.AntenneVoir, "RADIO").Should().BeTrue();
        Rules(Allow(Perm.AntenneVoir)).Can(Perm.AntennePiloter, "RADIO").Should().BeFalse();
        Rules(Allow("antenne.*")).Can(Perm.AntenneForcer, "RADIO").Should().BeTrue();
        Rules(Allow("antenne.*")).Can(Perm.MediathequeVoir, "RADIO").Should().BeFalse();
        Rules(Allow("*")).Can(Perm.ComptesVoir).Should().BeTrue();
        PermissionCatalog.Matches("antenne.*", "antennes.voir").Should().BeFalse("le joker s'arrête au point");
        PermissionCatalog.Matches("applications.*", "applications.wiki").Should().BeTrue();
        PermissionCatalog.Matches("applications.wiki", "applications.wiki2").Should().BeFalse();
    }

    [Fact]
    public void An_explicit_refusal_wins_whatever_its_scope()
    {
        // Sur une station, le refus gagne sur l'autorisation de toutes les stations...
        var a = Rules(Allow("antenne.*"), Deny(Perm.AntenneForcer, "DEUX"));
        a.Can(Perm.AntenneForcer, "RADIO").Should().BeTrue();
        a.Can(Perm.AntenneForcer, "DEUX").Should().BeFalse();
        a.Can(Perm.AntenneForcer, "deux").Should().BeFalse("le code de station ne dépend pas de la casse");
        a.CanEverywhere(Perm.AntenneForcer).Should().BeFalse();
        a.CanAnywhere(Perm.AntenneForcer).Should().BeTrue();
        // ... et le refus de toutes les stations gagne sur l'autorisation d'une station.
        var b = Rules(Allow(Perm.AntenneVoir, "RADIO"), Deny(Perm.AntenneVoir));
        b.Can(Perm.AntenneVoir, "RADIO").Should().BeFalse();
        b.CanAnywhere(Perm.AntenneVoir).Should().BeFalse();
        // Un joker de refus, dans n'importe quel ordre.
        Rules(Deny("antenne.*", "RADIO"), Allow(Perm.AntenneVoir, "RADIO")).Can(Perm.AntenneVoir, "RADIO").Should().BeFalse();
        Rules(Allow(Perm.AntenneVoir, "RADIO"), Deny("*", "RADIO")).Can(Perm.AntenneVoir, "RADIO").Should().BeFalse();
    }

    [Fact]
    public void A_rule_on_a_station_says_nothing_of_the_others()
    {
        var a = Rules(Allow(Perm.AntenneVoir, "RADIO"));
        a.Can(Perm.AntenneVoir, "RADIO").Should().BeTrue();
        a.Can(Perm.AntenneVoir, "DEUX").Should().BeFalse();
        a.Can(Perm.AntenneVoir).Should().BeFalse("sans station, seules les règles de toutes les stations comptent");
        a.CanEverywhere(Perm.AntenneVoir).Should().BeFalse();
        a.CanSeeStation("RADIO").Should().BeTrue();
        a.CanSeeStation("DEUX").Should().BeFalse();
    }

    [Fact]
    public void A_super_administrator_bypasses_everything_even_a_refusal()
    {
        var s = new AccountAccess(true, true, new[] { Deny("*") });
        s.Can(Perm.AntenneForcer, "RADIO").Should().BeTrue();
        s.Can(Perm.ServeurStockage).Should().BeTrue();
        s.CanEverywhere(Perm.StationsSupprimer).Should().BeTrue();
        s.CanSeeStation("N-IMPORTE").Should().BeTrue();
    }

    [Fact]
    public void Rules_are_validated_a_typo_never_passes_for_a_rule_that_does_nothing()
    {
        foreach (string bad in new[] { "", "antenne", "antenne.voire", "antene.*", "antenne.voir.*", "**", "applications.", "applications.Wiki", "applications.wiki/x" })
            PermissionCatalog.IsValidPattern(bad).Should().BeFalse(bad);
        foreach (string good in new[] { "*", "antenne.*", Perm.AntenneVoir, "applications.*", "applications.wiki", "applications.mon-outil_2" })
            PermissionCatalog.IsValidPattern(good).Should().BeTrue(good);
        var typo = () => PermissionCatalog.Normalize(new[] { Allow("antenne.piloteur") });
        typo.Should().Throw<ArgumentException>().WithMessage("*antenne.piloteur*");
        var serverOnStation = () => PermissionCatalog.Normalize(new[] { Allow(Perm.ComptesVoir, "RADIO") });
        serverOnStation.Should().Throw<ArgumentException>().WithMessage("*tout le serveur*");
        // Un joker de categorie mixte se pose sur une station : il ne vaut que pour ce qui y a un sens.
        PermissionCatalog.Normalize(new[] { Allow("stations.*", "radio") }).Single().Should().Be(new PermissionRuleDto("stations.*", "RADIO"));
        // Meme motif, meme portee : le refus gagne, une seule ligne.
        PermissionCatalog.Normalize(new[] { Allow(Perm.AntenneVoir), Deny(Perm.AntenneVoir), Allow(Perm.AntenneVoir) }).Should().ContainSingle().Which.Deny.Should().BeTrue();
    }

    [Fact]
    public void The_command_line_form_of_a_rule_reads_back()
    {
        PermissionCatalog.Parse("antenne.*", deny: false).Should().Be(new PermissionRuleDto("antenne.*"));
        PermissionCatalog.Parse("piges.telecharger@RADIO", deny: true).Should().Be(new PermissionRuleDto("piges.telecharger", "RADIO", true));
        PermissionCatalog.Text(new PermissionRuleDto("piges.telecharger", "RADIO", true)).Should().Be("deny piges.telecharger @RADIO");
    }

    [Fact]
    public void Every_air_command_has_its_permission_as_the_old_role_gave_it()
    {
        foreach (string kind in Perm.AirCommands)
        {
            string needed = Perm.ForAirCommand(kind);
            bool hostHasIt = LegacyRoles.StationPermissions(UserRole.Host).Contains(needed);
            hostHasIt.Should().Be(!OldRoleRoutes.ProgrammerCommands.Contains(kind), $"{kind} : {needed}");
            LegacyRoles.StationPermissions(UserRole.Programmer).Should().Contain(needed);
            LegacyRoles.StationPermissions(UserRole.Observer).Should().NotContain(needed);
        }
        Perm.ForAirCommand("InconnueDuContrat").Should().Be(Perm.AntennePiloter, "le serveur la refuse ensuite comme inconnue, à qui peut piloter");
    }

    public static IEnumerable<object[]> OldAccounts()
    {
        foreach (var role in new[] { UserRole.Observer, UserRole.Host, UserRole.Programmer, UserRole.Admin })
        {
            yield return new object[] { role, Array.Empty<string>() };
            yield return new object[] { role, new[] { "RADIO" } };
            yield return new object[] { role, new[] { "DEUX", "RADIO" } };
        }
    }

    [Theory]
    [MemberData(nameof(OldAccounts))]
    public void Deducing_gives_back_the_old_role_and_stations_of_a_migrated_account(UserRole role, string[] stations)
    {
        var access = LegacyRoles.Access(role, stations);
        var (deducedRole, deducedStations) = LegacyRoles.Deduce(access, new[] { "RADIO", "DEUX", "AUTRE" });
        deducedRole.Should().Be(role);
        deducedStations.Should().BeEquivalentTo(stations);
    }

    [Fact]
    public void Deducing_never_says_more_than_the_rules()
    {
        // Un refus sur un seul droit : l'animateur n'est plus couvert, reste l'observateur.
        var host = new AccountAccess(true, false, LegacyRoles.Rules(UserRole.Host, null).Append(Deny(Perm.PigesTelecharger)).ToList());
        LegacyRoles.Deduce(host, new[] { "RADIO" }).Role.Should().Be(UserRole.Observer);
        // Rien de couvert : pour une ancienne image, aucune station.
        var bits = Rules(Allow(Perm.AntennePiloter, "RADIO"));
        var (role, stations) = LegacyRoles.Deduce(bits, new[] { "RADIO" });
        role.Should().Be(UserRole.Observer);
        stations.Should().Equal(LegacyRoles.NoStation);
        // Tout l'administrateur par station partout, sans ce qui etait propre a l'administrateur de tout le serveur : ses stations sont nommees.
        var almost = new AccountAccess(true, false, LegacyRoles.Rules(UserRole.Admin, null));
        var (r2, s2) = LegacyRoles.Deduce(almost, new[] { "RADIO", "DEUX" });
        r2.Should().Be(UserRole.Admin);
        s2.Should().Equal("DEUX", "RADIO");
        // Couvert sur une station seulement : seulement elle.
        var mixed = new AccountAccess(true, false, LegacyRoles.Rules(UserRole.Programmer, new[] { "RADIO" }).Concat(LegacyRoles.Rules(UserRole.Host, new[] { "DEUX" })).ToList());
        var (r3, s3) = LegacyRoles.Deduce(mixed, new[] { "RADIO", "DEUX" });
        r3.Should().Be(UserRole.Programmer);
        s3.Should().Equal("RADIO");
        // Un droit d'application en moins ne change pas l'ancien role.
        var noApps = new AccountAccess(true, false, LegacyRoles.Rules(UserRole.Host, null).Where(r => !r.Pattern.StartsWith("applications")).ToList());
        LegacyRoles.Deduce(noApps, Array.Empty<string>()).Role.Should().Be(UserRole.Host);
    }

    [Fact]
    public void A_client_facing_an_old_server_falls_back_on_the_role()
    {
        var dto = new UserDto(1, "julie", "Julie", UserRole.Host, true, new[] { "RADIO" }, null);
        var access = dto.Access();
        access.Can(Perm.AntennePiloter, "RADIO").Should().BeTrue();
        access.Can(Perm.AntennePiloter, "DEUX").Should().BeFalse();
        access.Can(Perm.AntenneHeures, "RADIO").Should().BeFalse();
        new UserDto(2, "chef", "Chef", UserRole.Admin, true, Array.Empty<string>(), null).Access().IsSuperAdmin.Should().BeTrue();
        // Serveur 1.21 : les regles decident, pas le role.
        new UserDto(3, "x", "X", UserRole.Admin, true, Array.Empty<string>(), null, false, Array.Empty<PermissionRuleDto>()).Access().CanAnywhere(Perm.AntenneVoir).Should().BeFalse();
    }

    [Fact]
    public void The_summary_says_what_the_account_can_really_do_in_french()
    {
        var a = Rules(Allow("antenne.*"), Deny(Perm.AntenneForcer, "DEUX"), Allow(Perm.PigesEcouter, "RADIO"), Allow(Perm.ServeurJournal), Deny(Perm.AntenneHeures));
        var lines = AccessSummary.Lines(a, new[] { "RADIO", "DEUX" });
        lines.Should().Contain(l => l.Category == "Antenne" && l.Where == "toutes les stations" && l.Labels.Contains("Voir l'antenne") && !l.Labels.Contains("Forcer la prise d'antenne"));
        lines.Should().Contain(l => l.Category == "Antenne" && l.Where == "toutes les stations sauf DEUX" && l.Labels.Contains("Forcer la prise d'antenne"));
        lines.Should().NotContain(l => l.Labels.Contains("Charger ou retirer une heure"), "refusé partout");
        lines.Should().Contain(l => l.Category == "Piges" && l.Where == "RADIO" && l.Labels.Single() == "Écouter une pige");
        lines.Should().Contain(l => l.Category == "Serveur" && l.Where == "tout le serveur");
        AccessSummary.Sentence(a, lines).Should().BeNull();
        AccessSummary.Sentence(AccountAccess.Super, AccessSummary.Lines(AccountAccess.Super, Array.Empty<string>())).Should().Contain("Super administrateur");
        AccessSummary.Sentence(Rules(), AccessSummary.Lines(Rules(), Array.Empty<string>())).Should().Contain("aucun droit");
        AccessSummary.StationsText(Rules(Allow(Perm.AntenneVoir, "RADIO")), new[] { "RADIO", "DEUX" }).Should().Be("RADIO");
        AccessSummary.StationsText(Rules(Allow(Perm.AntenneVoir)), new[] { "RADIO", "DEUX" }).Should().Be("toutes");
        AccessSummary.StationsText(Rules(Allow(Perm.ComptesVoir)), new[] { "RADIO" }).Should().Be("aucune");
    }

    [Fact]
    public void Declared_applications_become_permissions()
    {
        var catalog = PermissionCatalog.WithApplications(new[] { ("wiki", "Wiki") });
        catalog.Should().HaveCount(PermissionCatalog.Categories.Count + 1);
        catalog[^1].Permissions.Single().Code.Should().Be("applications.wiki");
        catalog[^1].Permissions.Single().Scope.Should().Be(PermissionScope.Server);
        PermissionCatalog.WithApplications(Array.Empty<(string, string)>()).Should().BeSameAs(PermissionCatalog.Categories);
        Rules(Allow("applications.*")).Can(Perm.Application("wiki")).Should().BeTrue();
        Rules(Allow("applications.wiki")).Can(Perm.Application("autre")).Should().BeFalse();
    }
}
