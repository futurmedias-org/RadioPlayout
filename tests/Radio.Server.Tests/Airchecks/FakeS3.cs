using System.Collections.Concurrent;
using System.Globalization;
using System.Net;
using System.Security;
using System.Security.Cryptography;
using System.Security.Cryptography.X509Certificates;
using System.Text;
using Microsoft.AspNetCore.Builder;
using Microsoft.AspNetCore.Hosting;
using Microsoft.AspNetCore.Hosting.Server;
using Microsoft.AspNetCore.Hosting.Server.Features;
using Microsoft.AspNetCore.Http;
using Microsoft.Extensions.DependencyInjection;
using Microsoft.Extensions.Logging;
using Radio.Server.Core.Airchecks;

namespace Radio.Server.Tests.Airchecks;

/// <summary>
/// Faux service S3 en memoire pour les tests (ADR-0057) : un vrai serveur HTTP sur la boucle locale, que le vrai SDK attaque (signature, XML, en-tetes). Aucun vrai service, aucune vraie cle. Il fait ce qu'un service
/// fait (Content-MD5 verifie, ETag MD5, ETag composite des envois en parties, plages, inventaire pagine) et sait mal se conduire a la demande : coupure en cours d'envoi, contenu altere, ETag opaque, refus, silence.
/// </summary>
internal sealed class FakeS3 : IAsyncDisposable
{
    public const string AccessKey = "CLE-ACCES-DE-TEST";
    /// <summary>Ne doit apparaitre nulle part ailleurs que dans la memoire du client : le SDK ne l'envoie jamais, il signe avec.</summary>
    public const string SecretKey = "cle-SECRETE-de-test/0123456789+abcdef";
    public const string Bucket = "piges-test";

    public sealed record StoredObject(byte[] Data, string ETag, DateTime LastModifiedUtc, string? ContentType);
    public sealed record Received(string Method, string Path, string Query, string Headers, long Bytes);

    private sealed class Upload
    {
        public required string Key;
        public DateTime Initiated = DateTime.UtcNow;
        public readonly ConcurrentDictionary<int, byte[]> Parts = new();
    }

    private readonly WebApplication _app;
    private readonly ConcurrentQueue<Received> _received = new();
    private readonly ConcurrentDictionary<string, Upload> _uploads = new();
    private int _nextUpload;

    private FakeS3(WebApplication app) => _app = app;

    public int Port { get; private set; }
    public bool Tls { get; private set; }
    public string Endpoint => $"{(Tls ? "https" : "http")}://127.0.0.1:{Port}";
    public ConcurrentDictionary<string, StoredObject> Objects { get; } = new(StringComparer.Ordinal);
    public IReadOnlyList<Received> Requests => _received.ToList();
    public IReadOnlyCollection<string> OpenUploads => _uploads.Values.Select(u => u.Key).ToList();

    /// <summary>Plus rien ne repond : connexion coupee a chaque requete.</summary>
    public bool Down { get; set; }
    /// <summary>La requete reste sans reponse jusqu'a l'annulation du client.</summary>
    public bool Hang { get; set; }
    /// <summary>Le service ecrit autre chose que ce qu'il recoit : meme taille, contenu altere, ETag de ce qu'il a ecrit.</summary>
    public bool CorruptOnWrite { get; set; }
    /// <summary>ETag qui n'est pas une empreinte (chiffrement cote service) ; le contenu est juste.</summary>
    public bool OpaqueETag { get; set; }
    /// <summary>Nombre d'ecritures a couper en cours de route, apres <see cref="DropAfterBytes"/> octets recus (le SDK refait un essai de lui-meme).</summary>
    public int DropWrites { get; set; }
    public long DropAfterBytes { get; set; } = 100_000;
    /// <summary>La partie de ce numero fait echouer l'envoi (une seule fois).</summary>
    public int? FailNextPart { get; set; }
    /// <summary>Reponse imposee pour une methode : (statut, code d'erreur S3). « PUT », « GET », « HEAD », « DELETE », « LIST », « POST ».</summary>
    public ConcurrentDictionary<string, (int Status, string Code)> Refuse { get; } = new();
    /// <summary>Taille d'une page d'inventaire : les tests forcent la pagination.</summary>
    public int ListPageSize { get; set; } = 1000;
    /// <summary>Hote attendu en style d'hote virtuel ; null : style de chemin, le bucket est le premier segment.</summary>
    public string? VirtualHost { get; set; }

