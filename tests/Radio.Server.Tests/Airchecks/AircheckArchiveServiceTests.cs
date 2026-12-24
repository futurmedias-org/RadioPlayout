using System.Security.Cryptography;
using FluentAssertions;
using Microsoft.EntityFrameworkCore;
using Radio.Audio;
using Radio.Audio.Decoding;
using Radio.Contracts;
using Radio.Server.Core.Airchecks;
using Radio.Server.Core.Security;
using Radio.Server.Data;
using Radio.Server.Encoders;
using Radio.Server.Tests.Alerts;
using Xunit;

namespace Radio.Server.Tests.Airchecks;

/// <summary>
/// Stockage S3 des piges (ADR-0057), contre le faux service en memoire et le vrai SDK : envoi et verification, reprise, empreinte fausse, fichier en cours, conservation locale, purge distante, reglages a chaud, pannes visibles.
/// L'horloge est celle du service, fixee sur 10h30 a Paris le 24/09/2026 ; les dates des fichiers sont posees en consequence.
/// </summary>
public sealed class AircheckArchiveServiceTests : IAsyncLifetime
{
    private static readonly TimeZoneInfo Paris = TimeZoneInfo.FindSystemTimeZoneById("Europe/Paris");
    private static readonly DateOnly Today = new(2026, 9, 24);
    private readonly TestDatabase _database = new();
    private readonly CapturedLog _log = new();
    private readonly string _root = Path.Combine(Path.GetTempPath(), "radio-s3-" + Guid.NewGuid().ToString("N"));
    private readonly List<string> _incidents = new();
    private readonly ServerSecretBox _box = ServerSecretBox.FromKey(RandomNumberGenerator.GetBytes(32));
    private DateTime _now = new(2026, 9, 24, 8, 30, 0, DateTimeKind.Utc);
    private string? _current;
    private int _retention = 30;
    private FakeS3 _s3 = null!;
    private AircheckCatalog _catalog = null!;
    private AircheckArchiveService _service = null!;
    private AircheckS3SettingsStore _store = null!;

    private RadioDbContext Db() => _database.Db();

    public async Task InitializeAsync()
    {
        _s3 = await FakeS3.StartAsync();
        using (var db = Db()) await db.Database.EnsureCreatedAsync();
        _store = new AircheckS3SettingsStore(Db, _box);
        _catalog = new AircheckCatalog(_root, "RADIO", Paris, status: () => new AudioLoggerStatusDto(true, _current, null, 0, 0, 1L << 40, null));
        _service = NewService();
        Attach(_service, _catalog);
    }

    public async Task DisposeAsync()
    {
        await _service.DisposeAsync();
        await _s3.DisposeAsync();
        _database.Dispose();
        try { Directory.Delete(_root, true); } catch (Exception) { }
    }

    private AircheckArchiveService NewService(AircheckArchiveOptions? options = null)
        // Seuil d'espace a 0 : ces tests ne dependent pas de la place libre de la machine qui les fait tourner ; le test du disque bas pose le sien.
        => new(Db, _box, options ?? new AircheckArchiveOptions { UtcNow = () => _now, Backoff = new[] { TimeSpan.FromMinutes(1) }, LowDiskBytes = 0 }, _log.CreateLogger("test"));

    private void Attach(AircheckArchiveService service, AircheckCatalog catalog, bool withLogger = true)
    {
        service.Attach(new ArchiveStation("RADIO", catalog, withLogger ? () => _retention : null, m => { lock (_incidents) _incidents.Add(m); }));
        catalog.RemoteHours = () => service.VisibleHours("RADIO");
    }

    private Task ConfigureAsync(int keepHours = 48, bool enabled = true, string prefix = "piges", string? secret = FakeS3.SecretKey)
        => _store.SaveAsync(new AircheckS3Input(enabled, _s3.Endpoint, "test-region-1", FakeS3.Bucket, prefix, FakeS3.AccessKey, secret, true, keepHours, 10_000));

    private Task CycleAsync(bool purge = false) => _service.CycleAsync(force: true, purge: purge, CancellationToken.None);

    private static byte[] Audio(int bytes, int seed = 1)
    {
        var data = new byte[bytes];
        new Random(seed).NextBytes(data);
        return data;
    }

    /// <summary>Un fichier d'heure, ecrit avant l'horloge du test (ferme) sauf date donnee.</summary>
    private string Write(DateOnly day, int hour, int bytes = 300_000, DateTime? written = null, int seed = 1)
    {
        string path = _catalog.PathFor(day, hour);
        Directory.CreateDirectory(Path.GetDirectoryName(path)!);
        File.WriteAllBytes(path, Audio(bytes, seed + hour));
        File.SetLastWriteTimeUtc(path, written ?? _now.AddHours(-2));
        return path;
    }

    private static string Key(DateOnly day, int hour, string prefix = "piges", string station = "RADIO") => $"{prefix}/{station}/{day:yyyy-MM-dd}/{hour:00}.mp3";

    private async Task<AircheckArchiveRow?> RowAsync(DateOnly day, int hour)
    {
        using var db = Db();
        return await db.AircheckArchive.AsNoTracking().FirstOrDefaultAsync(r => r.LocalDate == day && r.Hour == hour);
    }

    // ------------------------------------------------------------------ envoi et verification

