using System.Buffers;
using System.Diagnostics;
using System.Net;
using System.Net.Http;
using System.Net.Sockets;
using System.Security.Authentication;
using System.Security.Cryptography;
using System.Text;
using Amazon.Runtime;
using Amazon.S3;
using Amazon.S3.Model;

namespace Radio.Server.Core.Airchecks;

/// <summary>Nature d'un echec du service : <see cref="AircheckStoreException.BlocksEverything"/> dit si insister sur le fichier suivant a un sens.</summary>
public enum AircheckStoreFailure { Unreachable, Denied, BucketMissing, Refused }

/// <summary>
/// Echec d'une operation S3, avec un message en francais ecrit ici : jamais le message de la bibliotheque ni le corps de la reponse, qui peuvent contenir la requete signee. <see cref="Cause"/> sert de
/// cle a la regle « une ligne de journal par cause ».
/// </summary>
public sealed class AircheckStoreException : Exception
{
    public AircheckStoreException(AircheckStoreFailure kind, string message, string cause) : base(message)
    {
        Kind = kind;
        Cause = cause;
    }

    public AircheckStoreFailure Kind { get; }
    public string Cause { get; }
    /// <summary>Service coupe, cle refusee, bucket absent : le fichier suivant echouerait de meme, on attend.</summary>
    public bool BlocksEverything => Kind != AircheckStoreFailure.Refused;
}

/// <summary>Ce que HEAD ou un inventaire dit d'un objet.</summary>
public sealed record S3ObjectInfo(string Key, long SizeBytes, string ETag, DateTime? LastModifiedUtc);

/// <summary>Une etape du bouton « Tester ».</summary>
public sealed record AircheckS3TestStep(string Label, bool Ok, string Detail);

public sealed record AircheckS3TestResult(bool Success, IReadOnlyList<AircheckS3TestStep> Steps, long ElapsedMs)
{
    public string Summary => Success ? "écriture, relecture, inventaire et effacement réussis" : Steps.FirstOrDefault(s => !s.Ok)?.Detail ?? "échec";
}

/// <summary>
/// Empreintes d'un fichier local : MD5 et SHA-256 de l'ensemble, MD5 de chaque partie. MD5 parce que c'est ce que les services S3 rendent en ETag et acceptent en Content-MD5 ; SHA-256 pour la relecture,
/// quand l'ETag ne dit rien (chiffrement cote service, autre convention).
/// </summary>
internal sealed record LocalFingerprint(long SizeBytes, string Md5Hex, string Md5Base64, string Sha256Hex, string MultipartETag, IReadOnlyList<string> PartMd5Base64)
{
    public static async Task<LocalFingerprint> ComputeAsync(string path, long partSize, CancellationToken ct)
    {
        using var whole = IncrementalHash.CreateHash(HashAlgorithmName.MD5);
        using var sha = IncrementalHash.CreateHash(HashAlgorithmName.SHA256);
        using var part = IncrementalHash.CreateHash(HashAlgorithmName.MD5);
        using var composite = IncrementalHash.CreateHash(HashAlgorithmName.MD5);
        var parts = new List<string>();
        long size = 0, inPart = 0;
        byte[] buffer = ArrayPool<byte>.Shared.Rent(256 * 1024);
        try
        {
            await using var file = S3ObjectStore.OpenLocal(path);
            while (true)
            {
                int wanted = (int)Math.Min(buffer.Length, partSize - inPart);
                int n = await file.ReadAsync(buffer.AsMemory(0, wanted), ct);
                if (n == 0) break;
                whole.AppendData(buffer, 0, n);
                sha.AppendData(buffer, 0, n);
                part.AppendData(buffer, 0, n);
                size += n;
                inPart += n;
                if (inPart == partSize) { CloseOnePart(); inPart = 0; }
            }
            if (inPart > 0) CloseOnePart();
        }
        finally { ArrayPool<byte>.Shared.Return(buffer); }
        byte[] md5 = whole.GetHashAndReset();
        return new LocalFingerprint(size, Convert.ToHexString(md5).ToLowerInvariant(), Convert.ToBase64String(md5), Convert.ToHexString(sha.GetHashAndReset()).ToLowerInvariant(),
            Convert.ToHexString(composite.GetHashAndReset()).ToLowerInvariant() + "-" + parts.Count, parts);

        void CloseOnePart()
        {
            byte[] hash = part.GetHashAndReset();
            parts.Add(Convert.ToBase64String(hash));
            composite.AppendData(hash);
        }
    }

