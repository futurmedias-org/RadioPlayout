using System.Reflection;
using System.Text;
using System.Text.RegularExpressions;
using Microsoft.AspNetCore.Mvc.RazorPages;
using Microsoft.AspNetCore.Routing;
using Radio.Contracts;
using Radio.Server.Api;
using Radio.Server.Api.Admin;
using Radio.Server.Api.Oidc;
using Radio.Server.Api.Security;

/// <summary>
/// Toutes les routes du serveur C# et tous les gestionnaires de ses pages, chacun avec sa décision d'accès : une ligne « méthode adresse décision droits ». Relu par le test
/// <c>the_routes_and_their_decisions_are_those_of_the_c_sharp_server</c>.
/// </summary>
internal static class RouteTable
{
    public static async Task WriteAsync(string file)
    {
        using var db = new TempDb();
        string secret = Path.Combine(db.Dir, "wiki.secret");
        await File.WriteAllTextAsync(secret, "secret-de-test-assez-long-pour-etre-lu");
        var oidc = new OidcOptions("https://radio.example.org", "radio.example.org", new[] { new OidcClient("wiki", "https://wiki.example.org/retour", secret) });
        await using var api = await ApiServer.StartAsync(new ApiOptions("127.0.0.1", 0, "secret-de-test-suffisamment-long", Oidc: oidc),
            new ApiContext { Db = db.Db, VoiceTrackRoot = db.Dir, ServerVersion = "test", MediaRoot = db.Dir, UpdatesRoot = db.Dir });
        var lines = new SortedSet<string>(StringComparer.Ordinal);
        foreach (var endpoint in api.AllEndpoints.OfType<RouteEndpoint>())
        {
            string address = "/" + endpoint.RoutePattern.RawText!.TrimStart('/');
            if (endpoint.Metadata.GetMetadata<PageActionDescriptor>() is { } page) { Page(lines, address, page); continue; }
            var decision = endpoint.Metadata.GetMetadata<RouteDecision>();
            foreach (string method in endpoint.Metadata.GetMetadata<HttpMethodMetadata>()?.HttpMethods ?? new[] { "*" })
                lines.Add($"{method} {address} {decision?.Kind.ToString() ?? "AUCUNE"} {string.Join(' ', decision?.Permissions ?? Array.Empty<string>())}".TrimEnd());
        }
        await File.WriteAllLinesAsync(file, lines, new UTF8Encoding(false));
    }

    private static void Page(SortedSet<string> lines, string address, PageActionDescriptor page)
    {
        string model = Path.GetFileNameWithoutExtension(page.RelativePath) + "Model";
        var type = typeof(ApiServer).Assembly.GetTypes().Single(t => typeof(PageModel).IsAssignableFrom(t) && t.Name == model);
        foreach (var handler in type.GetMethods(BindingFlags.Public | BindingFlags.Instance | BindingFlags.DeclaredOnly))
        {
            var name = Regex.Match(handler.Name, "^On(Get|Post)(.*?)(Async)?$");
            if (!name.Success) continue;
            var (need, signedIn, open) = PageAccessFilter.Decision(type, handler);
            string kind = need is not null ? "Need " + string.Join(' ', need.AnyOf) : signedIn ? "SignedIn" : open ? "Public" : "AUCUNE";
            string which = name.Groups[2].Value.ToLowerInvariant();
            lines.Add($"PAGE {address} {name.Groups[1].Value.ToLowerInvariant()}{(which.Length > 0 ? ":" + which : "")} {kind}");
        }
    }
}