    [Fact]
    public async Task A_closed_hour_goes_to_the_expected_key_is_verified_and_stays_on_disk_during_the_keep_time()
    {
        await ConfigureAsync();
        string path = Write(Today.AddDays(-1), 5);
        await CycleAsync();

        var stored = _s3.Objects[Key(Today.AddDays(-1), 5)];
        stored.Data.Should().Equal(await File.ReadAllBytesAsync(path));
        stored.ContentType.Should().Be("audio/mpeg");
        var row = await RowAsync(Today.AddDays(-1), 5);
        row!.VerifiedAtUtc.Should().Be(_now);
        row.SizeBytes.Should().Be(300_000);
        row.Sha256.Should().Be(Convert.ToHexString(SHA256.HashData(stored.Data)).ToLowerInvariant());
        row.ETag.Should().Be(stored.ETag);
        File.Exists(path).Should().BeTrue("la conservation locale n'est pas passee");

        var status = _service.StatusOf("RADIO")!;
        status.PendingFiles.Should().Be(0);
        status.UploadedFiles.Should().Be(1);
        status.LastUploadFile.Should().Be("RADIO_2026-09-23_05h.mp3");
        status.RemoteHours.Should().Be(1);
        status.LastError.Should().BeNull();
    }

    [Fact]
    public async Task The_sdk_sends_nothing_that_compatible_services_refuse()
    {
        await ConfigureAsync();
        Write(Today.AddDays(-1), 5);
        await CycleAsync();
        var put = _s3.Requests.Single(r => r.Method == "PUT");
        put.Headers.Should().Contain("Content-MD5", "l'integrite passe par Content-MD5");
        put.Headers.ToLowerInvariant().Should().NotContain("x-amz-trailer").And.NotContain("aws-chunked").And.NotContain("x-amz-sdk-checksum").And.NotContain("x-amz-checksum-");
        put.Headers.Should().Contain($"Credential={FakeS3.AccessKey}/").And.Contain("/test-region-1/s3/aws4_request");
        _s3.Requests.Should().NotContain(r => r.Method == "GET", "l'ETag est le MD5 attendu : pas de telechargement inutile");
    }

    [Fact]
    public async Task A_large_file_goes_in_parts_and_the_composite_etag_proves_it_without_downloading()
    {
        await ConfigureAsync();
        int size = (int)S3ObjectStore.MultipartThreshold + 3 * 1024 * 1024;
        string path = Write(Today.AddDays(-1), 6, size);
        await CycleAsync();

        var stored = _s3.Objects[Key(Today.AddDays(-1), 6)];
        stored.Data.Should().Equal(await File.ReadAllBytesAsync(path));
        stored.ETag.Should().EndWith("-5", "67 Mo en parties de 16 Mo");
        _s3.Requests.Count(r => r.Method == "PUT").Should().Be(5);
        _s3.Requests.Should().NotContain(r => r.Method == "GET");
        (await RowAsync(Today.AddDays(-1), 6))!.VerifiedAtUtc.Should().NotBeNull();
        _s3.OpenUploads.Should().BeEmpty();
    }

    [Fact]
    public async Task Hours_go_oldest_first_with_existing_ones_on_activation()
    {
        Write(Today.AddDays(-2), 23);
        Write(Today.AddDays(-1), 1);
        Write(Today.AddDays(-1), 0);
        await ConfigureAsync();
        await CycleAsync();
        _s3.Requests.Where(r => r.Method == "PUT").Select(r => r.Path).Should().Equal(
            $"{FakeS3.Bucket}/{Key(Today.AddDays(-2), 23)}", $"{FakeS3.Bucket}/{Key(Today.AddDays(-1), 0)}", $"{FakeS3.Bucket}/{Key(Today.AddDays(-1), 1)}");
    }

    [Fact]
    public async Task A_restart_does_not_send_again_and_a_copy_already_there_is_recognized_without_a_new_upload()
    {
        await ConfigureAsync();
        string path = Write(Today.AddDays(-1), 5);
        await CycleAsync();
        int puts = _s3.Requests.Count(r => r.Method == "PUT");

        // Redemarrage : l'index revient de la base, rien n'est relu ni renvoye.
        await using var restarted = NewService();
        Attach(restarted, _catalog);
        await restarted.CycleAsync(true, false, default);
        _s3.Requests.Count(r => r.Method == "PUT").Should().Be(puts);
        restarted.StatusOf("RADIO")!.PendingFiles.Should().Be(0);

        // Arret entre l'envoi et la note en base : la copie est dans le bucket, la base ne le sait pas.
        using (var db = Db()) await db.AircheckArchive.ExecuteDeleteAsync();
        await using var again = NewService();
        Attach(again, _catalog);
        await again.CycleAsync(true, false, default);
        _s3.Requests.Count(r => r.Method == "PUT").Should().Be(puts, "meme taille, meme empreinte : pas d'envoi");
        (await RowAsync(Today.AddDays(-1), 5))!.VerifiedAtUtc.Should().NotBeNull();
        File.Exists(path).Should().BeTrue();
    }

    [Fact]
    public async Task A_longer_copy_in_the_bucket_is_never_overwritten_by_a_shorter_local_file()
    {
        await ConfigureAsync(keepHours: 0);
        string path = Write(Today.AddDays(-1), 5, 100_000);
        byte[] longer = Audio(500_000);
        _s3.Put(Key(Today.AddDays(-1), 5), longer);
        await CycleAsync();
        _s3.Objects[Key(Today.AddDays(-1), 5)].Data.Should().Equal(longer);
        File.Exists(path).Should().BeTrue("en cas de doute, on garde");
        _service.StatusOf("RADIO")!.LastError.Should().Contain("plus longue");
    }