    /// <param name="tls">HTTPS avec un certificat de test : le chemin normal d'un vrai service.</param>
    public static async Task<FakeS3> StartAsync(bool tls = false)
    {
        var builder = WebApplication.CreateBuilder();
        builder.Logging.ClearProviders();
        builder.WebHost.ConfigureKestrel(k =>
        {
            k.Limits.MaxRequestBodySize = null;
            k.Listen(IPAddress.Loopback, 0, l => { if (tls) l.UseHttps(TestCertificate()); });
        });
        var app = builder.Build();
        var fake = new FakeS3(app) { Tls = tls };
        app.Run(fake.HandleAsync);
        await app.StartAsync();
        fake.Port = new Uri(app.Services.GetRequiredService<IServer>().Features.Get<IServerAddressesFeature>()!.Addresses.First()).Port;
        return fake;
    }

    private static X509Certificate2 TestCertificate()
    {
        using var key = ECDsa.Create(ECCurve.NamedCurves.nistP256);
        var request = new CertificateRequest("CN=127.0.0.1", key, HashAlgorithmName.SHA256);
        using var certificate = request.CreateSelfSigned(DateTimeOffset.UtcNow.AddDays(-1), DateTimeOffset.UtcNow.AddDays(1));
        return new X509Certificate2(certificate.Export(X509ContentType.Pfx));
    }

    public AircheckS3Settings Settings(string prefix = "piges", bool enabled = true, int keepHours = 48, bool pathStyle = true, string? secret = null, int mbps = 10_000) => new()
    {
        Enabled = enabled,
        Endpoint = Endpoint,
        Region = "test-region-1",
        Bucket = Bucket,
        Prefix = prefix,
        AccessKey = AccessKey,
        SecretKey = secret ?? SecretKey,
        PathStyle = pathStyle,
        LocalKeepHours = keepHours,
        MaxUploadMbps = mbps,
    };

    public void Put(string key, byte[] data, DateTime? lastModified = null) => Objects[key] = new StoredObject(data, Md5(data), lastModified ?? DateTime.UtcNow, "audio/mpeg");

    public static string Md5(byte[] data) => Convert.ToHexString(MD5.HashData(data)).ToLowerInvariant();

