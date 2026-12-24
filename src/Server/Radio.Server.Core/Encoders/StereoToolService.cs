using System.Globalization;
using System.Text.Json;
using Microsoft.Extensions.Logging;
using Microsoft.Extensions.Logging.Abstractions;
using Radio.Contracts;
using Radio.Server.Data;
using Radio.Server.Encoders.Processing;

namespace Radio.Server.Core.Encoders;

/// <summary>Reglages de demarrage du traitement integre (valeurs par defaut = image Docker : binaire sous /opt/stereotool).</summary>
public sealed record StereoToolServiceOptions(
    /// <summary>Racine des fichiers (<see cref="StereoToolStore.DefaultRoot"/>).</summary>
    string StateRoot,
    /// <summary>RADIO_STEREOTOOL_CMD : non vide, il active le traitement integre et donne le chemin du binaire.</summary>
    string? EnvCommand = null,
    string DefaultCommand = "/opt/stereotool/stereo_tool_cmd",
    int DefaultWebPort = 8091,
    /// <summary>-l de stereo_tool_cmd ; 0 = non passe (complement ADR-0041 du 2026-10-03 : -l soupconne d'ajouter du silence quand l'entree arrive en retard).</summary>
    int DefaultLowLatency = 0,
    /// <summary>Retard commun du traite et du brut (ms), borne a 100 – 5000.</summary>
    int DefaultDelayMs = 2000,
    /// <summary>Priorite visee pour Stereo Tool sous Linux (le moteur d'antenne passe devant ; complement ADR-0040 du 2026-09-29).</summary>
    int? NiceTarget = 5,
    TimeSpan? PollEvery = null,
    StereoToolEngineOptions? Engine = null)
{
    public TimeSpan PollEveryValue => PollEvery ?? TimeSpan.FromSeconds(2);
}

/// <summary>
/// Traitement Stereo Tool integre d'une station (ADR-0041), cote serveur : reglages en base (actif, chemin, port de l'interface web, retard,
/// bypass persiste), preset et licence en fichiers (<see cref="StereoToolStore"/>), superviseur (<see cref="StereoToolEngine"/>) sur le
/// routeur des encodeurs. Relu toutes les 2 s : un bypass ou un preset pose par la ligne de commande s'applique sans redemarrer le serveur.
/// Incidents d'antenne (« traitement ») sur panne et retour ; etat pour l'API, le WebSocket, la ligne d'etat du journal et status.json.
/// </summary>
public sealed class StereoToolService : IAsyncDisposable
{
    private readonly int _stationId;
    private readonly string _stationCode;
    private readonly ServerSettingsStore _settings;
    private readonly StereoToolServiceOptions _o;
    private readonly Action<IncidentDto>? _raiseIncident;
    private readonly ILogger _log;
    private readonly CancellationTokenSource _cts = new();
    private readonly SemaphoreSlim _reloadGate = new(1, 1);
    private Task? _poller;
    private string _lastStatusKey = "";
    private int _webPort;
    private string? _binaryPath;
    private string? _activeSha;

    public StereoToolService(int stationId, string stationCode, Func<RadioDbContext> db, SignalRouter router, StereoToolServiceOptions options,
        Action<IncidentDto>? raiseIncident = null, ILoggerFactory? loggerFactory = null)
    {
        _stationId = stationId;
        _stationCode = stationCode;
        _settings = new ServerSettingsStore(db);
        _o = options;
        _raiseIncident = raiseIncident;
        _log = (ILogger?)loggerFactory?.CreateLogger<StereoToolService>() ?? NullLogger.Instance;
        Store = new StereoToolStore(options.StateRoot, stationCode);
        Engine = new StereoToolEngine(router, options.Engine, loggerFactory?.CreateLogger<StereoToolEngine>());
        Engine.Incident += OnIncident;
        Engine.StateChanged += _ => PublishIfChanged();
        Engine.LatencyMeasured += OnLatencyMeasured;
    }

    public StereoToolStore Store { get; }
    public StereoToolEngine Engine { get; }
    public int StationId => _stationId;
    public string StationCode => _stationCode;

    /// <summary>Etat change (etat, detail, preset, licence) : pousse au WebSocket.</summary>
    public event Action<StereoToolStatusDto>? StatusChanged;