    [Fact]
    public async Task The_upload_is_throttled()
    {
        await _store.SaveAsync(new AircheckS3Input(true, _s3.Endpoint, "", FakeS3.Bucket, "piges", FakeS3.AccessKey, FakeS3.SecretKey, true, 48, 8)); // 8 Mb/s = 1 Mo/s
        Write(Today.AddDays(-1), 5, 1_500_000);
        var watch = System.Diagnostics.Stopwatch.StartNew();
        await CycleAsync();
        watch.Stop();
        _s3.Objects.Should().ContainKey(Key(Today.AddDays(-1), 5));
        watch.Elapsed.TotalSeconds.Should().BeGreaterThan(1.2, "1,5 Mo a 1 Mo/s");
    }

    [Fact]
    public async Task An_existing_sqlite_database_gets_the_table_and_its_unique_index()
    {
        using (var db = Db())
        {
            await db.Database.ExecuteSqlRawAsync("DROP TABLE \"AircheckArchive\"");
            await db.InitializeSchemaAsync();
            await db.InitializeSchemaAsync(); // idempotent
        }
        await ConfigureAsync();
        Write(Today.AddDays(-1), 5);
        await CycleAsync();
        (await RowAsync(Today.AddDays(-1), 5))!.VerifiedAtUtc.Should().NotBeNull();
        using var again = Db();
        again.AircheckArchive.Add(new AircheckArchiveRow { StationCode = "RADIO", LocalDate = Today.AddDays(-1), Hour = 5 });
        var act = () => again.SaveChangesAsync();
        await act.Should().ThrowAsync<DbUpdateException>("une ligne par station, journée et heure");
    }

    // ------------------------------------------------------------------ panne et reprise

    [Fact]
    public async Task A_connection_cut_during_the_upload_leaves_the_local_file_and_the_next_attempt_succeeds()
    {
        await ConfigureAsync(keepHours: 0);
        string path = Write(Today.AddDays(-1), 5, 400_000);
        _s3.DropWrites = int.MaxValue; // le SDK refait lui-meme quelques essais : toute ecriture est coupee
        await CycleAsync();
        File.Exists(path).Should().BeTrue();
        (await RowAsync(Today.AddDays(-1), 5)).Should().BeNull("rien de verifie");
        _s3.Objects.Should().BeEmpty();
        _service.StatusOf("RADIO")!.PendingFiles.Should().Be(1);

        _s3.DropWrites = 0;
        await CycleAsync();
        _s3.Objects[Key(Today.AddDays(-1), 5)].Data.Should().Equal(Audio(400_000, 1 + 5));
        (await RowAsync(Today.AddDays(-1), 5))!.VerifiedAtUtc.Should().NotBeNull();
    }

    [Fact]
    public async Task A_failed_part_aborts_the_upload_and_a_later_attempt_starts_over()
    {
        await ConfigureAsync();
        int size = (int)S3ObjectStore.MultipartThreshold + 1024;
        string path = Write(Today.AddDays(-1), 6, size);
        _s3.FailNextPart = 3;
        await CycleAsync();
        File.Exists(path).Should().BeTrue();
        (await RowAsync(Today.AddDays(-1), 6)).Should().BeNull();
        _s3.Objects.Should().BeEmpty();
        _s3.OpenUploads.Should().BeEmpty("une partie abandonnee se paye au stockage");
        _service.StatusOf("RADIO")!.LastError.Should().Contain("InvalidPart");

        _now = _now.AddMinutes(2);
        await CycleAsync();
        _s3.Objects[Key(Today.AddDays(-1), 6)].Data.Length.Should().Be(size);
    }

    [Fact]
    public async Task A_service_down_stops_the_round_keeps_everything_and_comes_back_by_itself()
    {
        await ConfigureAsync(keepHours: 0);
        var paths = new[] { Write(Today.AddDays(-1), 5), Write(Today.AddDays(-1), 6) };
        _s3.Down = true;
        await CycleAsync();
        await CycleAsync();
        paths.Should().OnlyContain(p => File.Exists(p));
        var status = _service.StatusOf("RADIO")!;
        status.PendingFiles.Should().Be(2);
        status.LastError.Should().Contain("injoignable");
        status.RetryAtUtc.Should().NotBeNull();
        status.Failures.Should().BeGreaterThan(0);

        _s3.Down = false;
        await CycleAsync();
        _s3.Objects.Should().HaveCount(2);
        _service.StatusOf("RADIO")!.LastError.Should().BeNull();
        _service.StatusOf("RADIO")!.RetryAtUtc.Should().BeNull();
    }

    [Fact]
    public async Task A_service_that_hangs_only_delays_the_background_task()
    {
        await ConfigureAsync();
        Write(Today.AddDays(-1), 5);
        _s3.Hang = true;
        using var cts = new CancellationTokenSource(TimeSpan.FromMilliseconds(500));
        var cycle = _service.CycleAsync(true, false, cts.Token);
        // Rien de ce que l'antenne lit n'attend : la liste et l'etat repondent pendant que l'appel est suspendu.
        var watch = System.Diagnostics.Stopwatch.StartNew();
        _catalog.List(Today.AddDays(-2), Today).Should().ContainSingle();
        _service.StatusOf("RADIO").Should().NotBeNull();
        watch.ElapsedMilliseconds.Should().BeLessThan(200);
        var act = () => cycle;
        await act.Should().ThrowAsync<OperationCanceledException>();
        _s3.Hang = false;
    }

    // ------------------------------------------------------------------ empreinte