    /// <summary>L'ETag rendu par le service prouve-t-il le contenu ? Faux ne prouve rien : avec un chiffrement cote service, l'ETag n'est pas une empreinte. Il faut alors relire.</summary>
    public bool EtagProves(string etag) => string.Equals(etag, Md5Hex, StringComparison.OrdinalIgnoreCase) || string.Equals(etag, MultipartETag, StringComparison.OrdinalIgnoreCase);
}

/// <summary>Plafond de debit partage : un seul envoi a la fois dans le processus, mais la relecture de verification y passe aussi.</summary>
internal sealed class UploadLimiter
{
    private readonly object _gate = new();
    private readonly Stopwatch _clock = Stopwatch.StartNew();
    private double _nextFreeSeconds;

    public long BytesPerSecond { get; set; } = 2_000_000;

    public async ValueTask WaitAsync(int bytes, CancellationToken ct)
    {
        double wait;
        lock (_gate)
        {
            double now = _clock.Elapsed.TotalSeconds;
            double start = Math.Max(_nextFreeSeconds, now);
            _nextFreeSeconds = start + bytes / (double)Math.Max(1, BytesPerSecond);
            wait = start - now;
        }
        if (wait > 0.001) await Task.Delay(TimeSpan.FromSeconds(wait), ct);
    }
}

/// <summary>
/// Client S3 des piges, au-dessus d'AWSSDK.S3 (ADR-0057) : les quelques operations utiles, avec des delais courts sur tout ce qui n'est pas un transfert. Toute erreur sort en
/// <see cref="AircheckStoreException"/>. L'adresse, la region et le style de chemin viennent des reglages : aucun fournisseur n'est connu du code. Les sommes de controle automatiques des versions
/// recentes du SDK (CRC32 par defaut, en-tetes de fin « aws-chunked ») sont coupees : plusieurs services compatibles les refusent. L'integrite passe par Content-MD5, compris partout.
/// </summary>
public sealed class S3ObjectStore : IDisposable
{
    /// <summary>Au-dela, envoi en plusieurs parties : une heure a 128 kb/s (57 Mo) passe d'un coup, une heure a 320 kb/s (144 Mo) par morceaux.</summary>
    public const long MultipartThreshold = 64 * 1024 * 1024;
    /// <summary>Taille d'une partie ; le minimum du protocole est de 5 Mo.</summary>
    public const long PartSize = 16 * 1024 * 1024;
    private static readonly TimeSpan SmallOperation = TimeSpan.FromSeconds(15);
    private const string TestFolder = ".radio-test";

    private readonly AmazonS3Client _client;
    private readonly string _bucket;
    private readonly bool _https;

    /// <param name="httpClientFactory">Tests : joindre un faux service sous une adresse quelconque (style d'hote virtuel).</param>
    public S3ObjectStore(AircheckS3Settings settings, HttpClientFactory? httpClientFactory = null)
    {
        _bucket = settings.Bucket;
        _https = settings.Endpoint.StartsWith("https:", StringComparison.OrdinalIgnoreCase);
        var config = new AmazonS3Config
        {
            ServiceURL = settings.Endpoint,
            AuthenticationRegion = settings.Region,
            ForcePathStyle = settings.PathStyle,
            UseHttp = !_https,
            // Sinon le SDK ajoute CRC32 et « aws-chunked » que beaucoup de services compatibles refusent.
            RequestChecksumCalculation = RequestChecksumCalculation.WHEN_REQUIRED,
            ResponseChecksumValidation = ResponseChecksumValidation.WHEN_REQUIRED,
            // Les delais sont poses operation par operation (jetons d'annulation) ; une redirection menerait ailleurs que l'adresse reglee.
            Timeout = TimeSpan.FromHours(6),
            AllowAutoRedirect = false,
            MaxErrorRetry = 1,
        };
        if (httpClientFactory is not null) config.HttpClientFactory = httpClientFactory;
        _client = new AmazonS3Client(new BasicAWSCredentials(settings.AccessKey, settings.SecretKey), config);
    }