    private async Task HandleAsync(HttpContext ctx)
    {
        var request = ctx.Request;
        string headers = string.Join("\n", request.Headers.Select(h => $"{h.Key}: {h.Value}"));
        if (Down) { ctx.Abort(); return; }
        if (Hang)
        {
            try { await Task.Delay(Timeout.Infinite, ctx.RequestAborted); } catch (OperationCanceledException) { }
            return;
        }
        string path = Uri.UnescapeDataString(request.Path.Value!.TrimStart('/'));
        string key;
        if (VirtualHost is not null)
        {
            if (!string.Equals(request.Host.Host, $"{Bucket}.{VirtualHost}", StringComparison.OrdinalIgnoreCase)) { await ErrorAsync(ctx, 404, "NoSuchBucket"); return; }
            key = path;
        }
        else
        {
            int slash = path.IndexOf('/');
            string bucket = slash < 0 ? path : path[..slash];
            key = slash < 0 ? "" : path[(slash + 1)..];
            if (bucket != Bucket) { await ErrorAsync(ctx, 404, "NoSuchBucket"); return; }
        }
        var q = request.Query;
        byte[] body = Array.Empty<byte>();
        string method = request.Method;
        bool isList = method == "GET" && key.Length == 0;
        string verb = isList ? "LIST" : method;
        long read = 0;
        try
        {
            if (Refuse.TryGetValue(verb, out var refusal))
            {
                _received.Enqueue(new Received(method, path, request.QueryString.Value ?? "", headers, 0));
                await ErrorAsync(ctx, refusal.Status, refusal.Code);
                return;
            }
            if (method is "PUT" or "POST")
            {
                using var copy = new MemoryStream();
                byte[] buffer = new byte[64 * 1024];
                int n;
                while ((n = await request.Body.ReadAsync(buffer, ctx.RequestAborted)) > 0)
                {
                    copy.Write(buffer, 0, n);
                    read += n;
                    if (method == "PUT" && DropWrites > 0 && read >= DropAfterBytes)
                    {
                        DropWrites--;
                        _received.Enqueue(new Received(method, path, request.QueryString.Value ?? "", headers, read));
                        ctx.Abort();
                        return;
                    }
                }
                body = copy.ToArray();
            }
        }
        catch (Exception ex) when (ex is IOException or OperationCanceledException or BadHttpRequestException) { return; }
        _received.Enqueue(new Received(method, path, request.QueryString.Value ?? "", headers, read));

        switch (method)
        {
            case "PUT" when q.ContainsKey("uploadId"): await UploadPartAsync(ctx, body); return;
            case "PUT": await PutObjectAsync(ctx, key, body); return;
            case "POST" when q.ContainsKey("uploads"): await InitiateAsync(ctx, key); return;
            case "POST" when q.ContainsKey("uploadId"): await CompleteAsync(ctx, key); return;
            case "DELETE" when q.ContainsKey("uploadId"):
                _uploads.TryRemove(q["uploadId"].ToString(), out _);
                ctx.Response.StatusCode = 204;
                return;
            case "DELETE":
                Objects.TryRemove(key, out _);
                ctx.Response.StatusCode = 204;
                return;
            case "HEAD": Head(ctx, key); return;
            case "GET" when key.Length == 0 && q.ContainsKey("uploads"): await ListUploadsAsync(ctx); return;
            case "GET" when key.Length == 0: await ListAsync(ctx); return;
            case "GET": await GetAsync(ctx, key); return;
        }
        ctx.Response.StatusCode = 405;
    }

    private static Task ErrorAsync(HttpContext ctx, int status, string code)
    {
        ctx.Response.StatusCode = status;
        if (HttpMethods.IsHead(ctx.Request.Method)) return Task.CompletedTask;
        ctx.Response.ContentType = "application/xml";
        return ctx.Response.WriteAsync($"<?xml version=\"1.0\" encoding=\"UTF-8\"?><Error><Code>{code}</Code><Message>message du service, avec la cle {AccessKey}</Message><Resource>/{Bucket}</Resource><RequestId>1</RequestId></Error>");
    }

    private bool DigestRefused(HttpContext ctx, byte[] body)
    {
        string? digest = ctx.Request.Headers["Content-MD5"].FirstOrDefault();
        return digest is not null && digest != Convert.ToBase64String(MD5.HashData(body));
    }

    private Task PutObjectAsync(HttpContext ctx, string key, byte[] body)
    {
        if (DigestRefused(ctx, body)) return ErrorAsync(ctx, 400, "BadDigest");
        Store(key, body, Md5(body), ctx.Request.ContentType);
        ctx.Response.Headers.ETag = $"\"{Objects[key].ETag}\"";
        return Task.CompletedTask;
    }

    private void Store(string key, byte[] body, string etag, string? contentType)
    {
        byte[] data = body;
        if (CorruptOnWrite && body.Length > 0)
        {
            data = (byte[])body.Clone();
            data[data.Length / 2] ^= 0xFF;
            etag = Md5(data);
        }
        if (OpaqueETag) etag = Convert.ToHexString(RandomNumberGenerator.GetBytes(16)).ToLowerInvariant();
        Objects[key] = new StoredObject(data, etag, DateTime.UtcNow, contentType);
    }

