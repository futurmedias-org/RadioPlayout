using System.Security.Cryptography;
using System.Text;
using Amazon.Runtime;
using FluentAssertions;
using Radio.Server.Core.Airchecks;
using Radio.Server.Core.Security;
using Radio.Server.Data;
using Xunit;

namespace Radio.Server.Tests.Airchecks;

/// <summary>Client S3 et reglages (ADR-0057) : style d'adresse, formes de cles reconnues, validation sans recopie, chiffrement de la cle secrete, sans aucun fournisseur dans le code.</summary>
public sealed class S3ObjectStoreTests
{
    // ------------------------------------------------------------------ style d'adresse

    /// <summary>Envoie vers le faux service quel que soit l'hote demande : le SDK construit l'adresse, seul le chemin reseau est detourne.</summary>
    private sealed class ToLoopbackFactory : HttpClientFactory
    {
        private readonly int _port;
        public ToLoopbackFactory(int port) => _port = port;
        public override HttpClient CreateHttpClient(IClientConfig clientConfig) => new(new Handler(_port) { InnerHandler = new HttpClientHandler() });

        private sealed class Handler : DelegatingHandler
        {
            private readonly int _port;
            public Handler(int port) => _port = port;
            protected override Task<HttpResponseMessage> SendAsync(HttpRequestMessage request, CancellationToken cancellationToken)
            {
                string host = request.RequestUri!.Host;
                request.Headers.Host = host;
                request.RequestUri = new UriBuilder(request.RequestUri) { Scheme = "http", Host = "127.0.0.1", Port = _port }.Uri;
                return base.SendAsync(request, cancellationToken);
            }
        }
    }

    [Fact]
    public async Task Virtual_host_style_puts_the_bucket_in_the_host_and_path_style_in_the_path()
    {
        await using var s3 = await FakeS3.StartAsync();
        s3.VirtualHost = "s3.service.test";
        var settings = s3.Settings(pathStyle: false) with { Endpoint = "http://s3.service.test" };
        var result = await S3ObjectStore.TestAsync(settings, new ToLoopbackFactory(s3.Port), default);
        result.Success.Should().BeTrue(result.Summary);
        s3.Requests.Should().Contain(r => r.Method == "PUT" && r.Path.StartsWith("piges/.radio-test/", StringComparison.Ordinal), "le bucket n'est pas dans le chemin");
        s3.Requests.First(r => r.Method == "PUT").Headers.Should().Contain($"Host: {FakeS3.Bucket}.s3.service.test");

        s3.VirtualHost = null;
        var path = await S3ObjectStore.TestAsync(s3.Settings(), null, default);
        path.Success.Should().BeTrue(path.Summary);
        s3.Requests.Last(r => r.Method == "PUT").Path.Should().StartWith($"{FakeS3.Bucket}/piges/.radio-test/");
    }

    /// <summary>Le service presente un certificat de test : on l'accepte ici seulement, comme un service au certificat reconnu.</summary>
    private sealed class TrustTestCertificateFactory : HttpClientFactory
    {
        public override HttpClient CreateHttpClient(IClientConfig clientConfig)
            => new(new HttpClientHandler { ServerCertificateCustomValidationCallback = HttpClientHandler.DangerousAcceptAnyServerCertificateValidator });
    }