    /// <summary>Lecture d'un fichier de pige : partage avec l'ecriture et l'effacement, pour ne jamais gener ni le logger ni sa purge.</summary>
    internal static FileStream OpenLocal(string path)
        => new(path, FileMode.Open, FileAccess.Read, FileShare.ReadWrite | FileShare.Delete, 64 * 1024, FileOptions.Asynchronous | FileOptions.SequentialScan);

    private static CancellationTokenSource Deadline(TimeSpan delay, CancellationToken ct)
    {
        var cts = CancellationTokenSource.CreateLinkedTokenSource(ct);
        cts.CancelAfter(delay);
        return cts;
    }

    /// <summary>Marge d'un transfert au debit plafonne : quatre fois le temps prevu, plus cinq minutes.</summary>
    private static TimeSpan TransferDeadline(long bytes, UploadLimiter? limiter)
        => TimeSpan.FromMinutes(5) + TimeSpan.FromSeconds(4.0 * bytes / Math.Max(1, limiter?.BytesPerSecond ?? 2_000_000));

    private async Task<T> Run<T>(string operation, Func<Task<T>> call, CancellationToken ct)
    {
        try { return await call(); }
        catch (Exception ex) when (ex is not OperationCanceledException || !ct.IsCancellationRequested) { throw Translate(ex, operation); }
    }

    /// <summary>L'objet, ou null s'il n'existe pas.</summary>
    public async Task<S3ObjectInfo?> HeadAsync(string key, CancellationToken ct)
    {
        using var cts = Deadline(SmallOperation, ct);
        try
        {
            var r = await _client.GetObjectMetadataAsync(new GetObjectMetadataRequest { BucketName = _bucket, Key = key }, cts.Token);
            return new S3ObjectInfo(key, r.ContentLength, CleanETag(r.ETag), r.LastModified?.ToUniversalTime());
        }
        catch (AmazonS3Exception ex) when (ex.StatusCode == HttpStatusCode.NotFound && ex.ErrorCode != "NoSuchBucket") { return null; }
        catch (Exception ex) when (ex is not OperationCanceledException || !ct.IsCancellationRequested) { throw Translate(ex, "lire"); }
    }

    /// <summary>Envoie un fichier local : d'un seul tenant, ou en parties au-dela de <see cref="MultipartThreshold"/> (avortees en cas d'echec). Le debit est plafonne.</summary>
    internal async Task UploadAsync(string key, string path, LocalFingerprint fingerprint, string contentType, UploadLimiter? limiter, CancellationToken ct)
    {
        if (fingerprint.SizeBytes < MultipartThreshold) await PutFileAsync(key, path, fingerprint, contentType, limiter, ct);
        else await UploadPartsAsync(key, path, fingerprint, contentType, limiter, ct);
    }

    private async Task PutFileAsync(string key, string path, LocalFingerprint fingerprint, string contentType, UploadLimiter? limiter, CancellationToken ct)
    {
        using var cts = Deadline(TransferDeadline(fingerprint.SizeBytes, limiter), ct);
        await using var file = OpenLocal(path);
        await using var body = new FileWindowStream(file, 0, fingerprint.SizeBytes, limiter);
        var request = new PutObjectRequest
        {
            BucketName = _bucket,
            Key = key,
            InputStream = body,
            AutoCloseStream = false,
            ContentType = contentType,
            MD5Digest = fingerprint.Md5Base64,
            UseChunkEncoding = false,
            DisablePayloadSigning = _https,
        };
        await Run("écrire", () => _client.PutObjectAsync(request, cts.Token), ct);
    }