    private Task InitiateAsync(HttpContext ctx, string key)
    {
        string id = "envoi-" + Interlocked.Increment(ref _nextUpload).ToString(CultureInfo.InvariantCulture);
        _uploads[id] = new Upload { Key = key };
        return XmlAsync(ctx, $"<InitiateMultipartUploadResult><Bucket>{Bucket}</Bucket><Key>{SecurityElement.Escape(key)}</Key><UploadId>{id}</UploadId></InitiateMultipartUploadResult>");
    }

    private Task UploadPartAsync(HttpContext ctx, byte[] body)
    {
        var q = ctx.Request.Query;
        if (!_uploads.TryGetValue(q["uploadId"].ToString(), out var upload)) return ErrorAsync(ctx, 404, "NoSuchUpload");
        int number = int.Parse(q["partNumber"].ToString(), CultureInfo.InvariantCulture);
        if (FailNextPart == number)
        {
            FailNextPart = null;
            return ErrorAsync(ctx, 400, "InvalidPart");
        }
        if (DigestRefused(ctx, body)) return ErrorAsync(ctx, 400, "BadDigest");
        upload.Parts[number] = body;
        ctx.Response.Headers.ETag = $"\"{Md5(body)}\"";
        return Task.CompletedTask;
    }

    private Task CompleteAsync(HttpContext ctx, string key)
    {
        if (!_uploads.TryRemove(ctx.Request.Query["uploadId"].ToString(), out var upload)) return ErrorAsync(ctx, 404, "NoSuchUpload");
        var ordered = upload.Parts.OrderBy(p => p.Key).Select(p => p.Value).ToList();
        byte[] whole = ordered.SelectMany(p => p).ToArray();
        byte[] composite = MD5.HashData(ordered.SelectMany(p => MD5.HashData(p)).ToArray());
        Store(key, whole, Convert.ToHexString(composite).ToLowerInvariant() + "-" + ordered.Count, ctx.Request.ContentType);
        return XmlAsync(ctx, $"<CompleteMultipartUploadResult><Bucket>{Bucket}</Bucket><Key>{SecurityElement.Escape(key)}</Key><ETag>&quot;{Objects[key].ETag}&quot;</ETag></CompleteMultipartUploadResult>");
    }

    private void Head(HttpContext ctx, string key)
    {
        if (!Objects.TryGetValue(key, out var o)) { ctx.Response.StatusCode = 404; return; }
        ctx.Response.Headers.ETag = $"\"{o.ETag}\"";
        ctx.Response.Headers.LastModified = o.LastModifiedUtc.ToString("R", CultureInfo.InvariantCulture);
        ctx.Response.ContentLength = o.Data.Length;
        ctx.Response.ContentType = o.ContentType ?? "application/octet-stream";
    }

    private async Task GetAsync(HttpContext ctx, string key)
    {
        if (!Objects.TryGetValue(key, out var o)) { await ErrorAsync(ctx, 404, "NoSuchKey"); return; }
        int from = 0, to = o.Data.Length - 1;
        string? range = ctx.Request.Headers.Range.FirstOrDefault();
        if (range is not null && range.StartsWith("bytes=", StringComparison.Ordinal))
        {
            string[] parts = range["bytes=".Length..].Split('-');
            from = int.Parse(parts[0], CultureInfo.InvariantCulture);
            if (parts[1].Length > 0) to = Math.Min(to, int.Parse(parts[1], CultureInfo.InvariantCulture));
            ctx.Response.StatusCode = 206;
            ctx.Response.Headers.ContentRange = $"bytes {from}-{to}/{o.Data.Length}";
        }
        ctx.Response.Headers.ETag = $"\"{o.ETag}\"";
        ctx.Response.Headers.LastModified = o.LastModifiedUtc.ToString("R", CultureInfo.InvariantCulture);
        ctx.Response.ContentType = o.ContentType ?? "application/octet-stream";
        ctx.Response.ContentLength = to - from + 1;
        try { await ctx.Response.Body.WriteAsync(o.Data.AsMemory(from, to - from + 1), ctx.RequestAborted); }
        catch (Exception ex) when (ex is IOException or OperationCanceledException) { }
    }