    [Fact]
    public async Task Over_https_the_wire_format_stays_plain_whole_files_and_parts_alike()
    {
        await using var s3 = await FakeS3.StartAsync(tls: true);
        var factory = new TrustTestCertificateFactory();
        var settings = s3.Settings();
        (await S3ObjectStore.TestAsync(settings, factory, default)).Success.Should().BeTrue();

        string dir = Path.Combine(Path.GetTempPath(), "radio-s3-tls-" + Guid.NewGuid().ToString("N"));
        Directory.CreateDirectory(dir);
        try
        {
            using var store = new S3ObjectStore(settings, factory);
            foreach (int size in new[] { 200_000, (int)S3ObjectStore.MultipartThreshold + 1000 })
            {
                string path = Path.Combine(dir, size + ".mp3");
                var data = new byte[size];
                new Random(size).NextBytes(data);
                await File.WriteAllBytesAsync(path, data);
                var fingerprint = await LocalFingerprint.ComputeAsync(path, S3ObjectStore.PartSize, default);
                string key = "piges/RADIO/2026-09-23/" + size + ".mp3";
                await store.UploadAsync(key, path, fingerprint, "audio/mpeg", null, default);
                s3.Objects[key].Data.Should().Equal(data);
                var head = await store.HeadAsync(key, default);
                fingerprint.EtagProves(head!.ETag).Should().BeTrue("MD5, ou ETag composite des parties : calculés comme le service");
            }
            var writes = s3.Requests.Where(r => r.Method == "PUT" && !r.Path.Contains(".radio-test", StringComparison.Ordinal)).ToList();
            writes.Should().HaveCountGreaterThan(2, "un envoi entier, puis des parties");
            foreach (var write in writes)
            {
                write.Headers.Should().Contain("UNSIGNED-PAYLOAD", "sur https, pas de double lecture du fichier pour signer").And.Contain("Content-MD5");
                write.Headers.ToLowerInvariant().Should().NotContain("aws-chunked").And.NotContain("x-amz-trailer").And.NotContain("x-amz-checksum-").And.NotContain("x-amz-sdk-checksum");
            }
        }
        finally { try { Directory.Delete(dir, true); } catch (Exception) { } }
    }

    [Fact]
    public async Task A_certificate_the_server_does_not_trust_is_said_as_such()
    {
        await using var s3 = await FakeS3.StartAsync(tls: true);
        var result = await S3ObjectStore.TestAsync(s3.Settings(), null, default);
        result.Success.Should().BeFalse();
        result.Summary.Should().Contain("Certificat TLS");
        s3.Objects.Should().BeEmpty();
    }

    [Fact]
    public async Task A_read_back_does_not_trip_on_an_etag_that_is_not_a_fingerprint()
    {
        await using var s3 = await FakeS3.StartAsync();
        byte[] data = new byte[300_000];
        new Random(5).NextBytes(data);
        s3.OpaqueETag = true;
        using var store = new S3ObjectStore(s3.Settings());
        s3.Objects["cle"] = new FakeS3.StoredObject(data, "0123456789abcdef0123456789abcdef", DateTime.UtcNow, null);
        (await store.HashObjectAsync("cle", data.Length, null, default)).Should().Be(Convert.ToHexString(SHA256.HashData(data)).ToLowerInvariant());
        await using var read = await store.OpenReadAsync("cle", 0, default);
        using var copy = new MemoryStream();
        await read.CopyToAsync(copy);
        copy.ToArray().Should().Equal(data, "le SDK ne doit pas comparer cet ETag au corps lu : lecture toujours par plage");
    }

    [Fact]
    public async Task An_inventory_goes_through_every_page()
    {
        await using var s3 = await FakeS3.StartAsync();
        s3.ListPageSize = 3;
        for (int i = 0; i < 10; i++) s3.Put($"a/{i}", new byte[i + 1]);
        s3.Put("b/ailleurs", new byte[1]);
        using var store = new S3ObjectStore(s3.Settings());
        var seen = new List<S3ObjectInfo>();
        await foreach (var o in store.ListAsync("a/", default)) seen.Add(o);
        seen.Should().HaveCount(10);
        seen.Should().OnlyContain(o => o.Key.StartsWith("a/", StringComparison.Ordinal));
        seen.Single(o => o.Key == "a/3").SizeBytes.Should().Be(4);
        seen.Single(o => o.Key == "a/3").ETag.Should().Be(FakeS3.Md5(new byte[4]), "sans guillemets, en minuscules");
    }