    private async Task UploadPartsAsync(string key, string path, LocalFingerprint fingerprint, string contentType, UploadLimiter? limiter, CancellationToken ct)
    {
        using var cts = Deadline(TransferDeadline(fingerprint.SizeBytes, limiter), ct);
        var started = await Run("écrire", () => _client.InitiateMultipartUploadAsync(new InitiateMultipartUploadRequest { BucketName = _bucket, Key = key, ContentType = contentType }, cts.Token), ct);
        try
        {
            var etags = new List<PartETag>();
            await using var file = OpenLocal(path);
            for (int i = 0; i < fingerprint.PartMd5Base64.Count; i++)
            {
                long offset = i * PartSize;
                long length = Math.Min(PartSize, fingerprint.SizeBytes - offset);
                await using var body = new FileWindowStream(file, offset, length, limiter);
                var request = new UploadPartRequest
                {
                    BucketName = _bucket,
                    Key = key,
                    UploadId = started.UploadId,
                    PartNumber = i + 1,
                    PartSize = length,
                    InputStream = body,
                    MD5Digest = fingerprint.PartMd5Base64[i],
                    UseChunkEncoding = false,
                    DisablePayloadSigning = _https,
                };
                var part = await Run("écrire", () => _client.UploadPartAsync(request, cts.Token), ct);
                etags.Add(new PartETag(i + 1, part.ETag));
            }
            await Run("écrire", () => _client.CompleteMultipartUploadAsync(new CompleteMultipartUploadRequest { BucketName = _bucket, Key = key, UploadId = started.UploadId, PartETags = etags }, cts.Token), ct);
        }
        catch (Exception)
        {
            // Une partie abandonnee se paye au stockage : on la rend tout de suite, a l'arret du serveur compris. Le nettoyage periodique rattrape l'echec de celui-ci.
            using var abort = new CancellationTokenSource(TimeSpan.FromSeconds(5));
            try { await _client.AbortMultipartUploadAsync(new AbortMultipartUploadRequest { BucketName = _bucket, Key = key, UploadId = started.UploadId }, abort.Token); }
            catch (Exception) { }
            throw;
        }
    }

    /// <summary>Corps de l'objet a partir d'une position, en flux : rien n'est garde en memoire.</summary>
    public async Task<Stream> OpenReadAsync(string key, long offset, CancellationToken ct)
    {
        // Le delai ne porte que sur l'obtention de la reponse : la lecture du corps, elle, dure ce qu'elle dure.
        using var cts = Deadline(SmallOperation, ct);
        // Toujours une plage, meme depuis le debut : sans plage, le SDK compare l'ETag au MD5 du corps en fin de lecture et echoue sur un ETag qui n'est pas une empreinte. L'integrite est verifiee par nous.
        var request = new GetObjectRequest { BucketName = _bucket, Key = key, ByteRange = new ByteRange($"bytes={offset}-") };
        var response = await Run("lire", () => _client.GetObjectAsync(request, cts.Token), ct);
        return new ResponseStream(response);
    }