    private Task ListAsync(HttpContext ctx)
    {
        var q = ctx.Request.Query;
        string prefix = q["prefix"].ToString();
        int start = int.TryParse(q["continuation-token"].ToString(), NumberStyles.None, CultureInfo.InvariantCulture, out int token) ? token : 0;
        var keys = Objects.Keys.Where(k => k.StartsWith(prefix, StringComparison.Ordinal)).OrderBy(k => k, StringComparer.Ordinal).ToList();
        var page = keys.Skip(start).Take(ListPageSize).ToList();
        bool truncated = start + page.Count < keys.Count;
        var xml = new StringBuilder($"<ListBucketResult xmlns=\"http://s3.amazonaws.com/doc/2006-03-01/\"><Name>{Bucket}</Name><Prefix>{SecurityElement.Escape(prefix)}</Prefix><KeyCount>{page.Count}</KeyCount><MaxKeys>{ListPageSize}</MaxKeys><IsTruncated>{(truncated ? "true" : "false")}</IsTruncated>");
        if (truncated) xml.Append($"<NextContinuationToken>{start + page.Count}</NextContinuationToken>");
        foreach (string key in page)
        {
            var o = Objects[key];
            xml.Append($"<Contents><Key>{SecurityElement.Escape(key)}</Key><LastModified>{o.LastModifiedUtc.ToString("yyyy-MM-ddTHH:mm:ss.fffZ", CultureInfo.InvariantCulture)}</LastModified><ETag>&quot;{o.ETag}&quot;</ETag><Size>{o.Data.Length}</Size><StorageClass>STANDARD</StorageClass></Contents>");
        }
        xml.Append("</ListBucketResult>");
        return XmlAsync(ctx, xml.ToString());
    }

    private Task ListUploadsAsync(HttpContext ctx)
    {
        string prefix = ctx.Request.Query["prefix"].ToString();
        var xml = new StringBuilder($"<ListMultipartUploadsResult xmlns=\"http://s3.amazonaws.com/doc/2006-03-01/\"><Bucket>{Bucket}</Bucket><IsTruncated>false</IsTruncated>");
        foreach (var (id, upload) in _uploads.Where(u => u.Value.Key.StartsWith(prefix, StringComparison.Ordinal)))
            xml.Append($"<Upload><Key>{SecurityElement.Escape(upload.Key)}</Key><UploadId>{id}</UploadId><Initiated>{upload.Initiated.ToString("yyyy-MM-ddTHH:mm:ss.fffZ", CultureInfo.InvariantCulture)}</Initiated></Upload>");
        xml.Append("</ListMultipartUploadsResult>");
        return XmlAsync(ctx, xml.ToString());
    }

    /// <summary>Tests : un envoi en parties abandonne, comme apres un arret brutal du serveur.</summary>
    public void AbandonUpload(string key, DateTime initiated) => _uploads["abandon-" + Guid.NewGuid().ToString("N")] = new Upload { Key = key, Initiated = initiated };

    private static Task XmlAsync(HttpContext ctx, string xml)
    {
        ctx.Response.ContentType = "application/xml";
        return ctx.Response.WriteAsync("<?xml version=\"1.0\" encoding=\"UTF-8\"?>" + xml);
    }

    public async ValueTask DisposeAsync()
    {
        Hang = false;
        using (var timeout = new CancellationTokenSource(TimeSpan.FromSeconds(2))) await _app.StopAsync(timeout.Token);
        await _app.DisposeAsync();
    }
}