    [Fact]
    public async Task A_wrong_fingerprint_keeps_the_local_file_and_records_nothing()
    {
        await ConfigureAsync(keepHours: 0);
        string path = Write(Today.AddDays(-1), 5);
        _s3.CorruptOnWrite = true;
        await CycleAsync();
        File.Exists(path).Should().BeTrue();
        (await RowAsync(Today.AddDays(-1), 5)).Should().BeNull();
        _service.StatusOf("RADIO")!.LastError.Should().Contain("empreinte");

        // Un tour plus tard : l'erreur ne repart pas au journal, et un service reparti refait une copie juste.
        _now = _now.AddMinutes(2);
        await CycleAsync();
        _log.Lines.Count(l => l.Contains("empreinte")).Should().Be(1, "une ligne par cause");
        _s3.CorruptOnWrite = false;
        _now = _now.AddMinutes(2);
        await CycleAsync();
        _s3.Objects[Key(Today.AddDays(-1), 5)].Data.Should().Equal(Audio(300_000, 1 + 5));
        File.Exists(path).Should().BeFalse("copie enfin verifiee, conservation a 0");
    }

    [Fact]
    public async Task An_etag_that_is_not_a_fingerprint_is_settled_by_reading_the_object_back()
    {
        await ConfigureAsync();
        string path = Write(Today.AddDays(-1), 5);
        _s3.OpaqueETag = true;
        await CycleAsync();
        _s3.Requests.Should().Contain(r => r.Method == "GET", "l'ETag ne prouve rien : on relit");
        (await RowAsync(Today.AddDays(-1), 5))!.VerifiedAtUtc.Should().NotBeNull();
        File.Exists(path).Should().BeTrue();
    }

    [Fact]
    public async Task A_copy_replaced_in_the_bucket_after_verification_is_not_trusted_for_deletion()
    {
        await ConfigureAsync(keepHours: 1);
        string path = Write(Today.AddDays(-1), 5);
        await CycleAsync();
        var key = Key(Today.AddDays(-1), 5);
        _s3.Put(key, Audio(300_000, 99));
        _now = _now.AddHours(2);
        await CycleAsync();
        File.Exists(path).Should().BeTrue("l'objet n'est plus celui qu'on a verifie");

        // Le tour suivant renvoie le fichier : meme taille mais autre empreinte, la copie est refaite.
        await CycleAsync();
        _s3.Objects[key].Data.Should().Equal(await File.ReadAllBytesAsync(path));
    }

    [Fact]
    public async Task An_object_gone_from_the_bucket_before_the_deletion_sends_the_file_again()
    {
        await ConfigureAsync(keepHours: 1);
        string path = Write(Today.AddDays(-1), 5);
        await CycleAsync();
        _s3.Objects.Clear();
        _now = _now.AddHours(2);
        await CycleAsync();
        File.Exists(path).Should().BeTrue();
        await CycleAsync();
        _s3.Objects.Should().ContainKey(Key(Today.AddDays(-1), 5));
    }

    // ------------------------------------------------------------------ heure en cours

    [Fact]
    public async Task The_file_being_written_is_never_touched_even_if_it_looks_old()
    {
        await ConfigureAsync(keepHours: 0);
        string path = Write(Today.AddDays(-1), 5, written: _now.AddDays(-1));
        _current = path;
        await CycleAsync(purge: true);
        _s3.Objects.Should().BeEmpty();
        File.Exists(path).Should().BeTrue();
        _service.StatusOf("RADIO")!.PendingFiles.Should().Be(0, "il n'attend pas : il s'ecrit");

        _current = null;
        await CycleAsync();
        _s3.Objects.Should().ContainKey(Key(Today.AddDays(-1), 5));
    }

    [Fact]
    public async Task The_file_of_the_current_local_hour_is_never_taken_without_a_logger_status_either()
    {
        await ConfigureAsync(keepHours: 0);
        string current = Write(Today, 10); // 10h30 a Paris
        string previous = Write(Today, 9);
        await CycleAsync();
        File.Exists(current).Should().BeTrue();
        _s3.Objects.Should().ContainSingle().Which.Key.Should().Be(Key(Today, 9));
        File.Exists(previous).Should().BeFalse();
    }

    [Fact]
    public async Task A_file_that_just_moved_waits()
    {
        await ConfigureAsync(keepHours: 0);
        string path = Write(Today, 9, written: _now.AddSeconds(-5));
        await CycleAsync();
        _s3.Objects.Should().BeEmpty();
        File.Exists(path).Should().BeTrue();
    }

    [Fact]
    public async Task A_file_that_grew_after_verification_goes_again_and_is_not_deleted()
    {
        await ConfigureAsync(keepHours: 1);
        string path = Write(Today.AddDays(-1), 5);
        await CycleAsync();
        // Le logger a rouvert le fichier (redemarrage dans la meme heure, horloge corrigee) : il a grandi.
        File.WriteAllBytes(path, Audio(350_000));
        File.SetLastWriteTimeUtc(path, _now.AddHours(-1));
        _now = _now.AddHours(2);
        await CycleAsync();
        File.Exists(path).Should().BeTrue();
        _s3.Objects[Key(Today.AddDays(-1), 5)].Data.Length.Should().Be(350_000);
    }

    // ------------------------------------------------------------------ conservation locale