    /// <summary>Relit l'objet et rend son SHA-256 : la seule preuve qui ne depende d'aucune convention du service.</summary>
    internal async Task<string> HashObjectAsync(string key, long sizeBytes, UploadLimiter? limiter, CancellationToken ct)
    {
        using var cts = Deadline(TransferDeadline(sizeBytes, limiter), ct);
        using var sha = IncrementalHash.CreateHash(HashAlgorithmName.SHA256);
        if (sizeBytes == 0) return Convert.ToHexString(sha.GetHashAndReset()).ToLowerInvariant(); // une plage sur un objet vide serait refusee (416)
        byte[] buffer = ArrayPool<byte>.Shared.Rent(64 * 1024);
        try
        {
            await using var body = await OpenReadAsync(key, 0, cts.Token);
            while (true)
            {
                int n;
                try { n = await body.ReadAsync(buffer, cts.Token); }
                catch (Exception ex) when (ex is not OperationCanceledException || !ct.IsCancellationRequested) { throw Translate(ex, "lire"); }
                if (n == 0) break;
                sha.AppendData(buffer, 0, n);
                if (limiter is not null) await limiter.WaitAsync(n, cts.Token);
            }
        }
        finally { ArrayPool<byte>.Shared.Return(buffer); }
        return Convert.ToHexString(sha.GetHashAndReset()).ToLowerInvariant();
    }

    public async Task DeleteAsync(string key, CancellationToken ct)
    {
        using var cts = Deadline(SmallOperation, ct);
        await Run("effacer", () => _client.DeleteObjectAsync(new DeleteObjectRequest { BucketName = _bucket, Key = key }, cts.Token), ct);
    }

    /// <summary>Inventaire sous un prefixe, page par page.</summary>
    public async IAsyncEnumerable<S3ObjectInfo> ListAsync(string prefix, [System.Runtime.CompilerServices.EnumeratorCancellation] CancellationToken ct)
    {
        string? token = null;
        do
        {
            using var cts = Deadline(TimeSpan.FromSeconds(30), ct);
            var request = new ListObjectsV2Request { BucketName = _bucket, Prefix = prefix, ContinuationToken = token };
            var page = await Run("lister", () => _client.ListObjectsV2Async(request, cts.Token), ct);
            foreach (var o in page.S3Objects ?? new List<S3Object>())
                yield return new S3ObjectInfo(o.Key, o.Size ?? 0, CleanETag(o.ETag), o.LastModified?.ToUniversalTime());
            token = page.IsTruncated == true ? page.NextContinuationToken : null;
        }
        while (token is not null);
    }

    /// <summary>Rend les envois en parties abandonnes sous un prefixe (arret brutal du serveur). Un service qui ne le sait pas faire n'en fait pas une erreur : ce n'est que du menage.</summary>
    public async Task<int> AbortStaleUploadsAsync(string prefix, DateTime olderThanUtc, CancellationToken ct)
    {
        int aborted = 0;
        using var cts = Deadline(TimeSpan.FromSeconds(30), ct);
        try
        {
            var page = await _client.ListMultipartUploadsAsync(new ListMultipartUploadsRequest { BucketName = _bucket, Prefix = prefix }, cts.Token);
            foreach (var upload in page.MultipartUploads ?? new List<MultipartUpload>())
            {
                if (upload.Initiated is not { } initiated || initiated.ToUniversalTime() >= olderThanUtc || !upload.Key.StartsWith(prefix, StringComparison.Ordinal)) continue;
                await _client.AbortMultipartUploadAsync(new AbortMultipartUploadRequest { BucketName = _bucket, Key = upload.Key, UploadId = upload.UploadId }, cts.Token);
                aborted++;
            }
        }
        catch (Exception ex) when (ex is not OperationCanceledException || !ct.IsCancellationRequested) { }
        return aborted;
    }