    /// <summary>Niveau des sorties « traité » (dB, 0 a -24), brut de remplacement compris, relu avec les autres reglages.</summary>
    public double OutputGainDb { get; private set; }

    /// <summary>Port local de l'interface web de Stereo Tool quand elle tourne (mandataire de l'API) ; null sinon.</summary>
    public int? UiPort => Engine.Status.Running && _webPort > 0 ? _webPort : null;

    public async Task StartAsync(CancellationToken ct = default)
    {
        try { Store.EnsureDirectories(); }
        catch (Exception ex) { _log.LogWarning("Stereo Tool : dossier {Dir} inaccessible ({Error})", Store.StationDirectory, ex.Message); }
        try { await ReloadAsync(ct); }
        catch (Exception ex) { _log.LogWarning("Stereo Tool : reglages illisibles pour l'instant ({Error}) ; traitement desactive en attendant", ex.Message); }
        Engine.Start();
        _poller = Task.Run(async () =>
        {
            while (!_cts.IsCancellationRequested)
            {
                try { await Task.Delay(_o.PollEveryValue, _cts.Token); } catch (OperationCanceledException) { break; }
                try { await ReloadAsync(_cts.Token); }
                catch (OperationCanceledException) { break; }
                catch (Exception ex) { _log.LogDebug("Stereo Tool : reglages non relus ({Error})", ex.Message); }
                WriteStatusFile();
                PublishIfChanged();
            }
        });
    }

    /// <summary>Relit reglages, preset et licence, et donne au superviseur le lancement voulu (meme signature = rien ne bouge).</summary>
    public async Task ReloadAsync(CancellationToken ct = default)
    {
        await _reloadGate.WaitAsync(ct);
        try
        {
            string code = _stationCode;
            var s = await _settings.GetManyAsync(new[]
            {
                ServerSettingsStore.StereoToolEnabledKey(code), ServerSettingsStore.StereoToolCommandKey(code), ServerSettingsStore.StereoToolWebPortKey(code),
                ServerSettingsStore.StereoToolLowLatencyKey(code), ServerSettingsStore.StereoToolDelayKey(code), ServerSettingsStore.StereoToolBypassKey(code),
                ServerSettingsStore.StereoToolLatencyKey(code), ServerSettingsStore.StereoToolOutputGainKey(code),
            }, ct);
            bool enabled = !string.IsNullOrWhiteSpace(_o.EnvCommand) || IsOn(s.GetValueOrDefault(ServerSettingsStore.StereoToolEnabledKey(code)));
            string command = !string.IsNullOrWhiteSpace(_o.EnvCommand) ? _o.EnvCommand!.Trim()
                : s.GetValueOrDefault(ServerSettingsStore.StereoToolCommandKey(code)) is { Length: > 0 } c ? c : _o.DefaultCommand;
            int webPort = Int(s, ServerSettingsStore.StereoToolWebPortKey(code), _o.DefaultWebPort);
            int lowLatency = Int(s, ServerSettingsStore.StereoToolLowLatencyKey(code), _o.DefaultLowLatency);
            int delayMs = Int(s, ServerSettingsStore.StereoToolDelayKey(code), _o.DefaultDelayMs);
            bool bypass = IsOn(s.GetValueOrDefault(ServerSettingsStore.StereoToolBypassKey(code)));
            var sts = Store.Active();
            // La latence calibree ne vaut que pour ce preset ET ce -l (la faible latence change le retard de Stereo Tool).
            _activeSha = HintKey(sts?.Sha256, lowLatency);
            Engine.LatencyHintFrames = ParseHint(s.GetValueOrDefault(ServerSettingsStore.StereoToolLatencyKey(code)), _activeSha);
            Engine.OutputDelayMs = delayMs;
            Engine.Bypass = bypass;
            Engine.Router.ProcessedGainDb = OutputGainDb = StereoToolSettings.ParseOutputGainDb(s.GetValueOrDefault(ServerSettingsStore.StereoToolOutputGainKey(code)));
            _webPort = enabled ? webPort : 0;
            _binaryPath = enabled ? command : null;
            Engine.Configure(enabled
                ? new StereoToolLaunch(command, sts is null ? null : Path.Combine(Store.StsDirectory, sts.FileName), Store.ReadLicence(), webPort, lowLatency,
                    Engine.Router.Format.SampleRate, _o.NiceTarget, Store.HomeDirectory, StsSha256: sts?.Sha256)
                : null);
        }
        finally { _reloadGate.Release(); }
    }