    [Fact]
    public async Task The_local_file_goes_only_when_the_keep_time_has_passed_after_verification()
    {
        await ConfigureAsync(keepHours: 48);
        string path = Write(Today.AddDays(-1), 5);
        string dayDir = Path.GetDirectoryName(path)!;
        await CycleAsync();
        File.Exists(path).Should().BeTrue();

        _now = _now.AddHours(47);
        await CycleAsync();
        File.Exists(path).Should().BeTrue("47 h sur 48");

        _now = _now.AddHours(1).AddMinutes(1);
        await CycleAsync();
        File.Exists(path).Should().BeFalse("48 h passees, copie retrouvee telle quelle");
        Directory.Exists(dayDir).Should().BeFalse("journee passee vide : le dossier part aussi");
        (await RowAsync(Today.AddDays(-1), 5))!.LocalDeletedAtUtc.Should().Be(_now);

        var hour = _catalog.Find(Today.AddDays(-1), 5);
        hour.Should().NotBeNull("elle reste listee, sur S3");
        hour!.SizeBytes.Should().Be(300_000);
    }

    [Fact]
    public async Task A_service_unreachable_at_deletion_time_keeps_the_file()
    {
        await ConfigureAsync(keepHours: 1);
        string path = Write(Today.AddDays(-1), 5);
        await CycleAsync();
        _now = _now.AddHours(2);
        _s3.Down = true;
        await CycleAsync();
        File.Exists(path).Should().BeTrue();
        _s3.Down = false;
        await CycleAsync();
        File.Exists(path).Should().BeFalse();
    }

    [Fact]
    public async Task Today_folder_stays_even_if_empty()
    {
        await ConfigureAsync(keepHours: 0);
        string path = Write(Today, 9);
        await CycleAsync();
        File.Exists(path).Should().BeFalse();
        Directory.Exists(Path.GetDirectoryName(path)!).Should().BeTrue("le logger y ecrit l'heure suivante");
    }

    // ------------------------------------------------------------------ purge distante

    [Fact]
    public async Task The_remote_purge_applies_the_retention_and_stays_inside_the_recognized_keys()
    {
        await ConfigureAsync();
        var limit = Today.AddDays(-_retention);
        _s3.ListPageSize = 2;
        byte[] data = Audio(1000);
        string tooOld = Key(limit.AddDays(-1), 4), older = Key(limit.AddDays(-40), 23), atLimit = Key(limit, 0), young = Key(Today.AddDays(-1), 5);
        foreach (string k in new[] { tooOld, older, atLimit, young }) _s3.Put(k, data);
        var untouched = new[]
        {
            $"piges/RADIO/{limit.AddDays(-1):yyyy-MM-dd}/05.mp3.bak", $"piges/RADIO/{limit.AddDays(-1):yyyy-MM-dd}/5.mp3", $"piges/RADIO/{limit.AddDays(-1):yyyy-MM-dd}/24.mp3", $"piges/RADIO/{limit.AddDays(-1):yyyy-MM-dd}/sous/05.mp3",
            "piges/RADIO/notes.txt", "piges/RADIO/2026-13-01/05.mp3", $"piges/RADIO/{limit.AddDays(-1):yyyy-MM-dd}/05.wav", $"piges/RADIOTROIS/{limit.AddDays(-1):yyyy-MM-dd}/05.mp3",
            $"piges/AUTRE/{limit.AddDays(-1):yyyy-MM-dd}/05.mp3", $"ailleurs/RADIO/{limit.AddDays(-1):yyyy-MM-dd}/05.mp3", $"RADIO/{limit.AddDays(-1):yyyy-MM-dd}/05.mp3", "piges/.radio-test/essai.txt",
        };
        foreach (string k in untouched) _s3.Put(k, data);

        await CycleAsync(purge: true);

        _s3.Objects.Keys.Should().NotContain(new[] { tooOld, older }, "plus vieux que la retention");
        _s3.Objects.Keys.Should().Contain(new[] { atLimit, young }, "jamais plus jeune que la retention : meme regle que la purge locale");
        _s3.Objects.Keys.Should().Contain(untouched, "forme non reconnue, autre station ou hors du prefixe : on n'y touche pas");
        _s3.Requests.Where(r => r.Method == "DELETE").Should().HaveCount(2);
    }

    [Fact]
    public async Task The_remote_purge_reads_the_current_retention()
    {
        await ConfigureAsync();
        _s3.Put(Key(Today.AddDays(-20), 1), Audio(1000));
        await CycleAsync(purge: true);
        _s3.Objects.Should().HaveCount(1);
        _retention = 10;
        await CycleAsync(purge: true);
        _s3.Objects.Should().BeEmpty();
        (await RowAsync(Today.AddDays(-20), 1)).Should().BeNull("son heure disparait de l'index");
    }

    [Fact]
    public async Task A_purge_that_fails_does_no_harm_and_says_it_once()
    {
        await ConfigureAsync();
        _s3.Put(Key(Today.AddDays(-40), 1), Audio(1000));
        _s3.Put(Key(Today.AddDays(-1), 1), Audio(1000));
        _s3.Refuse["DELETE"] = (403, "AccessDenied");
        await CycleAsync(purge: true);
        await CycleAsync(purge: true);
        _s3.Objects.Should().HaveCount(2);
        _log.Lines.Count(l => l.Contains("purge du bucket impossible")).Should().Be(1, "une ligne par cause");
        _service.StatusOf("RADIO")!.LastError.Should().Contain("effacer");

        _s3.Refuse.Clear();
        _s3.Refuse["LIST"] = (500, "InternalError");
        await CycleAsync(purge: true);
        _s3.Objects.Should().HaveCount(2, "inventaire impossible : rien de plus n'est efface");
        _service.VisibleHours("RADIO").Should().NotBeNull();
    }

