using System.Text.RegularExpressions;
using Amazon.Runtime;
using Radio.Server.Core.Airchecks;
using Radio.Server.Tests.Airchecks;

/// <summary>Le vrai AWSSDK.S3, réglé comme le serveur, contre le faux service des tests : requêtes (s3-requests), signatures (s3-signatures), textes d'erreur (s3-errors).</summary>
internal static class S3Sections
{
    private const string Fixed = "piges/RADIO/2026-09-23/21.mp3";

    /// <summary>Envoie vers le faux service quel que soit l'hôte demandé.</summary>
    private sealed class ToLoopback : HttpClientFactory
    {
        private readonly int _port;
        private readonly bool _tls;
        public ToLoopback(int port, bool tls = false) { _port = port; _tls = tls; }
        public override HttpClient CreateHttpClient(IClientConfig clientConfig)
            => new(new Handler(_port, _tls) { InnerHandler = new HttpClientHandler { AllowAutoRedirect = false, ServerCertificateCustomValidationCallback = HttpClientHandler.DangerousAcceptAnyServerCertificateValidator } });

        private sealed class Handler : DelegatingHandler
        {
            private readonly int _port;
            private readonly bool _tls;
            public Handler(int port, bool tls) { _port = port; _tls = tls; }
            protected override Task<HttpResponseMessage> SendAsync(HttpRequestMessage request, CancellationToken ct)
            {
                request.Headers.Host = request.RequestUri!.Authority;
                request.RequestUri = new UriBuilder(request.RequestUri) { Scheme = _tls ? "https" : "http", Host = "127.0.0.1", Port = _port }.Uri;
                return base.SendAsync(request, ct);
            }
        }
    }

    /// <summary>Note l'adresse demandée et répond toujours la même chose, sans réseau.</summary>
    private sealed class Canned : HttpClientFactory
    {
        public readonly List<string> Asked = new();
        public int Status = 200;
        public string Body = "";
        public override HttpClient CreateHttpClient(IClientConfig clientConfig) => new(new Handler(this));

        private sealed class Handler : HttpMessageHandler
        {
            private readonly Canned _o;
            public Handler(Canned o) => _o = o;
            protected override Task<HttpResponseMessage> SendAsync(HttpRequestMessage request, CancellationToken ct)
            {
                lock (_o.Asked) _o.Asked.Add($"{request.Method} {request.RequestUri!.GetLeftPart(UriPartial.Path)}");
                return Task.FromResult(new HttpResponseMessage((System.Net.HttpStatusCode)_o.Status) { Content = new StringContent(request.Method == HttpMethod.Head ? "" : _o.Body), RequestMessage = request });
            }
        }
    }

    private static readonly string[] Volatile = { "user-agent", "amz-sdk-invocation-id", "amz-sdk-request", "x-amz-date", "authorization" };

    private static string Describe(FakeS3.Received r, int port)
    {
        var headers = r.Headers.Split('\n').Select(h => h.Split(": ", 2)).Where(h => !Volatile.Contains(h[0].ToLowerInvariant())).Select(h => h[0].ToLowerInvariant() + ": " + h[1]).OrderBy(h => h, StringComparer.Ordinal);
        string text = $"{r.Method} {r.Path}{r.Query} [{r.Bytes}] {string.Join(" | ", headers)}".Replace(":" + port, ":PORT");
        text = Regex.Replace(text, "[0-9a-f]{32}\\.txt", "ESSAI.txt");
        return text.Contains("ESSAI.txt") ? Regex.Replace(text, "(content-md5|x-amz-content-sha256): (?!UNSIGNED)[^ |]+", "$1: EMPREINTE") : text;
    }