    private static bool IsOn(string? v) => v is not null && (v.Equals("on", StringComparison.OrdinalIgnoreCase) || v.Equals("true", StringComparison.OrdinalIgnoreCase) || v == "1");

    private static int Int(IReadOnlyDictionary<string, string> s, string key, int fallback)
        => int.TryParse(s.GetValueOrDefault(key), NumberStyles.Integer, CultureInfo.InvariantCulture, out int v) ? v : fallback;

    /// <summary>Cle de la derniere latence calibree : empreinte du preset et -l (« sha256/l0 »).</summary>
    internal static string HintKey(string? sha256, int lowLatency) => $"{sha256 ?? "aucun"}/l{Math.Max(0, lowLatency).ToString(CultureInfo.InvariantCulture)}";

    /// <summary>« sha256/l0:trames » : la latence n'est reprise que pour le meme preset et le meme -l.</summary>
    internal static int? ParseHint(string? value, string sha)
    {
        if (string.IsNullOrEmpty(value)) return null;
        int sep = value.LastIndexOf(':');
        if (sep <= 0 || !string.Equals(value[..sep], sha, StringComparison.OrdinalIgnoreCase)) return null;
        return int.TryParse(value[(sep + 1)..], NumberStyles.Integer, CultureInfo.InvariantCulture, out int frames) && frames >= 0 ? frames : null;
    }

    private void OnLatencyMeasured(int frames, string signature)
    {
        string sha = _activeSha ?? "aucun";
        _ = Task.Run(async () =>
        {
            try { await _settings.SetAsync(ServerSettingsStore.StereoToolLatencyKey(_stationCode), $"{sha}:{frames.ToString(CultureInfo.InvariantCulture)}"); }
            catch (Exception ex) { _log.LogDebug("Latence de Stereo Tool non enregistree : {Error}", ex.Message); }
        });
    }

    private void OnIncident(string message, bool recovered)
    {
        try { _raiseIncident?.Invoke(new IncidentDto(DateTime.UtcNow, "traitement", message, null, "server")); }
        catch (Exception ex) { _log.LogWarning("Incident de traitement non transmis : {Error}", ex.Message); }
        PublishIfChanged();
    }

    // ------------------------------------------------------------------ etat

    public StereoToolStatusDto Status
    {
        get
        {
            var e = Engine.Status;
            StereoToolStsDto? sts = null;
            (bool Registered, string? Suffix, DateTime? UpdatedUtc) licence = (false, null, null);
            try { sts = Store.Active(); licence = Store.LicenceInfo(); } catch (Exception) { }
            int? port = _webPort > 0 ? _webPort : null;
            return new StereoToolStatusDto(e.Configured, e.State, StereoToolEngine.Label(e.State), e.Detail, e.BypassRequested, e.Running, e.BinaryFound, _binaryPath,
                port, e.Running && port is not null, e.LatencyMs is double l ? Math.Round(l, 1) : null, Math.Round(e.OutputDelayMs), e.MarginMs is double m ? Math.Round(m) : null,
                e.Restarts, e.StateSinceUtc, e.LastError, sts, licence.Registered, licence.Suffix, licence.UpdatedUtc, StereoToolStore.LicenceText(licence.Registered, licence.Suffix));
        }
    }

    /// <summary>Morceau de la ligne d'etat du journal (« traitement TRAITÉ (latence calibrée 52 ms) ») ; vide quand le traitement integre est desactive.</summary>
    public string StatusLine()
    {
        var e = Engine.Status;
        if (e.State == ProcessingState.Off) return "";
        string extra = e.State switch
        {
            ProcessingState.Processed => (e.LatencyMs is double l ? (e.LatencyCalibrated ? $" (latence calibrée {l:F0} ms)" : $" (latence non calibrée {l:F0} ms)") : "")
                + (OutputGainDb < 0 ? $", niveau {OutputGainDb.ToString("0.0", CultureInfo.InvariantCulture)} dB" : ""),
            ProcessingState.Failsafe => e.LastError is { } err ? $" ({err})" : "",
            _ => "",
        };
        return $"traitement {StereoToolEngine.Label(e.State)}{extra}";
    }