    /// <summary>
    /// Bouton « Tester » : ecrit, relit, liste et efface un petit objet sous le prefixe, et dit quelle etape echoue. N'efface rien d'autre que l'objet qu'il a ecrit. Aucune cle secrete dans le resultat.
    /// </summary>
    public static async Task<AircheckS3TestResult> TestAsync(AircheckS3Settings settings, HttpClientFactory? httpClientFactory, CancellationToken ct)
    {
        var watch = Stopwatch.StartNew();
        var steps = new List<AircheckS3TestStep>();
        S3ObjectStore created;
        try { created = new S3ObjectStore(settings, httpClientFactory); }
        catch (Exception ex) when (ex is not OperationCanceledException)
        {
            return new AircheckS3TestResult(false, new[] { new AircheckS3TestStep("Écriture", false, "La bibliothèque S3 refuse ces réglages : vérifiez l'adresse et la région.") }, watch.ElapsedMilliseconds);
        }
        using var store = created;
        string folder = (settings.Prefix.Length == 0 ? "" : settings.Prefix + "/") + TestFolder + "/";
        string key = folder + Guid.NewGuid().ToString("N") + ".txt";
        byte[] content = Encoding.UTF8.GetBytes("Essai du serveur d'antenne " + DateTime.UtcNow.ToString("O") + "\n");
        bool written = false;
        try
        {
            using var cts = Deadline(TimeSpan.FromSeconds(15), ct);
            await using var body = new MemoryStream(content);
            await store.Run("écrire", () => store._client.PutObjectAsync(new PutObjectRequest
            {
                BucketName = store._bucket,
                Key = key,
                InputStream = body,
                AutoCloseStream = false,
                ContentType = "text/plain",
                MD5Digest = Convert.ToBase64String(MD5.HashData(content)),
                UseChunkEncoding = false,
                DisablePayloadSigning = store._https,
            }, cts.Token), ct);
            written = true;
            steps.Add(new AircheckS3TestStep("Écriture", true, $"objet d'essai écrit ({content.Length} octets)"));
        }
        catch (AircheckStoreException ex) { steps.Add(new AircheckS3TestStep("Écriture", false, ex.Message)); }
        if (written)
        {
            try
            {
                await using var read = await store.OpenReadAsync(key, 0, ct);
                using var copy = new MemoryStream();
                await read.CopyToAsync(copy, ct);
                bool same = copy.ToArray().AsSpan().SequenceEqual(content);
                steps.Add(new AircheckS3TestStep("Relecture", same, same ? "le contenu relu est identique" : "le contenu relu diffère de ce qui a été écrit"));
            }
            catch (AircheckStoreException ex) { steps.Add(new AircheckS3TestStep("Relecture", false, ex.Message)); }
            catch (Exception ex) when (ex is not OperationCanceledException || !ct.IsCancellationRequested) { steps.Add(new AircheckS3TestStep("Relecture", false, Translate(ex, "lire").Message)); }
            try
            {
                bool found = false;
                await foreach (var o in store.ListAsync(folder, ct)) found |= o.Key == key;
                steps.Add(new AircheckS3TestStep("Inventaire", found, found ? "l'objet d'essai apparaît dans la liste" : "l'objet d'essai n'apparaît pas dans la liste : la purge distante ne fonctionnera pas"));
            }
            catch (AircheckStoreException ex) { steps.Add(new AircheckS3TestStep("Inventaire", false, ex.Message + " La purge distante en a besoin.")); }
            try
            {
                await store.DeleteAsync(key, ct);
                steps.Add(new AircheckS3TestStep("Effacement", true, "objet d'essai effacé"));
            }
            catch (AircheckStoreException ex) { steps.Add(new AircheckS3TestStep("Effacement", false, $"{ex.Message} L'objet d'essai reste dans le bucket, sous {folder}.")); }
        }
        return new AircheckS3TestResult(steps.All(s => s.Ok) && steps.Count == 4, steps, watch.ElapsedMilliseconds);
    }

    public void Dispose() => _client.Dispose();

    private static string CleanETag(string? etag) => (etag ?? "").Trim().Trim('"').ToLowerInvariant();

    /// <summary>Un code d'erreur du service n'entre dans un message que s'il a la forme d'un code : le reste de la reponse n'en sort pas.</summary>
    private static string SafeCode(string? code) => code is { Length: > 0 and <= 64 } && code.All(c => char.IsAsciiLetterOrDigit(c) || c == '.') ? code : "";