    [Fact]
    public async Task A_missing_object_is_null_and_a_missing_bucket_is_an_error()
    {
        await using var s3 = await FakeS3.StartAsync();
        using var store = new S3ObjectStore(s3.Settings());
        (await store.HeadAsync("absent", default)).Should().BeNull();

        using var wrong = new S3ObjectStore(s3.Settings() with { Bucket = "autre-bucket" });
        var act = async () =>
        {
            await foreach (var _ in wrong.ListAsync("x", default)) { }
        };
        (await act.Should().ThrowAsync<AircheckStoreException>()).Which.Kind.Should().Be(AircheckStoreFailure.BucketMissing);
    }

    [Fact]
    public void Errors_carry_no_response_text_and_no_key()
    {
        var ex = S3ObjectStore.Translate(new Amazon.S3.AmazonS3Exception("texte du service avec CLE-SECRETE") { StatusCode = System.Net.HttpStatusCode.Forbidden, ErrorCode = "SignatureDoesNotMatch" }, "écrire");
        ex.Message.Should().NotContain("CLE-SECRETE").And.Contain("clé secrète fausse");
        ex.BlocksEverything.Should().BeTrue();
        var weird = S3ObjectStore.Translate(new Amazon.S3.AmazonS3Exception("x") { StatusCode = System.Net.HttpStatusCode.BadRequest, ErrorCode = "<script>alert(1)</script>" }, "écrire");
        weird.Message.Should().NotContain("script").And.Contain("HTTP 400");
        weird.BlocksEverything.Should().BeFalse("un refus isolé ne bloque pas les autres fichiers");
    }

    // ------------------------------------------------------------------ cles

    private static readonly AircheckS3Settings Keys = new() { Prefix = "piges/antenne" };

    [Theory]
    [InlineData("piges/antenne/RADIO/2026-09-23/21.mp3", true)]
    [InlineData("piges/antenne/RADIO/2026-09-23/00.mp3", true)]
    [InlineData("piges/antenne/RADIO/2026-09-23/23.mp3", true)]
    [InlineData("piges/antenne/RADIO/2026-09-23/24.mp3", false)]
    [InlineData("piges/antenne/RADIO/2026-09-23/2.mp3", false)]
    [InlineData("piges/antenne/RADIO/2026-09-23/021.mp3", false)]
    [InlineData("piges/antenne/RADIO/2026-13-23/21.mp3", false)]
    [InlineData("piges/antenne/RADIO/2026-09-23/21.wav", false)]
    [InlineData("piges/antenne/RADIO/2026-09-23/21.mp3.bak", false)]
    [InlineData("piges/antenne/RADIO/2026-09-23/sous/21.mp3", false)]
    [InlineData("piges/antenne/RADIO2/2026-09-23/21.mp3", false)]
    [InlineData("piges/RADIO/2026-09-23/21.mp3", false)]
    [InlineData("RADIO/2026-09-23/21.mp3", false)]
    [InlineData("piges/antenne/RADIO/", false)]
    public void Only_the_exact_form_is_recognized(string key, bool recognized)
        => Keys.TryParseKey(key, "RADIO", ".mp3", out _, out _).Should().Be(recognized);

    [Fact]
    public void A_key_reads_back_what_it_was_built_from_with_or_without_prefix()
    {
        foreach (var settings in new[] { Keys, Keys with { Prefix = "" } })
        {
            string key = settings.KeyFor("RADIO", new DateOnly(2026, 9, 3), 7, ".mp3");
            key.Should().EndWith("RADIO/2026-09-03/07.mp3");
            settings.TryParseKey(key, "RADIO", ".mp3", out var date, out int hour).Should().BeTrue();
            date.Should().Be(new DateOnly(2026, 9, 3));
            hour.Should().Be(7);
        }
        Keys.KeyFor("RADIO", new DateOnly(2026, 9, 3), 7, ".mp3").Should().Be("piges/antenne/RADIO/2026-09-03/07.mp3");
    }

    // ------------------------------------------------------------------ reglages