    private void PublishIfChanged()
    {
        StereoToolStatusDto status;
        try { status = Status; } catch (Exception) { return; }
        string key = $"{status.State}|{status.Detail}|{status.BypassRequested}|{status.ActiveSts?.FileName}|{status.LicenceRegistered}|{status.LicenceSuffix}|{status.ProcessRunning}|{status.Enabled}";
        if (key == _lastStatusKey) return;
        _lastStatusKey = key;
        WriteStatusFile(status);
        try { StatusChanged?.Invoke(status); } catch (Exception) { }
    }

    private void WriteStatusFile(StereoToolStatusDto? status = null)
    {
        try
        {
            status ??= Status;
            Store.WriteStatus(JsonSerializer.Serialize(new { writtenAtUtc = DateTime.UtcNow, station = _stationCode, status }, new JsonSerializerOptions(JsonSerializerDefaults.Web) { WriteIndented = true }));
        }
        catch (Exception) { }
    }

    // ------------------------------------------------------------------ commandes (API, auditees par l'appelant)

    /// <summary>Bypass persiste (survit au redemarrage) et applique tout de suite.</summary>
    public async Task SetBypassAsync(bool bypass, CancellationToken ct = default)
    {
        await StereoToolSettings.SetBypassAsync(_settings, _stationCode, bypass, ct);
        Engine.Bypass = bypass;
        PublishIfChanged();
    }

    /// <summary>Niveau des sorties « traité » (reduction en dB), persiste et applique tout de suite en rampe ; retourne la valeur gardee.</summary>
    public async Task<double> SetOutputGainAsync(double db, CancellationToken ct = default)
    {
        double kept = await StereoToolSettings.SetOutputGainAsync(_settings, _stationCode, db, ct);
        Engine.Router.ProcessedGainDb = OutputGainDb = kept;
        WriteStatusFile();
        return kept;
    }

    /// <summary>RADIO_STEREOTOOL_CMD est pose : le traitement integre est actif quel que soit le reglage en base.</summary>
    public bool ForcedByEnvironment => !string.IsNullOrWhiteSpace(_o.EnvCommand);

    /// <summary>Active ou desactive le traitement integre (reglage en base, administration web) et l'applique tout de suite.</summary>
    public async Task SetEnabledAsync(bool enabled, CancellationToken ct = default)
    {
        if (enabled) await StereoToolSettings.EnableAsync(_settings, Store, _stationCode, ct: ct);
        else await StereoToolSettings.DisableAsync(_settings, _stationCode, ct);
        await ReloadAsync(ct);
        PublishIfChanged();
    }

    public async Task<StereoToolStsUploadResultDto> UploadStsAsync(Stream content, string fileName, long? length, string? user, CancellationToken ct = default)
    {
        var (sts, check) = await Store.SaveStsAsync(content, fileName, user, length, ct);
        await ReloadAsync(ct);
        PublishIfChanged();
        bool enabled = Engine.Desired is not null;
        string message = enabled
            ? $"Preset « {sts.Name} » enregistré : Stereo Tool redémarre avec lui (son brut aligné pendant quelques secondes)."
            : $"Preset « {sts.Name} » enregistré : il sera chargé à l'activation du traitement intégré.";
        return new StereoToolStsUploadResultDto(sts, check.Warnings, message);
    }

    public async Task<StereoToolStsDto> ActivateStsAsync(string fileName, CancellationToken ct = default)
    {
        var sts = Store.Activate(fileName);
        await ReloadAsync(ct);
        PublishIfChanged();
        return sts;
    }

    public async Task SetLicenceAsync(string key, CancellationToken ct = default)
    {
        Store.SetLicence(key);
        await ReloadAsync(ct);
        PublishIfChanged();
    }

    public async Task<bool> ClearLicenceAsync(CancellationToken ct = default)
    {
        bool removed = Store.ClearLicence();
        await ReloadAsync(ct);
        PublishIfChanged();
        return removed;
    }

    public async ValueTask DisposeAsync()
    {
        _cts.Cancel();
        if (_poller is not null) { try { await _poller; } catch (Exception) { } }
        await Engine.DisposeAsync();
        _cts.Dispose();
    }
}
