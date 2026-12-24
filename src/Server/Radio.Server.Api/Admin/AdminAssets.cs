using System.Security.Cryptography;
using Microsoft.AspNetCore.Http;

namespace Radio.Server.Api.Admin;

/// <summary>
/// Fichiers statiques de l'administration web (feuille de style, polices sous SIL OFL 1.1 et leurs licences), incorpores a l'assemblage et
/// servis sous <c>/admin/assets/</c> : rien a deployer a cote du binaire, aucun CDN. Les pages les appellent avec <c>?v=</c> (empreinte du
/// contenu) : mise en cache d'un an, immuable.
/// </summary>
internal static class AdminAssets
{
    public const string RequestPath = "/admin/assets";

    private sealed record Asset(byte[] Content, string ContentType, string Version);

    private static readonly Lazy<IReadOnlyDictionary<string, Asset>> All = new(Load);

    private static IReadOnlyDictionary<string, Asset> Load()
    {
        var assembly = typeof(AdminAssets).Assembly;
        var map = new Dictionary<string, Asset>(StringComparer.Ordinal);
        foreach (string resource in assembly.GetManifestResourceNames().Where(n => n.StartsWith("admin-assets/", StringComparison.Ordinal)))
        {
            using var stream = assembly.GetManifestResourceStream(resource)!;
            using var buffer = new MemoryStream();
            stream.CopyTo(buffer);
            byte[] bytes = buffer.ToArray();
            string name = resource["admin-assets/".Length..];
            string type = Path.GetExtension(name).ToLowerInvariant() switch
            {
                ".css" => "text/css; charset=utf-8",
                ".ttf" => "font/ttf",
                ".woff2" => "font/woff2",
                ".svg" => "image/svg+xml",
                ".txt" => "text/plain; charset=utf-8",
                _ => "application/octet-stream",
            };
            map[name] = new Asset(bytes, type, Convert.ToHexString(SHA256.HashData(bytes))[..12].ToLowerInvariant());
        }
        return map;
    }

    /// <summary>Adresse versionnee d'un fichier (« /admin/assets/admin.css?v=… ») ; le nom seul s'il n'existe pas.</summary>
    public static string Url(string name) => All.Value.TryGetValue(name, out var a) ? $"{RequestPath}/{name}?v={a.Version}" : $"{RequestPath}/{name}";

    public static IResult Serve(string name, HttpContext ctx)
    {
        if (!All.Value.TryGetValue(name, out var a)) return Results.NotFound();
        string etag = $"\"{a.Version}\"";
        // Adresse versionnee : immuable ; polices (appelees par la feuille de style, nom fixe) : un jour ; le reste revalide.
        ctx.Response.Headers.CacheControl = ctx.Request.Query.ContainsKey("v") ? "public, max-age=31536000, immutable" : a.ContentType.StartsWith("font/", StringComparison.Ordinal) ? "public, max-age=86400" : "no-cache";
        if (ctx.Request.Headers.IfNoneMatch.ToString() == etag) return Results.StatusCode(StatusCodes.Status304NotModified);
        return Results.Bytes(a.Content, a.ContentType, entityTag: new Microsoft.Net.Http.Headers.EntityTagHeaderValue(etag));
    }
}