    [Fact]
    public async Task Stale_multipart_uploads_under_the_prefix_are_returned_and_recent_ones_stay()
    {
        await ConfigureAsync();
        _s3.AbandonUpload(Key(Today.AddDays(-1), 1), _now.AddDays(-2));
        _s3.AbandonUpload(Key(Today, 9), DateTime.UtcNow.AddYears(1));
        _s3.AbandonUpload("ailleurs/RADIO/2026-01-01/01.mp3", _now.AddDays(-2));
        await CycleAsync(purge: true);
        _s3.OpenUploads.Should().BeEquivalentTo(Key(Today, 9), "ailleurs/RADIO/2026-01-01/01.mp3");
    }

    [Fact]
    public async Task The_inventory_finds_hours_the_database_forgot_and_flags_those_gone_from_the_bucket()
    {
        await ConfigureAsync(keepHours: 0);
        _s3.Put(Key(Today.AddDays(-3), 7), Audio(2_000_000));
        Write(Today.AddDays(-1), 5);
        await CycleAsync();
        File.Exists(_catalog.PathFor(Today.AddDays(-1), 5)).Should().BeFalse();
        await CycleAsync(purge: true);

        _catalog.Find(Today.AddDays(-3), 7)!.IsComplete.Should().BeTrue("taille plausible, venue de l'inventaire");
        (await RowAsync(Today.AddDays(-3), 7))!.VerifiedAtUtc.Should().BeNull("vu dans le bucket, jamais compare");
        _catalog.List(Today.AddDays(-5), Today).SelectMany(d => d.Hours).Should().HaveCount(2);

        _s3.Objects.TryRemove(Key(Today.AddDays(-1), 5), out _);
        _now = _now.AddMinutes(5);
        await CycleAsync(purge: true);
        _catalog.Find(Today.AddDays(-1), 5).Should().BeNull("plus dans le bucket : l'heure n'est plus proposee");
        (await RowAsync(Today.AddDays(-1), 5))!.MissingSinceUtc.Should().NotBeNull();
        var status = _service.StatusOf("RADIO")!;
        status.MissingHours.Should().Be(1);
        lock (_incidents) _incidents.Should().ContainSingle(i => i.Contains("ne sont plus dans le bucket"));

        // Un objet qui revient (bucket corrige) est de nouveau propose.
        _s3.Put(Key(Today.AddDays(-1), 5), Audio(300_000));
        _now = _now.AddMinutes(5);
        await CycleAsync(purge: true);
        _catalog.Find(Today.AddDays(-1), 5).Should().NotBeNull();
        _service.StatusOf("RADIO")!.MissingHours.Should().Be(0);
    }

    // ------------------------------------------------------------------ a chaud, desactivation, retrait

    [Fact]
    public async Task Settings_apply_without_a_restart_and_a_new_bucket_prefix_is_followed()
    {
        Write(Today.AddDays(-1), 5);
        await CycleAsync();
        _s3.Requests.Should().BeEmpty("aucun reglage : le service ne parle a personne");

        await ConfigureAsync(prefix: "premier");
        _service.Refresh();
        await CycleAsync();
        _s3.Objects.Keys.Should().ContainSingle().Which.Should().StartWith("premier/");

        await ConfigureAsync(prefix: "second");
        _service.Refresh();
        _now = _now.AddMinutes(1);
        await CycleAsync(purge: true);
        (await RowAsync(Today.AddDays(-1), 5))!.MissingSinceUtc.Should().NotBeNull("rien sous le nouveau prefixe");
        await CycleAsync();
        _s3.Objects.Keys.Should().Contain(Key(Today.AddDays(-1), 5, "second"), "le fichier est encore la : il repart vers le nouvel emplacement");
    }

    [Fact]
    public async Task The_background_loop_picks_up_a_change_on_its_own()
    {
        var fast = new AircheckArchiveOptions { UtcNow = () => DateTime.UtcNow, ReloadEvery = TimeSpan.FromMilliseconds(100), ScanEvery = TimeSpan.FromMilliseconds(100), ScanDelay = TimeSpan.Zero, QuietAfterWrite = TimeSpan.Zero, FirstPurgeDelay = TimeSpan.FromHours(1) };
        await using var running = new AircheckArchiveService(Db, _box, fast, _log.CreateLogger("test"));
        running.Attach(new ArchiveStation("RADIO", _catalog, () => 3650, null));
        running.Start();
        var day = DateOnly.FromDateTime(DateTime.UtcNow.AddDays(-3));
        Write(day, 5, written: DateTime.UtcNow.AddHours(-1));
        await Task.Delay(300);
        _s3.Objects.Should().BeEmpty("pas encore de reglage");
        await ConfigureAsync();
        running.Refresh();
        await WaitAsync(() => _s3.Objects.ContainsKey(Key(day, 5)));
        await WaitAsync(() => running.StatusOf("RADIO")!.UploadedFiles == 1);

        // Desactive puis nouveau fichier : plus rien ne part, sans redemarrage.
        await ConfigureAsync(enabled: false);
        running.Refresh();
        await WaitAsync(() => running.StatusOf("RADIO")!.Active == false);
        Write(day, 6, written: DateTime.UtcNow.AddHours(-1));
        await Task.Delay(400);
        _s3.Objects.Should().HaveCount(1);
    }

    private static async Task WaitAsync(Func<bool> condition)
    {
        var until = DateTime.UtcNow.AddSeconds(15);
        while (!condition() && DateTime.UtcNow < until) await Task.Delay(25);
        condition().Should().BeTrue();
    }

