using Radio.Contracts;

namespace Radio.Server.Api.Admin;

/// <summary>Un droit du formulaire : son etat a cette portee, et si cet acteur peut l'accorder.</summary>
public sealed record PermissionRowView(PermissionInfo Permission, string State, bool CanAllow, string FieldName);

/// <summary>Une categorie du formulaire : choix rapide et detail droit par droit.</summary>
public sealed record PermissionCategoryView(PermissionCategory Category, string Quick, bool CanChooseAll, IReadOnlyList<PermissionRowView> Rows, string FieldName, int GrantedCount);

/// <summary>Un bloc du formulaire : toutes les stations, ou les exceptions d'une station.</summary>
public sealed record PermissionBlockView(string Scope, string? Station, string? StationName, IReadOnlyList<PermissionCategoryView> Categories, bool HasRules);

/// <summary>
/// Formulaire des droits d'un compte, sans JavaScript : un bloc « toutes les stations » puis un bloc d'exceptions par station ; dans chaque bloc, un choix rapide par categorie et le detail droit par droit. Une regle en base
/// correspond a une case du formulaire : ce qu'on relit est ce qui s'applique. Un champ absent (radio desactivee parce que l'acteur ne detient pas ce droit) garde l'etat precedent. La garde reste celle du serveur
/// (<see cref="Security.UserService.ChangeAsync"/>) : griser ici n'est qu'une politesse.
/// </summary>
public static class PermissionForm
{
    public const string Inherit = "inherit";
    public const string Allow = "allow";
    public const string Deny = "deny";
    public const string QuickNone = "none";
    public const string QuickAll = "all";
    public const string QuickCustom = "custom";
    /// <summary>Portee « toutes les stations » dans les noms de champs.</summary>
    public const string AllScope = "*";

    public static string CategoryField(string scope, string category) => $"c|{scope}|{category}";
    public static string PermissionField(string scope, string code) => $"p|{scope}|{code}";

    /// <summary>Les blocs du formulaire pour ces regles ; <paramref name="actor"/> : ce qu'il peut accorder, le reste est grise.</summary>
    public static IReadOnlyList<PermissionBlockView> Build(IReadOnlyList<PermissionRuleDto> rules, IReadOnlyList<PermissionCategory> catalog, IReadOnlyList<(string Code, string Name)> stations, AccountAccess actor)
    {
        var blocks = new List<PermissionBlockView> { BuildBlock(AllScope, null, null, rules, catalog, actor) };
        var named = rules.Where(r => r.Station is not null).Select(r => r.Station!.ToUpperInvariant()).Distinct().ToList();
        foreach (var (code, name) in stations) blocks.Add(BuildBlock(code, code, name, rules, catalog, actor));
        // Regle sur une station qui n'existe plus : elle reste visible, on peut la retirer.
        foreach (string orphan in named.Where(n => !stations.Any(s => s.Code.Equals(n, StringComparison.OrdinalIgnoreCase)))) blocks.Add(BuildBlock(orphan, orphan, null, rules, catalog, actor));
        return blocks;
    }

    private static PermissionBlockView BuildBlock(string scope, string? station, string? name, IReadOnlyList<PermissionRuleDto> rules, IReadOnlyList<PermissionCategory> catalog, AccountAccess actor)
    {
        var mine = rules.Where(r => string.Equals(r.Station, station, StringComparison.OrdinalIgnoreCase)).ToList();
        var categories = new List<PermissionCategoryView>();
        foreach (var category in catalog)
        {
            var permissions = station is null ? category.Permissions : category.Permissions.Where(p => p.Scope == PermissionScope.Station).ToList();
            if (permissions.Count == 0) continue;
            string quick = QuickOf(category, permissions, mine, station);
            var rows = permissions.Select(p =>
            {
                string state = StateOf(p.Code, mine);
                return new PermissionRowView(p, state, state == Allow || actor.HoldsForGrant(p.Code, station), PermissionField(scope, p.Code));
            }).ToList();
            categories.Add(new PermissionCategoryView(category, quick, quick == QuickAll || rows.All(r => r.CanAllow), rows, CategoryField(scope, category.Code), rows.Count(r => r.State == Allow)));
        }
        return new PermissionBlockView(scope, station, name, categories, mine.Count > 0);
    }

    private static string StateOf(string code, IReadOnlyList<PermissionRuleDto> rules)
    {
        string state = Inherit;
        foreach (var rule in rules.Where(r => PermissionCatalog.Matches(r.Pattern, code)))
        {
            if (rule.Deny) return Deny;
            state = Allow;
        }
        return state;
    }

    private static string QuickOf(PermissionCategory category, IReadOnlyList<PermissionInfo> permissions, IReadOnlyList<PermissionRuleDto> rules, string? station)
    {
        var touching = rules.Where(r => r.Pattern == Perm.Everything || r.Pattern == category.Code + ".*" || category.Permissions.Any(p => p.Code == r.Pattern)).ToList();
        if (touching.Count == 0) return station is null ? QuickNone : Inherit;
        bool exact = touching.Any(r => !r.Pattern.EndsWith('*'));
        if (!exact && touching.All(r => !r.Deny)) return QuickAll;
        if (!exact && touching.All(r => r.Deny) && station is not null) return QuickNone;
        return QuickCustom;
    }

    /// <summary>
    /// Les regles qu'exprime un formulaire envoye. Sont gardees telles quelles les regles d'une application qui n'est plus declaree et d'une portee qui n'a pas de bloc : le formulaire n'en dit rien, elles n'ont pas a disparaitre.
    /// </summary>
    public static IReadOnlyList<PermissionRuleDto> Parse(Func<string, string?> form, IReadOnlyList<PermissionRuleDto> before, IReadOnlyList<PermissionCategory> catalog, IReadOnlyList<(string Code, string Name)> stations)
    {
        var result = new List<PermissionRuleDto>();
        foreach (var block in Build(before, catalog, stations, AccountAccess.Super))
        {
            foreach (var category in block.Categories)
            {
                string quick = Quick(form(category.FieldName), block.Station, category.Quick);
                string joker = category.Category.Code + ".*";
                switch (quick)
                {
                    case QuickAll:
                        result.Add(new PermissionRuleDto(joker, block.Station));
                        break;
                    case QuickNone when block.Station is not null:
                        result.Add(new PermissionRuleDto(joker, block.Station, Deny: true));
                        break;
                    case QuickCustom:
                        foreach (var row in category.Rows)
                        {
                            string state = form(row.FieldName) is Allow or Deny or Inherit ? form(row.FieldName)! : row.State;
                            if (state == Allow) result.Add(new PermissionRuleDto(row.Permission.Code, block.Station));
                            else if (state == Deny) result.Add(new PermissionRuleDto(row.Permission.Code, block.Station, Deny: true));
                        }
                        break;
                }
            }
        }
        // Droit d'une application retiree du serveur : le formulaire ne le montre pas, on le garde.
        var shown = catalog.SelectMany(c => c.Permissions).Select(p => p.Code).ToHashSet(StringComparer.Ordinal);
        foreach (var rule in before.Where(r => r.Pattern.StartsWith(PermissionCatalog.ApplicationsPrefix, StringComparison.Ordinal) && !shown.Contains(r.Pattern) && !(r.Pattern == PermissionCatalog.ApplicationsPrefix + "*" && catalog.Any(c => c.Code == PermissionCatalog.ApplicationsCategory))))
            if (!result.Contains(rule)) result.Add(rule);
        return result;
    }

    private static string Quick(string? value, string? station, string current)
        => value is QuickAll or QuickNone or QuickCustom ? value : value == Inherit && station is not null ? Inherit : current;
}