    internal static AircheckStoreException Translate(Exception ex, string operation)
    {
        switch (ex)
        {
            case AircheckStoreException known:
                return known;
            case AmazonS3Exception s3:
                return FromService(s3, operation);
            case AmazonServiceException service when service.StatusCode != 0:
                return FromStatus((int)service.StatusCode, SafeCode(service.ErrorCode), operation);
            case OperationCanceledException:
                return Unreachable("Le service S3 n'a pas répondu à temps.", "delai");
        }
        for (Exception? inner = ex; inner is not null; inner = inner.InnerException)
        {
            if (inner is AmazonS3Exception nested) return FromService(nested, operation);
            if (inner is OperationCanceledException or TimeoutException) return Unreachable("Le service S3 n'a pas répondu à temps.", "delai");
            if (inner is SocketException socket)
                return socket.SocketErrorCode switch
                {
                    SocketError.HostNotFound or SocketError.TryAgain or SocketError.NoData => Unreachable("Adresse du service introuvable (DNS) : vérifiez-la.", "dns"),
                    SocketError.ConnectionRefused => Unreachable("Le service refuse la connexion : vérifiez l'adresse et le port.", "refus"),
                    _ => Unreachable("Service S3 injoignable (réseau).", "reseau"),
                };
            if (inner is AuthenticationException) return Unreachable("Certificat TLS du service refusé : le serveur ne lui fait pas confiance.", "tls");
        }
        return ex is HttpRequestException or IOException or AmazonClientException
            ? Unreachable("Service S3 injoignable (réseau).", "reseau")
            : new AircheckStoreException(AircheckStoreFailure.Refused, $"Échec inattendu pendant l'opération ({ex.GetType().Name}).", "inattendu:" + ex.GetType().Name);
    }

    private static AircheckStoreException Unreachable(string message, string cause) => new(AircheckStoreFailure.Unreachable, message, cause);

    private static AircheckStoreException FromService(AmazonS3Exception ex, string operation) => FromStatus((int)ex.StatusCode, SafeCode(ex.ErrorCode), operation);

    private static AircheckStoreException FromStatus(int status, string code, string operation) => code switch
    {
        "NoSuchBucket" => new(AircheckStoreFailure.BucketMissing, "Bucket introuvable : vérifiez son nom, l'adresse du service et le style de chemin.", code),
        "InvalidAccessKeyId" => new(AircheckStoreFailure.Denied, "Clé d'accès inconnue du service.", code),
        "SignatureDoesNotMatch" => new(AircheckStoreFailure.Denied, "Signature refusée par le service : clé secrète fausse, ou région incorrecte.", code),
        "RequestTimeTooSkewed" => new(AircheckStoreFailure.Denied, "L'horloge de ce serveur est trop éloignée de celle du service.", code),
        "AuthorizationHeaderMalformed" => new(AircheckStoreFailure.Denied, "Région refusée par le service : vérifiez-la.", code),
        "AccessDenied" => new(AircheckStoreFailure.Denied, $"Accès refusé : cette clé n'a pas le droit {(operation[0] is 'é' or 'e' ? "d'" : "de ")}{operation} dans ce bucket.", code + ":" + operation),
        _ when status is 401 or 403 => new(AircheckStoreFailure.Denied, $"Accès refusé (HTTP {status}) : vérifiez la clé d'accès, la clé secrète et ses droits pour {operation} dans ce bucket.", "denied:" + operation),
        _ when status is 301 or 302 or 307 or 308 => new(AircheckStoreFailure.Refused, $"Le service redirige (HTTP {status}) : vérifiez l'adresse, la région et le style de chemin.", "redirect"),
        _ when status >= 500 => new(AircheckStoreFailure.Unreachable, $"Le service S3 est en difficulté (HTTP {status}{(code.Length > 0 ? ", " + code : "")}).", "http" + status),
        _ => new(AircheckStoreFailure.Refused, $"Le service S3 refuse l'opération (HTTP {status}{(code.Length > 0 ? ", " + code : "")}).", "http" + status + ":" + code),
    };

    /// <summary>Corps d'une reponse GET, qui rend la connexion avec lui.</summary>
    private sealed class ResponseStream : Stream
    {
        private readonly GetObjectResponse _response;
        private readonly Stream _body;

        public ResponseStream(GetObjectResponse response)
        {
            _response = response;
            _body = response.ResponseStream;
        }

        public override bool CanRead => true;
        public override bool CanSeek => false;
        public override bool CanWrite => false;
        public override long Length => throw new NotSupportedException();
        public override long Position { get => throw new NotSupportedException(); set => throw new NotSupportedException(); }
        public override void Flush() { }
        public override int Read(byte[] buffer, int offset, int count) => _body.Read(buffer, offset, count);
        public override Task<int> ReadAsync(byte[] buffer, int offset, int count, CancellationToken cancellationToken) => _body.ReadAsync(buffer, offset, count, cancellationToken);
        public override ValueTask<int> ReadAsync(Memory<byte> buffer, CancellationToken cancellationToken = default) => _body.ReadAsync(buffer, cancellationToken);
        public override long Seek(long offset, SeekOrigin origin) => throw new NotSupportedException();
        public override void SetLength(long value) => throw new NotSupportedException();
        public override void Write(byte[] buffer, int offset, int count) => throw new NotSupportedException();

        protected override void Dispose(bool disposing)
        {
            if (disposing) _response.Dispose();
            base.Dispose(disposing);
        }
    }
}

/// <summary>
/// Une tranche d'un fichier local vue comme un flux que le SDK peut rembobiner (nouvel essai) : position propre, debit plafonne a la lecture. Le fichier reste ouvert par l'appelant : plusieurs parties
/// peuvent le partager l'une apres l'autre.
/// </summary>
internal sealed class FileWindowStream : Stream
{
    private const int MaxChunk = 64 * 1024;
    private readonly FileStream _file;
    private readonly long _start;
    private readonly long _length;
    private readonly UploadLimiter? _limiter;
    private long _position;