    [Fact]
    public async Task Disabling_deletes_nothing_stops_everything_and_keeps_reading()
    {
        await ConfigureAsync(keepHours: 0);
        Write(Today.AddDays(-1), 5);
        await CycleAsync();
        File.Exists(_catalog.PathFor(Today.AddDays(-1), 5)).Should().BeFalse();
        _s3.Put(Key(Today.AddDays(-40), 1), Audio(1000));
        string kept = Write(Today.AddDays(-1), 6);

        await ConfigureAsync(keepHours: 0, enabled: false);
        _service.Refresh();
        int before = _s3.Requests.Count;
        await CycleAsync(purge: true);
        _s3.Requests.Count.Should().Be(before, "plus aucune requete");
        File.Exists(kept).Should().BeTrue();
        _s3.Objects.Should().ContainKey(Key(Today.AddDays(-40), 1), "desactiver n'efface rien, meme ce qui depasse la retention");
        _service.StatusOf("RADIO")!.Active.Should().BeFalse();

        _catalog.Find(Today.AddDays(-1), 5).Should().NotBeNull("deja envoyee : reste listee tant que le bucket est configure");
        await using var read = (await _service.OpenRemoteAsync("RADIO", Today.AddDays(-1), 5, default))!.Body;
        using var copy = new MemoryStream();
        await read.CopyToAsync(copy);
        copy.Length.Should().Be(300_000);
    }

    [Fact]
    public async Task Removing_the_configuration_hides_the_hours_but_forgets_nothing()
    {
        await ConfigureAsync(keepHours: 0);
        Write(Today.AddDays(-1), 5);
        await CycleAsync();
        _catalog.Find(Today.AddDays(-1), 5).Should().NotBeNull();

        (await _store.RemoveAsync()).Should().BeTrue();
        _service.Refresh();
        await CycleAsync(purge: true);
        _catalog.Find(Today.AddDays(-1), 5).Should().BeNull("plus de bucket configure");
        (await _service.OpenRemoteAsync("RADIO", Today.AddDays(-1), 5, default)).Should().BeNull();
        _s3.Objects.Should().ContainKey(Key(Today.AddDays(-1), 5));
        (await AircheckArchiveService.KnownHoursAsync(Db)).Hours.Should().Be(1, "la page peut dire ce qui reste la-bas");

        await ConfigureAsync(keepHours: 0);
        _service.Refresh();
        await CycleAsync();
        _catalog.Find(Today.AddDays(-1), 5).Should().NotBeNull("reconfigure : elle revient");
    }

    [Fact]
    public async Task A_station_without_logger_can_read_but_never_sends_nor_deletes()
    {
        await ConfigureAsync(keepHours: 0);
        Write(Today.AddDays(-1), 5);
        await CycleAsync();
        string kept = Write(Today.AddDays(-1), 6);
        await _service.DisposeAsync();

        _service = NewService();
        Attach(_service, _catalog, withLogger: false);
        await CycleAsync(purge: true);
        File.Exists(kept).Should().BeTrue();
        _s3.Objects.Should().HaveCount(1);
        _s3.Requests.Should().NotContain(r => r.Method == "PUT" && r.Path.EndsWith("06.mp3", StringComparison.Ordinal));
        _catalog.Find(Today.AddDays(-1), 5).Should().NotBeNull("les piges envoyees restent lisibles");
    }

    // ------------------------------------------------------------------ une panne se voit

    [Fact]
    public async Task A_significant_delay_makes_one_incident_one_log_line_per_cause_and_recovery_is_announced()
    {
        await ConfigureAsync();
        Write(Today.AddDays(-1), 5, written: _now.AddMinutes(-10));
        _s3.Refuse["PUT"] = (403, "AccessDenied");
        _s3.Refuse["HEAD"] = (403, "");
        await CycleAsync();
        _service.StatusOf("RADIO")!.Late.Should().BeFalse("10 minutes : pas encore significatif");
        lock (_incidents) _incidents.Should().BeEmpty();

        for (int i = 0; i < 5; i++)
        {
            _now = _now.AddMinutes(30);
            await CycleAsync();
        }
        var status = _service.StatusOf("RADIO")!;
        status.Late.Should().BeTrue();
        status.Problem.Should().Contain("1 fichier(s)").And.Contain("Accès refusé");
        lock (_incidents) _incidents.Should().ContainSingle().Which.Should().Contain("envoi S3 en retard");
        _log.Lines.Count(l => l.Contains("envoi en attente")).Should().Be(1, "une ligne par cause, pas une par essai");
        _log.Lines.Count(l => l.Contains("en retard")).Should().Be(1);

        _s3.Refuse.Clear();
        _now = _now.AddMinutes(30);
        await CycleAsync();
        _service.StatusOf("RADIO")!.Late.Should().BeFalse();
        _service.StatusOf("RADIO")!.Problem.Should().BeNull();
        lock (_incidents) _incidents.Should().HaveCount(2).And.Contain(i => i.Contains("rétabli"));
        _log.Lines.Should().Contain(l => l.Contains("envoi rétabli"));
    }

    [Fact]
    public async Task A_big_backlog_that_moves_is_not_a_failure()
    {
        Write(Today.AddDays(-20), 1, written: _now.AddDays(-20));
        Write(Today.AddDays(-19), 1, written: _now.AddDays(-19));
        await ConfigureAsync();
        await CycleAsync();
        _service.StatusOf("RADIO")!.Late.Should().BeFalse();
        lock (_incidents) _incidents.Should().BeEmpty();
    }