    private readonly ServerSecretBox _box = ServerSecretBox.FromKey(RandomNumberGenerator.GetBytes(32));

    private AircheckS3Settings Resolve(string? endpoint = "https://s3.exemple.org", string? bucket = "mon-bucket", string? prefix = "", string? region = "", string? access = "ACCES", string? secret = "secret", int keep = 48, int mbps = 16)
        => new AircheckS3SettingsStore(() => throw new InvalidOperationException(), _box).Resolve(new AircheckS3Input(true, endpoint, region, bucket, prefix, access, secret, true, keep, mbps), new AircheckS3Loaded(null, null));

    [Theory]
    [InlineData("https://s3.exemple.org/", "https://s3.exemple.org")]
    [InlineData("https://s3.exemple.org", "https://s3.exemple.org")]
    [InlineData("  http://minio.local:9000/  ", "http://minio.local:9000")]
    public void A_service_address_is_normalized(string typed, string expected) => Resolve(endpoint: typed).Endpoint.Should().Be(expected);

    [Fact]
    public void A_blank_region_takes_the_protocol_default_and_prefixes_are_cleaned()
    {
        Resolve().Region.Should().Be("us-east-1");
        Resolve(region: "fr-par").Region.Should().Be("fr-par");
        Resolve(prefix: "/piges/antenne/").Prefix.Should().Be("piges/antenne");
        Resolve(prefix: "").Prefix.Should().BeEmpty();
    }

    [Theory]
    [InlineData("a/../b")]
    [InlineData("a//b")]
    [InlineData("a b")]
    [InlineData("./a")]
    public void A_dangerous_prefix_is_refused(string prefix)
    {
        var act = () => Resolve(prefix: prefix);
        act.Should().Throw<ArgumentException>().WithMessage("Préfixe refusé*");
    }

    [Theory]
    [InlineData("x")]
    [InlineData("-debut")]
    [InlineData("avec espace")]
    [InlineData("avec/barre")]
    public void A_bad_bucket_name_is_refused_without_being_copied(string bucket)
    {
        var act = () => Resolve(bucket: bucket);
        act.Should().Throw<ArgumentException>().Which.Message.Should().StartWith("Nom de bucket refusé");
    }

    [Fact]
    public void Numbers_out_of_bounds_are_refused()
    {
        ((Func<AircheckS3Settings>)(() => Resolve(keep: -1))).Should().Throw<ArgumentException>();
        ((Func<AircheckS3Settings>)(() => Resolve(keep: AircheckS3Settings.MaxLocalKeepHours + 1))).Should().Throw<ArgumentException>();
        ((Func<AircheckS3Settings>)(() => Resolve(mbps: 0))).Should().Throw<ArgumentException>();
        Resolve(keep: 0).LocalKeepHours.Should().Be(0);
    }

    [Fact]
    public void A_settings_object_never_prints_its_secret()
    {
        var s = Resolve(secret: "VRAI-SECRET");
        s.ToString().Should().NotContain("VRAI-SECRET");
        $"{s}".Should().NotContain("VRAI-SECRET");
    }

    // ------------------------------------------------------------------ chiffrement

    [Fact]
    public void A_secret_comes_back_only_with_the_same_key_and_the_same_purpose()
    {
        var box = ServerSecretBox.FromKey(RandomNumberGenerator.GetBytes(32));
        string stored = box.Protect("mon-secret", "un.but");
        stored.Should().NotContain("mon-secret").And.StartWith("v1.");
        box.Protect("mon-secret", "un.but").Should().NotBe(stored, "un nonce par chiffrement");
        box.TryUnprotect(stored, "un.but", out string plain).Should().BeTrue();
        plain.Should().Be("mon-secret");
        box.TryUnprotect(stored, "autre.but", out _).Should().BeFalse("un secret recopié vers un autre réglage ne se relit pas");
        ServerSecretBox.FromKey(RandomNumberGenerator.GetBytes(32)).TryUnprotect(stored, "un.but", out _).Should().BeFalse();
        string[] parts = stored.Split('.');
        byte[] cipher = Convert.FromBase64String(parts[3]);
        cipher[0] ^= 1;
        box.TryUnprotect(string.Join('.', parts[0], parts[1], parts[2], Convert.ToBase64String(cipher)), "un.but", out _).Should().BeFalse("altéré");
        box.TryUnprotect("v9.a.b.c", "un.but", out _).Should().BeFalse();
        box.TryUnprotect("n'importe quoi", "un.but", out _).Should().BeFalse();
        box.TryUnprotect(null, "un.but", out _).Should().BeFalse();
    }