    public FileWindowStream(FileStream file, long start, long length, UploadLimiter? limiter)
    {
        _file = file;
        _start = start;
        _length = length;
        _limiter = limiter;
    }

    public override bool CanRead => true;
    public override bool CanSeek => true;
    public override bool CanWrite => false;
    public override long Length => _length;
    public override long Position { get => _position; set => _position = Math.Clamp(value, 0, _length); }
    public override void Flush() { }

    public override long Seek(long offset, SeekOrigin origin)
    {
        Position = origin switch { SeekOrigin.Begin => offset, SeekOrigin.Current => _position + offset, _ => _length + offset };
        return _position;
    }

    public override int Read(byte[] buffer, int offset, int count) => Read(buffer.AsSpan(offset, count));

    /// <summary>Sans plafond : le SDK ne lit de facon synchrone que pour calculer une empreinte, ce qui ne sort pas sur le reseau.</summary>
    public override int Read(Span<byte> buffer)
    {
        int wanted = (int)Math.Min(buffer.Length, _length - _position);
        if (wanted <= 0) return 0;
        _file.Position = _start + _position;
        int n = _file.Read(buffer[..wanted]);
        _position += n;
        return n;
    }

    public override Task<int> ReadAsync(byte[] buffer, int offset, int count, CancellationToken cancellationToken) => ReadAsync(buffer.AsMemory(offset, count), cancellationToken).AsTask();

    public override async ValueTask<int> ReadAsync(Memory<byte> buffer, CancellationToken cancellationToken = default)
    {
        int wanted = (int)Math.Min(Math.Min(buffer.Length, MaxChunk), _length - _position);
        if (wanted <= 0) return 0;
        if (_limiter is not null) await _limiter.WaitAsync(wanted, cancellationToken);
        _file.Position = _start + _position;
        int n = await _file.ReadAsync(buffer[..wanted], cancellationToken);
        _position += n;
        return n;
    }

    public override void SetLength(long value) => throw new NotSupportedException();
    public override void Write(byte[] buffer, int offset, int count) => throw new NotSupportedException();
}