    [Fact]
    public async Task One_file_that_keeps_failing_is_seen_even_when_the_others_go()
    {
        await ConfigureAsync();
        Write(Today.AddDays(-1), 5);
        _s3.Put(Key(Today.AddDays(-1), 5), Audio(900_000)); // plus longue que le fichier local : jamais ecrasee
        for (int i = 0; i < 6; i++)
        {
            Write(Today, i + 1 >= 10 ? 8 : i + 1, written: _now.AddMinutes(-40));
            _now = _now.AddMinutes(30);
            await CycleAsync();
        }
        _service.StatusOf("RADIO")!.Late.Should().BeTrue();
        _service.StatusOf("RADIO")!.UploadedFiles.Should().BeGreaterThan(0);
    }

    [Fact]
    public async Task Disk_running_low_with_files_waiting_is_said_once()
    {
        await ConfigureAsync();
        await _service.DisposeAsync();
        _service = NewService(new AircheckArchiveOptions { UtcNow = () => _now, LowDiskBytes = long.MaxValue, Backoff = new[] { TimeSpan.FromMinutes(1) } });
        Attach(_service, _catalog);
        Write(Today.AddDays(-1), 5);
        _s3.Down = true;
        await CycleAsync();
        await CycleAsync();
        _service.StatusOf("RADIO")!.LowDisk.Should().BeTrue();
        lock (_incidents) _incidents.Count(i => i.Contains("Go libres")).Should().Be(1);
    }

    [Fact]
    public async Task Without_a_readable_secret_nothing_leaves_and_the_page_will_say_why()
    {
        await ConfigureAsync(keepHours: 0);
        string path = Write(Today.AddDays(-1), 5);
        await _service.DisposeAsync();
        var otherKey = ServerSecretBox.FromKey(RandomNumberGenerator.GetBytes(32));
        _service = new AircheckArchiveService(Db, otherKey, new AircheckArchiveOptions { UtcNow = () => _now }, _log.CreateLogger("test"));
        Attach(_service, _catalog);
        await CycleAsync();
        _s3.Requests.Should().BeEmpty();
        File.Exists(path).Should().BeTrue();
        var status = _service.StatusOf("RADIO")!;
        status.LastError.Should().Contain("ne se déchiffre pas");
        status.PendingFiles.Should().Be(1);
    }

    [Fact]
    public async Task The_secret_never_reaches_the_log_the_status_or_the_requests()
    {
        await ConfigureAsync(keepHours: 0);
        Write(Today.AddDays(-1), 5);
        _s3.Refuse["PUT"] = (403, "SignatureDoesNotMatch");
        await CycleAsync();
        _s3.Refuse.Clear();
        _s3.Down = true;
        _now = _now.AddMinutes(5);
        await CycleAsync();
        _s3.Down = false;
        _now = _now.AddMinutes(5);
        await CycleAsync(purge: true);

        _log.All.Should().NotContain(FakeS3.SecretKey);
        _s3.Requests.Should().OnlyContain(r => !r.Headers.Contains(FakeS3.SecretKey), "le SDK signe, il n'envoie pas la cle");
        _service.StatusOf("RADIO")!.ToString().Should().NotContain(FakeS3.SecretKey);
        _log.All.Should().NotContain("message du service", "le texte de la reponse du service ne sort pas d'ici");
        using var db = Db();
        (await db.ServerSettings.SingleAsync(s => s.Key == AircheckS3SettingsStore.SettingKey)).Value.Should().NotContain(FakeS3.SecretKey, "chiffree au repos");
    }

    [SkippableFact]
    public async Task A_dead_service_does_not_disturb_a_real_logger()
    {
        // Le logger n'a aucun lien avec ce service : un vrai logger (FFmpeg, pompe, rotation) continue pendant que le service s'acharne sur un S3 muet.
        string? ffmpeg = FfmpegDecoderFactory.Locate();
        Skip.If(ffmpeg is null, "ffmpeg introuvable");
        var format = new AudioFormat(48000, 2);
        await using var logger = new AudioLogger(new AudioLoggerOptions(_root, "RADIO", MinFreeBytes: 0, Rotation: TimeSpan.FromSeconds(1), TimeZone: Paris, StallTimeout: TimeSpan.FromSeconds(1)), ffmpeg!, new TonePcmSource(format));
        var catalog = new AircheckCatalog(_root, "RADIO", Paris, status: () => logger.Status);
        var fast = new AircheckArchiveOptions { ReloadEvery = TimeSpan.FromMilliseconds(100), ScanEvery = TimeSpan.FromMilliseconds(100), ScanDelay = TimeSpan.Zero, QuietAfterWrite = TimeSpan.Zero };
        await using var running = new AircheckArchiveService(Db, _box, fast, _log.CreateLogger("test"));
        running.Attach(new ArchiveStation("RADIO", catalog, () => 30, null));
        var day = DateOnly.FromDateTime(DateTime.UtcNow.AddDays(-3));
        Write(day, 5, written: DateTime.UtcNow.AddHours(-1));
        await ConfigureAsync();
        _s3.Hang = true;
        logger.Start();
        running.Start();
        await Task.Delay(3500);
        logger.Restarts.Should().Be(0, "le chien de garde du logger n'a rien vu");
        logger.StalledSeconds.Should().BeNull();
        logger.Status.IsRecording.Should().BeTrue();
        logger.Status.BytesWritten.Should().BeGreaterThan(0);
        Directory.GetFiles(Path.Combine(_root, "RADIO"), "*.mp3", SearchOption.AllDirectories).Length.Should().BeGreaterThan(2, "rotation chaque seconde, y compris pendant que l'envoi attend");
        _s3.Hang = false;
    }
}