    [Fact]
    public void The_key_comes_from_the_setting_or_from_a_file_created_once()
    {
        string dir = Path.Combine(Path.GetTempPath(), "radio-secrets-" + Guid.NewGuid().ToString("N"));
        try
        {
            var first = ServerSecretBox.FromConfiguration(null, dir);
            first.IsAvailable.Should().BeTrue();
            string path = Path.Combine(dir, ServerSecretBox.KeyFileName);
            File.Exists(path).Should().BeTrue();
            if (!OperatingSystem.IsWindows()) File.GetUnixFileMode(path).Should().Be(UnixFileMode.UserRead | UnixFileMode.UserWrite);
            string stored = first.Protect("s", "p");
            ServerSecretBox.FromConfiguration(null, dir).TryUnprotect(stored, "p", out string again).Should().BeTrue("relancé : même fichier, même clé");
            again.Should().Be("s");

            var configured = ServerSecretBox.FromConfiguration("une-cle-bien-assez-longue-pour-servir-0123456789", dir);
            configured.TryUnprotect(stored, "p", out _).Should().BeFalse("RADIO_SECRETS_KEY l'emporte sur le fichier");
            ServerSecretBox.FromConfiguration("une-cle-bien-assez-longue-pour-servir-0123456789", null).TryUnprotect(configured.Protect("s", "p"), "p", out _).Should().BeTrue();

            var tooShort = ServerSecretBox.FromConfiguration("courte", dir);
            tooShort.IsAvailable.Should().BeFalse();
            tooShort.Problem.Should().Contain("trop courte").And.NotContain("courte\"");
            ((Func<string>)(() => tooShort.Protect("s", "p"))).Should().Throw<InvalidOperationException>("jamais de repli en clair");
            ServerSecretBox.FromConfiguration(null, null).IsAvailable.Should().BeFalse();

            File.WriteAllText(path, "pas du base64 !");
            ServerSecretBox.FromConfiguration(null, dir).IsAvailable.Should().BeFalse("fichier abîmé : on ne le remplace pas en silence, les secrets existants deviendraient illisibles");
            File.ReadAllText(path).Should().Be("pas du base64 !");
        }
        finally { try { Directory.Delete(dir, true); } catch (Exception) { } }
    }

    [Fact]
    public async Task The_settings_row_is_one_atomic_value_that_fits_the_column()
    {
        await using var s3 = await FakeS3.StartAsync();
        using var database = new TestDatabase();
        using (var db = database.Db()) await db.Database.EnsureCreatedAsync();
        var store = new AircheckS3SettingsStore(database.Db, _box);
        string longPrefix = string.Join('/', Enumerable.Repeat("segment", 30))[..200];
        await store.SaveAsync(new AircheckS3Input(true, "https://" + new string('s', 200) + ".exemple.org", "region-1", new string('b', 63), longPrefix, new string('a', 256), new string('c', 256), false, 48, 16));
        using var read = database.Db();
        read.ServerSettings.Single(s => s.Key == AircheckS3SettingsStore.SettingKey).Value.Length.Should().BeLessThan(2048, "la colonne Value fait 2048 caractères");
        Encoding.UTF8.GetByteCount(AircheckS3SettingsStore.SettingKey).Should().BeLessThan(64);
    }
}