    public static async Task RunAsync()
    {
        using var requests = new Lines("s3-requests.txt");
        using var signatures = new Lines("s3-signatures.txt");
        using var errors = new Lines("s3-errors.txt");
        string dir = Path.Combine(Path.GetTempPath(), "reference-s3-" + Guid.NewGuid().ToString("N"));
        Directory.CreateDirectory(dir);
        try
        {
            string small = Path.Combine(dir, "small.mp3"), large = Path.Combine(dir, "large.mp3");
            await File.WriteAllBytesAsync(small, Enumerable.Range(0, 1000).Select(i => (byte)(i * 7)).ToArray());
            await File.WriteAllBytesAsync(large, Enumerable.Range(0, (int)S3ObjectStore.MultipartThreshold + 1000).Select(i => (byte)(i * 7 % 251)).ToArray());
            foreach (var (name, tls, pathStyle, endpoint, bucket) in new[]
            {
                ("http", false, true, "http://127.0.0.1:PORT", FakeS3.Bucket),
                ("https", true, true, "https://s3.service.test", FakeS3.Bucket),
            })
            {
                await using var s3 = await FakeS3.StartAsync(tls);
                var settings = s3.Settings() with { Endpoint = endpoint.Replace("PORT", s3.Port.ToString()), PathStyle = pathStyle, Bucket = bucket };
                var factory = endpoint.Contains("PORT") ? null : new ToLoopback(s3.Port, tls);
                using var store = new S3ObjectStore(settings, factory);
                var plain = await LocalFingerprint.ComputeAsync(small, S3ObjectStore.PartSize, default);
                async Task Try(Func<Task> act) { try { await act(); } catch (AircheckStoreException) { } }
                await Try(() => store.UploadAsync(Fixed, small, plain, "audio/mpeg", null, default));
                await Try(() => store.HeadAsync(Fixed, default));
                await Try(async () => { await using var body = await store.OpenReadAsync(Fixed, 5, default); });
                await Try(async () => { s3.ListPageSize = 1; s3.Put("piges/RADIO/2026-09-23/22.mp3", new byte[3]); await foreach (var _ in store.ListAsync("piges/RADIO/", default)) { } });
                await Try(() => store.DeleteAsync(Fixed, default));
                if (name is "http" or "https")
                {
                    var parts = await LocalFingerprint.ComputeAsync(large, S3ObjectStore.PartSize, default);
                    await store.UploadAsync(Fixed, large, parts, "audio/mpeg", null, default);
                    s3.AbandonUpload("piges/RADIO/2026-01-01/01.mp3", new DateTime(2026, 1, 1, 0, 0, 0, DateTimeKind.Utc));
                    await store.AbortStaleUploadsAsync("piges/RADIO/", new DateTime(2026, 6, 1, 0, 0, 0, DateTimeKind.Utc), default);
                    await S3ObjectStore.TestAsync(settings, factory, default);
                }
                int i = 0;
                foreach (var r in s3.Requests)
                {
                    requests.Add($"{name} {++i:00}", Regex.Replace(Describe(r, s3.Port), "abandon-[0-9a-f]{32}", "ABANDON"));
                    if (!r.Path.Contains(".radio-test")) signatures.Add(r.Method, $"/{r.Path}\n{r.Query}\n{r.Headers}");
                }
            }

            foreach (var (endpoint, bucket) in new[]
            {
                ("http://s3.service.test", "piges-test"), ("http://s3.service.test:9000", "piges-test"), ("https://s3.service.test", "piges-test"), ("http://s3.service.test", "mon.bucket"),
                ("https://s3.service.test", "mon.bucket"), ("http://s3.service.test", "Mon-Bucket"), ("http://s3.service.test", "mon_bucket"), ("http://127.0.0.1:9000", "piges-test"), ("http://localhost:9000", "piges-test"),
                ("http://minio", "piges-test"),
            })
                foreach (bool pathStyle in new[] { true, false })
                {
                    var canned = new Canned();
                    using var store = new S3ObjectStore(new AircheckS3Settings { Endpoint = endpoint, Bucket = bucket, AccessKey = "a", SecretKey = "b", PathStyle = pathStyle }, canned);
                    string said;
                    try { await store.HeadAsync(Fixed, default); said = canned.Asked[0]; } catch (AircheckStoreException ex) { said = ex.Message; }
                    requests.Add($"adresse {endpoint} {bucket} {(pathStyle ? "chemin" : "hote")}", said);
                }
            foreach (var (status, name, body) in new[]
            {
                (403, "vide", ""), (503, "vide", ""), (403, "page", "<html><body><p>Accès <b>interdit</p></body></html>"), (503, "page", "<html><body>Bad</body></html>"), (503, "texte", "upstream connect error"),
                (404, "autre-xml", "<Reponse><Code>NoSuchBucket</Code></Reponse>"), (200, "vide", ""), (200, "page", "<html><body><p>Bienvenue</p></body></html>"), (200, "texte", "bonjour"),
                (200, "erreur", "<Error><Code>InternalError</Code><Message>x</Message></Error>"),
            })
            {
                var canned = new Canned { Status = status, Body = body };
                using var store = new S3ObjectStore(new AircheckS3Settings { Endpoint = "http://s3.service.test", Bucket = "piges-test", AccessKey = "a", SecretKey = "b" }, canned);
                var plain = await LocalFingerprint.ComputeAsync(small, S3ObjectStore.PartSize, default);
                async Task Say(string op, Func<Task<string>> act)
                {
                    int before = canned.Asked.Count;
                    string said;
                    try { said = await act(); }
                    catch (AircheckStoreException ex) { said = $"{ex.Kind} | {ex.Message} | {ex.Cause} | {ex.BlocksEverything}"; }
                    errors.Add($"corps {status} {name} {op}", $"{said} | essais {canned.Asked.Count - before}");
                }
                await Say("put", async () => { await store.UploadAsync(Fixed, small, plain, "audio/mpeg", null, default); return "fait"; });
                await Say("list", async () => { int n = 0; await foreach (var _ in store.ListAsync("x", default)) n++; return $"{n} objets"; });
                await Say("multipart", async () => { await store.UploadAsync(Fixed, large, plain with { SizeBytes = S3ObjectStore.MultipartThreshold }, "audio/mpeg", null, default); return "fait"; });
            }

            foreach (var (status, code) in new[]
            {
                (404, "NoSuchBucket"), (404, "NoSuchKey"), (403, "InvalidAccessKeyId"), (403, "SignatureDoesNotMatch"), (403, "RequestTimeTooSkewed"), (400, "AuthorizationHeaderMalformed"), (403, "AccessDenied"),
                (401, "Autre"), (403, "Autre"), (301, "PermanentRedirect"), (302, "Autre"), (307, "TemporaryRedirect"), (308, "Autre"), (400, "BadDigest"), (400, "<script>"), (400, "RequestTimeout"), (409, "Conflit"),
                (416, "InvalidRange"), (429, "TooManyRequests"), (500, "InternalError"), (501, "NotImplemented"), (502, "Autre"), (503, "SlowDown"), (503, "ServiceUnavailable"), (504, "Autre"),
            })
            {
                await using var s3 = await FakeS3.StartAsync();
                foreach (string verb in new[] { "PUT", "GET", "HEAD", "DELETE", "LIST" }) s3.Refuse[verb] = (status, code);
                using var store = new S3ObjectStore(s3.Settings());
                var plain = await LocalFingerprint.ComputeAsync(small, S3ObjectStore.PartSize, default);
                async Task Say(string op, Func<Task<string>> act)
                {
                    int before = s3.Requests.Count;
                    string said;
                    try { said = await act(); }
                    catch (AircheckStoreException ex) { said = $"{ex.Kind} | {ex.Message} | {ex.Cause} | {ex.BlocksEverything}"; }
                    errors.Add($"{status} {code} {op}", $"{said} | essais {s3.Requests.Count - before}");
                }
                await Say("head", async () => (await store.HeadAsync(Fixed, default))?.ToString() ?? "absent");
                await Say("put", async () => { await store.UploadAsync(Fixed, small, plain, "audio/mpeg", null, default); return "fait"; });
                await Say("get", async () => { await using var body = await store.OpenReadAsync(Fixed, 0, default); return "fait"; });
                await Say("delete", async () => { await store.DeleteAsync(Fixed, default); return "fait"; });
                await Say("list", async () => { await foreach (var _ in store.ListAsync("x", default)) { } return "fait"; });
            }
            await using (var s3 = await FakeS3.StartAsync())
            {
                async Task Test(string name, AircheckS3Settings settings, HttpClientFactory? factory = null)
                {
                    var r = await S3ObjectStore.TestAsync(settings, factory, default);
                    errors.Add("essai " + name, Regex.Replace($"{r.Success} | {r.Summary} | " + string.Join(" | ", r.Steps.Select(s => $"{s.Label} : {s.Ok} : {s.Detail}")), "\\([0-9]+ octets\\)", "(N octets)"));
                }
                await Test("réussi", s3.Settings());
                await Test("bucket faux", s3.Settings() with { Bucket = "autre" });
                s3.Refuse["LIST"] = (403, "AccessDenied");
                await Test("sans inventaire", s3.Settings());
                s3.Refuse["DELETE"] = (403, "AccessDenied");
                await Test("sans effacement", s3.Settings() with { Prefix = "" });
                s3.Refuse.Clear();
                s3.CorruptOnWrite = true;
                await Test("altéré", s3.Settings());
                s3.Down = true;
                await Test("coupé", s3.Settings());
                await Test("personne", s3.Settings() with { Endpoint = "http://127.0.0.1:1" });
                await Test("nom", s3.Settings() with { Endpoint = "http://nom.invalid" });
            }
            await using (var tls = await FakeS3.StartAsync(true))
            {
                var r = await S3ObjectStore.TestAsync(tls.Settings(), null, default);
                errors.Add("essai certificat", r.Summary);
            }
        }
        finally { Directory.Delete(dir, true); }
    }
}
