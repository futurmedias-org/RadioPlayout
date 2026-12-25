using System.Net.WebSockets;
using System.Text;
using System.Text.Json;
using Radio.Automation;
using Radio.Automation.Cartwall;
using Radio.Automation.VoiceTracking;
using Radio.Client.Core;
using Radio.Client.Core.Api;
using Radio.Contracts;

/// <summary>Un appel d'un magasin : ses arguments (JSON), les réponses du serveur, les requêtes sorties et ce que l'appelant reçoit (« ok », ou l'erreur).</summary>
internal sealed record Case(string Name, int Minor, bool Policy, List<string> Args, List<Reply> Replies, List<Received> Requests, string Result);

internal static class Requests
{
    private const string Token = "entete.eyJpYXQiOjE3OTgyMDAwMDAsImV4cCI6MTc5ODI0MzIwMH0.signature";
    private const string Renewed = "entete.eyJpYXQiOjE3OTgyMDAwMDAsImV4cCI6MTc5ODI0MzIwMH0.renouvele";
    private static string Login(int minor, string token = Token)
        => $$"""{"token":"{{token}}","expiresUtc":"2099-01-01T00:00:00Z","user":{"id":1,"username":"admin","displayName":"Admin","role":3,"isEnabled":true},"stations":[],"serverContract":"1.{{minor}}"}""";

    private static readonly List<Case> Cases = new();
    private static Recorder _server = null!;
    private static Scratch _tmp = null!;

    private const string Hour = "2026-12-24T18:00:00Z";
    private static readonly DateTime H = new(2026, 12, 24, 18, 0, 0, DateTimeKind.Utc);
    private static readonly DateTime H2 = new DateTime(2026, 12, 24, 19, 30, 0, DateTimeKind.Utc).AddTicks(1234567);
    private const string Missing = """{"error":"introuvable","detail":"plus la"}""";

    private static T Arg<T>(string json) => JsonSerializer.Deserialize<T>(json, ApiClient.Json)!;
    private static Reply Ok(string body = "{}") => new(200, body, "application/json; charset=utf-8");
    private static Reply Error(int status, string body = "") => new(status, body, body.Length == 0 ? null : "application/json");
    private static List<Reply> One(string body = "{}") => new() { Ok(body) };

    private static async Task<string> Outcome(Func<Task<object?>> call)
    {
        try
        {
            return await call() switch
            {
                null => "ok null",
                bool b => b ? "ok vrai" : "ok faux",
                string s => "ok " + s,
                int n => "ok " + n,
                long n => "ok " + n,
                _ => "ok",
            };
        }
        catch (Exception ex) { return ex.GetType().Name + " : " + ex.Message; }
    }

    private static async Task Add(string name, int minor, List<Reply> replies, Func<ApiClient, Task<object?>> call, string[]? args = null, bool login = true, bool policy = false)
    {
        // Un client neuf par cas : ni connexion ni cookie d'un cas à l'autre.
        using var api = new ApiClient(_server.Address, TimeSpan.FromSeconds(5), certificates: policy ? new ServerCertificatePolicy(new ClientConfig(), () => { }) : null);
        if (login)
        {
            _server.Script(new[] { Ok(Login(minor)) });
            await api.LoginAsync("admin", "motdepasse");
        }
        _server.Script(replies);
        string result = (await Outcome(() => call(api))).Replace($"127.0.0.1:{_server.Port}", "HOTE").Replace(_tmp.Dir, "DOSSIER");
        Cases.Add(new Case(name, login ? minor : -1, policy, (args ?? Array.Empty<string>()).ToList(), replies, _server.Received, result));
    }

    private static Task Add(string name, string reply, Func<ApiClient, Task<object?>> call, params string[] args) => Add(name, 37, One(reply), call, args);

    private static async Task<object?> Box<T>(Task<T> task) => await task;
    private static async Task<object?> Done(Task task) { await task; return "fait"; }

    public static async Task<object> Run()
    {
        using var server = _server = new Recorder();
        using var tmp = _tmp = new Scratch();
        await Session();
        await Stores();
        await Media();
        await Log();
        await LogErrors();
        await Transfers();
        await Link();
        return Cases;
    }

    // ------------------------------------------------------------------ connexion, jeton, erreurs

    private static async Task Session()
    {
        string login = Login(37);
        var plain = Array.Empty<string>();
        await Add("connexion", 0, One(login), a => Box(a.LoginAsync("Élodie", "mot \"de\" passe +&é")), plain, login: false);
        await Add("connexion_poste_reste", 0, One(login), a => Box(a.LoginAsync("admin", "x", "STUDIO 1", remember: true)), plain, login: false);
        await Add("connexion_compressee", 0, One(login), a => Box(a.LoginAsync("admin", "x")), plain, login: false, policy: true);
        await Add("second_facteur", 0, One(login), a => Box(a.VerifyTotpAsync("defi+/=", "123456", "STUDIO 1", remember: true)), plain, login: false);
        await Add("reprise", 0, One(login), a => Box(a.ResumeSessionAsync("renouv", "STUDIO 1", " 123456 ")), plain, login: false);
        await Add("reprise_sans_code", 0, One(login), a => Box(a.ResumeSessionAsync("renouv", null, "  ")), plain, login: false);
        await Add("code_session", 37, One(Login(37, Renewed)), a => Box(a.ConfirmSessionCodeAsync(" 654321 ")));
        await Add("deconnexion", 37, One(), a => Box(a.LogoutAsync("renouv")));
        await Add("deconnexion_sans_jeton", 37, new() { Error(500) }, a => Box(a.LogoutAsync()));
        await Add("deconnexion_ancien_serveur", 22, One(), a => Box(a.LogoutAsync()));
        await Add("enrolement", 0, One(), a => Box(a.BeginTotpEnrollmentAsync("defi")), plain, login: false);
        await Add("enrolement_confirme", 0, One($$"""{"login":{{login}},"recoveryCodes":["a"]}"""), a => Box(a.ConfirmTotpEnrollmentAsync("defi", "123456", "STUDIO 1")), plain, login: false);
        await Add("jeton_repris", 0, One("""{"user":{"id":1,"username":"admin","displayName":"A"},"stations":[]}"""), a => Box(a.ResumeAsync("abc.def.ghi")), plain, login: false);
        await Add("jeton_refuse", 0, new() { Error(401) }, a => Box(a.ResumeAsync("abc.def.ghi")), plain, login: false);
        await Add("renouvellement", 37, One(Login(37, Renewed)), a => Box(a.RefreshAsync()));
        await Add("renouvellement_refuse", 37, new() { Error(401) }, a => Box(a.RefreshAsync()));
        await Add("renouvellement_absent", 37, new() { Error(404) }, a => Box(a.RefreshAsync()));
        await Add("version", 0, One(), a => Box(a.VersionAsync()), plain, login: false);
        await Add("sante", 0, new() { new Reply(503, "{}", "application/json") }, a => Box(a.HealthAsync()), plain, login: false);
        await Add("sante_refusee", 0, new() { Error(500, Missing) }, a => Box(a.HealthAsync()), plain, login: false);
        await Add("stations", "[]", a => Box(a.StationsAsync()));
        await Add("rejeu_apres_401", 37, new() { Error(401), Ok(Login(37, Renewed)), Ok("[]") }, a => Box(a.StationsAsync()));
        await Add("rejeu_corps_apres_401", 37, new() { Error(401), Ok(Login(37, Renewed)), Ok("[]") }, a => Done(a.PostAsync("/api/essai", new LoginRequest("a", "b", null))));
        await Add("rejeu_refuse", 37, new() { Error(401), Ok(Login(37, Renewed)), Error(401) }, a => Box(a.StationsAsync()));
        await Add("session_expiree", 37, new() { Error(401), Error(401) }, async a =>
        {
            string first = await Outcome(() => Box(a.StationsAsync()));
            return first + " ; puis " + await Outcome(() => Box(a.StationsAsync()));
        });
        await Add("renouvellement_impossible", 37, new() { Error(401, Missing), Error(503) }, a => Box(a.StationsAsync()));
        await Add("cookies", 37, new() { new Reply(200, "[]", "application/json", "Set-Cookie: affinite=abc; Path=/"), Ok("[]") }, async a =>
        {
            await a.StationsAsync();
            return (await a.StationsAsync()).Count;
        });
        foreach (int status in new[] { 301, 302, 303, 307, 308 })
        {
            await Add($"redirection_get_{status}", 37, new() { new Reply(status, "", null, "Location: /ailleurs?x=1"), Ok("[]") }, a => Box(a.StationsAsync()));
            await Add($"redirection_post_{status}", 37, new() { new Reply(status, "", null, "Location: /ailleurs"), Ok("{}") }, a => Done(a.PostAsync("/api/essai", new LoginRequest("a", "b", null))));
        }
        await Add("coupure_get", 37, new() { new Reply(0), new Reply(0), new Reply(0), new Reply(0), new Reply(0), new Reply(0) }, a => Box(a.StationsAsync()));
        await Add("coupure_post", 37, new() { new Reply(0), new Reply(0) }, a => Done(a.PostAsync("/api/essai", new LoginRequest("a", "b", null))));
        await Add("coupure_delete", 37, new() { new Reply(0), Ok("true") }, a => Box(a.DeleteAsync<bool>("/api/essai")));
        await Add("coupure_post_vide", 37, new() { new Reply(0), Ok("{}") }, a => Done(a.PostAsync("/api/essai", null)));
        await Add("reponse_vide", 37, new() { new Reply(204) }, a => Box(a.GetAsync<int>("/api/essai")));
        await Add("reponse_nulle", "null", a => Box(a.GetAsync<GenerationJobDto?>("/api/essai")));
        await Add("erreur_texte", 37, new() { new Reply(500, "panne é", "text/plain; charset=utf-8") }, a => Box(a.GetAsync<int>("/api/essai")));
        await Add("erreur_latin1", 37, new() { new Reply(502, "<html>", "text/html; charset=iso-8859-1") }, a => Box(a.GetAsync<int>("/api/essai")));
        await Add("erreur_json", 37, new() { Error(409, Missing) }, a => Box(a.GetAsync<int>("/api/essai")));
        await Add("erreur_json_abime", 37, new() { Error(409, "{\"error\":") }, a => Box(a.GetAsync<int>("/api/essai")));
        await Add("erreur_sans_detail", 37, new() { Error(426, """{"error":"contrat"}""") }, a => Box(a.GetAsync<int>("/api/essai")));
        await Add("chaine", "\"é\"", a => Box(a.GetStringAsync("api/essai?x=é à b")));
        await Add("brut", "{}", a => Done(a.PutRawAsync("/api/essai", "{\"é\":1}", "application/json")));
    }

    // ------------------------------------------------------------------ comptes, piges, cues, cartwall, traitement

    private static async Task Stores()
    {
        const string cues = """{"cueInMs":100,"segueMs":5000,"gainOverrideDb":-1.5}""";
        await Add("cues", "{}", a => Box(new ApiCueStore(a).GetAsync(12)));
        await Add("cues_absents", 37, new() { Error(404) }, a => Box(new ApiCueStore(a).GetAsync(12)));
        await Add("cues_enregistres", "{}", a => Box(new ApiCueStore(a).SaveAsync(12, Arg<ManualCuesDto>(cues))), cues);

        await Add("cartwall", CartwallLayout.Default().ToJson(), a => Box(new ApiCartwallStore(a, "TEST", _tmp.At("cartwall")).LoadAsync(1)));
        await Add("cartwall_enregistre", "", a => Done(new ApiCartwallStore(a, "TEST", _tmp.At("cartwall")).SaveAsync(1, CartwallLayout.Default())));

        const string user = """{"username":"élodie b","displayName":"É","password":"motdepasse1","role":2,"isEnabled":true,"allowedStations":["A"]}""";
        await Add("comptes", "[]", a => Box(new ApiUserAdminStore(a).ListAsync()));
        await Add("compte_enregistre", "{}", a => Box(new ApiUserAdminStore(a).UpsertAsync(Arg<UserUpsertRequest>(user))), user);
        await Add("compte_supprime", "true", a => Box(new ApiUserAdminStore(a).DeleteAsync("élodie b/c?d#e'(x)*!")));
        foreach (int status in new[] { 400, 401, 403, 404, 409, 426, 500 })
        {
            var replies = status == 401 ? new List<Reply> { Error(401), Error(401) } : new List<Reply> { Error(status, Missing) };
            await Add($"compte_erreur_{status}", 37, replies, a => Box(new ApiUserAdminStore(a).ListAsync()));
            await Add($"traitement_erreur_{status}", 37, replies, a => Box(new ApiStereoToolStore(a, "TEST").GetStatusAsync()));
        }
        await Add("traitement_absent", 37, new() { Error(404) }, a => Box(new ApiStereoToolStore(a, "TEST").GetStatusAsync()));
        await Add("traitement_non_tenue", 37, new() { Error(404, """{"error":"station non tenue ici"}""") }, a => Box(new ApiStereoToolStore(a, "TEST").GetStatusAsync()));
        await Add("traitement_illisible", "pas du json", a => Box(Prefix(new ApiStereoToolStore(a, "TEST").GetStatusAsync())));

        var day = new DateOnly(2026, 12, 3);
        await Add("piges", "[]", a => Box(new ApiAircheckStore(a, "TEST").ListAsync(day, day.AddDays(5))));
        await Add("pige_telechargee", "son", a => Done(new ApiAircheckStore(a, "TEST").DownloadAsync(day, 7, _tmp.At("pige.mp3"))));
        await Add("pige_ecoutee", "son", a => Done(new ApiAircheckStore(a, "TEST").FetchForListeningAsync(day, 17, _tmp.At("ecoute.mp3"))));
        await Add("pige_reglages", "{}", a => Box(new ApiAircheckStore(a, "TEST").GetSettingsAsync()));
        await Add("pige_reglages_enregistres", "{}", a => Box(new ApiAircheckStore(a, "TEST").SaveSettingsAsync(30)));
        await Add("pige_qualite", "{}", a => Box(new ApiAircheckStore(a, "TEST").SaveSettingsAsync(30, 192)));

        const string output = """{"id":3,"name":"Web","isEnabled":true,"serverKind":0,"host":"h","port":8000,"mount":"/m","user":"source","password":"x"}""";
        ApiStereoToolStore Tool(ApiClient a) => new(a, "TÉST 1");
        await Add("traitement_bypass", "{}", a => Box(Tool(a).SetBypassAsync(true)));
        await Add("traitement_preset", "{}", a => Box(Tool(a).UploadStsAsync(_tmp.Write("Préréglage n°1.sts", "contenu"))));
        await Add("traitement_preset_lu", "contenu", a => Done(Tool(a).DownloadActiveStsAsync(_tmp.At("actif.sts"))));
        await Add("traitement_licence", "{}", a => Box(Tool(a).SetLicenceAsync("cle-factice")));
        await Add("traitement_licence_effacee", "{}", a => Box(Tool(a).ClearLicenceAsync()));
        await Add("traitement_interface", """{"url":"/ui/x?t=1","expiresUtc":"2026-12-24T18:00:00Z"}""", async a => (await Tool(a).OpenUiAsync()).ToString());
        await Add("sorties", "[]", a => Box(new ApiBroadcastOutputStore(a, "TEST").ListAsync()));
        await Add("sortie_enregistree", "{}", a => Box(new ApiBroadcastOutputStore(a, "TEST").SaveAsync(Arg<BroadcastOutputUpsertDto>(output))), output);
        await Add("sortie_supprimee", "true", a => Box(new ApiBroadcastOutputStore(a, "TEST").DeleteAsync(3)));
        await Add("sortie_essayee", "{}", a => Box(new ApiBroadcastOutputStore(a, "TEST").TestAsync(Arg<BroadcastOutputUpsertDto>(output))), output);
    }

    /// <summary>Le texte exact d'une erreur JSON vient de la bibliothèque : seul le début compte.</summary>
    private static async Task<T> Prefix<T>(Task<T> task)
    {
        try { return await task; }
        catch (StereoToolException ex) { throw new StereoToolException(ex.Message[..(ex.Message.IndexOf(" : ", StringComparison.Ordinal) + 3)]); }
    }

    // ------------------------------------------------------------------ médiathèque

    private static async Task Media()
    {
        ApiMediaStore M(ApiClient a) => new(a, "TEST");
        await Add("media_arbre", "{}", a => Box(M(a).TreeAsync()));
        foreach (var (name, q) in new[]
        {
            ("media_page", """{"take":200}"""),
            ("media_page_vide", """{"text":"   ","filter":"","orderBy":"","skip":0,"take":50}"""),
            ("media_page_complete", """{"text":"été & \"hiver\" 100%+","kind":2,"categoryId":3,"folderId":4,"filter":"nouveau","orderBy":"title","descending":true,"skip":200,"take":100,"includeSecondary":true}"""),
        }) await Add(name, "{}", a => Box(M(a).PageAsync(Arg<MediaQueryDto>(q))), q);
        await Add("media_page_genre_inconnu", "{}", a => Box(M(a).PageAsync(Arg<MediaQueryDto>("""{"kind":99}"""))), """{"kind":99}""");
        await Add("media_fiche", "{}", a => Box(M(a).DetailAsync(5)));
        await Add("media_fiche_absente", 37, new() { Error(404, Missing) }, a => Box(M(a).DetailAsync(5)));
        await Add("media_historique", "{}", a => Box(M(a).HistoryAsync(5)));
        await Add("media_historique_absent", 37, new() { Error(404) }, a => Box(M(a).HistoryAsync(5, 10)));
        const string update = """{"title":"T","artist":"A","kind":1,"categoryId":2,"isEnabled":true,"startDate":"2026-12-24T00:00:00","daypartHoursMask":16777215,"daypartDaysMask":127,"gainOverrideDb":-2.5}""";
        await Add("media_modifie", "{}", a => Box(M(a).UpdateAsync(5, Arg<MediaUpdateRequest>(update))), update);
        await Add("media_categories", "[]", a => Box(M(a).CategoriesAsync()));
        const string upload = """{"categoryId":7,"fileName":"","length":0}""";
        const string upload2 = """{"categoryId":7,"fileName":"Été à l'usine #1.wav","length":8,"keepFileTags":false,"title":"Un titre & co","artist":""}""";
        await Add("media_envoi", "{}", a => Box(M(a).UploadAsync(_tmp.Write("jingle été.wav", "contenu!"), Arg<MediaUploadRequest>(upload))), upload);
        await Add("media_envoi_complet", "{}", a => Box(M(a).UploadAsync(_tmp.Write("jingle été.wav", "contenu!"), Arg<MediaUploadRequest>(upload2))), upload2);
        await Add("media_envoi_vide", "{}", a => Box(M(a).UploadAsync(_tmp.Write("vide.wav", ""), Arg<MediaUploadRequest>(upload))), upload);
        await Add("media_envoi_rejoue", 37, new() { Error(401), Ok(Login(37, Renewed)), Ok() }, a => Box(M(a).UploadAsync(_tmp.Write("jingle été.wav", "contenu!"), Arg<MediaUploadRequest>(upload))), new[] { upload });
        await Add("media_envoi_absent", "{}", a => Box(M(a).UploadAsync(_tmp.At("rien.wav"), Arg<MediaUploadRequest>(upload))), upload);
        const string delete = """{"ids":[1,2],"confirmed":true}""";
        await Add("media_supprime", "{}", a => Box(M(a).DeleteAsync(Arg<MediaDeleteRequest>(delete))), delete);
        await Add("media_supprime_ancien", 23, One(), a => Box(M(a).DeleteAsync(Arg<MediaDeleteRequest>(delete))), new[] { delete });
        await Add("media_hors_diffusion", "true", a => Box(M(a).DisableAsync(5)));
        await Add("media_remis", "true", a => Box(M(a).RestoreAsync(5)));
        const string move = """{"ids":[1,2],"categoryId":3,"folderId":4,"fromFolderId":5,"confirmed":true}""";
        await Add("media_range", "{}", a => Box(M(a).MoveAsync(Arg<MediaMoveRequest>(move))), move);
        await Add("media_range_ancien", 37, new() { Error(404) }, a => Box(M(a).MoveAsync(Arg<MediaMoveRequest>(move))), new[] { move });
        await Add("media_range_405", 37, new() { Error(405) }, a => Box(M(a).MoveAsync(Arg<MediaMoveRequest>(move))), new[] { move });
        await Add("media_range_refuse", 37, new() { Error(404, Missing) }, a => Box(M(a).MoveAsync(Arg<MediaMoveRequest>(move))), new[] { move });
        const string undo = """{"categories":[{"categoryId":3,"ids":[1]}],"folderId":4,"folderAdded":[1],"folderRemoved":[]}""";
        await Add("media_annule", "{}", a => Box(M(a).UndoMoveAsync(Arg<MediaMoveUndoDto>(undo))), undo);
        await Add("dossier_cree", "{}", a => Box(M(a).CreateFolderAsync("Été")));
        await Add("dossier_cree_dans", "{}", a => Box(M(a).CreateFolderAsync("Été", 4)));
        await Add("dossier_deplace", "{}", a => Box(M(a).MoveFolderAsync(4, null, true)));
        await Add("dossier_deplace_ancien", 35, One(), a => Box(M(a).MoveFolderAsync(4, 1)));
        await Add("dossier_supprime", "true", a => Box(M(a).DeleteFolderAsync(4)));
        const string category = """{"code":"POP","name":"Pop","kind":1,"color":"#112233"}""";
        await Add("categorie_creee", "{}", a => Box(M(a).CreateCategoryAsync(Arg<CategoryCreateRequest>(category))), category);
        await Add("categorie_creee_ancien", 13, new() { Error(404) }, a => Box(M(a).CreateCategoryAsync(Arg<CategoryCreateRequest>(category))), new[] { category });
        await Add("categorie_supprimee", "{}", a => Box(M(a).DeleteCategoryAsync(3)));
        await Add("categorie_supprimee_ancien", 24, One(), a => Box(M(a).DeleteCategoryAsync(3)));
        const string membership = """{"ids":[1],"categoryId":3,"remove":true}""";
        await Add("categorie_secondaire", "{}", a => Box(M(a).SetSecondaryCategoryAsync(Arg<MediaCategoryMembershipRequest>(membership))), membership);
        await Add("categorie_secondaire_ancien", 32, One(), a => Box(M(a).SetSecondaryCategoryAsync(Arg<MediaCategoryMembershipRequest>(membership))), new[] { membership });
    }

    // ------------------------------------------------------------------ log

    private static ApiLogStore L(ApiClient a, TimeSpan? lost = null) => new(a, "TEST")
    {
        GenerationPollInterval = TimeSpan.Zero,
        GenerationLostLimit = lost ?? TimeSpan.FromMinutes(1),
        GenerationStartRetryLimit = lost ?? TimeSpan.FromMinutes(1),
    };

    private const string Job = """{"id":"abc/é","stationId":1,"state":0,"startedBy":"admin","startedUtc":"2026-12-24T18:00:00Z","request":{"fromUtc":"2026-12-24T18:00:00Z","toUtc":"2026-12-24T19:00:00Z"},"step":0,"hoursDone":0,"hoursTotal":1}""";
    private static string JobIn(GenerationJobState state, string more = "") => Job.Replace("\"state\":0", $"\"state\":{JsonSerializer.Serialize(state, ApiClient.Json)}{more}");
    private const string Generation = """{"fromUtc":"2026-12-24T18:00:00Z","toUtc":"2026-12-25T18:00:00Z","overwrite":false,"keepManual":true,"seed":4}""";
    private const string HourRange = """{"fromUtc":"2026-12-24T18:00:00Z","toUtc":"2026-12-25T18:00:00Z","hourFrom":6,"hourTo":9}""";

    private static async Task Log()
    {
        await Add("log_heures", "[]", a => Box(L(a).GetHoursAsync(1, H, H2)));
        await Add("log_heures_liste", "[]", a => Box(L(a).GetHoursAsync(1, DateTime.SpecifyKind(H, DateTimeKind.Unspecified), H2, 3)));
        await Add("log_remplace", "{}", a => Box(L(a).ReplaceEntryAsync(1, 9)));
        await Add("log_retire", "{}", a => Box(L(a).RemoveEntryAsync(1, 9)));
        await Add("log_deplace", "{}", a => Box(L(a).MoveEntryAsync(1, 9, 4)));
        await Add("log_apercu_generation", "{}", a => Box(L(a).PreviewGenerationAsync(1, H, H2, 2)));
        await Add("log_heure_regeneree", "{}", a => Box(L(a).RegenerateHourAsync(1, H, 2)));
        await Add("log_suite_apercu", "{}", a => Box(L(a).RegenerateLoadedHourAsync(1, DateTime.SpecifyKind(H, DateTimeKind.Unspecified), false)));
        await Add("log_suite_confirmee", "{}", a => Box(L(a).RegenerateLoadedHourAsync(1, H, true, "jeton")));
        await Add("log_suite_ancien", 25, One(), a => Box(L(a).RegenerateLoadedHourAsync(1, H, true)));
        await Add("log_recharge", "{}", a => Box(L(a).ReloadLoadedHourAsync(1, H, true, "jeton")));
        await Add("log_recharge_ancien", 34, One(), a => Box(L(a).ReloadLoadedHourAsync(1, H, true)));
        await Add("log_recharge_404", 37, new() { Error(404) }, a => Box(L(a).ReloadLoadedHourAsync(1, H, true)));
        await Add("log_heure_libre", "{}", a => Box(L(a).SetHourFreeAsync(1, H, true)));
        await Add("log_heure_libre_ancien", 28, One(), a => Box(L(a).SetHourFreeAsync(1, H, true)));
        await Add("log_heure_libre_404", 37, new() { Error(404) }, a => Box(L(a).SetHourFreeAsync(1, H, true)));
        await Add("log_ecran_retire", "{}", a => Box(L(a).RemoveScreenFromHourAsync(1, H, 3)));
        await Add("log_ligne_ecran_retiree", "{}", a => Box(L(a).RemoveScreenLineFromHourAsync(1, H, 3, 9)));
        await Add("log_ecran_deplace", "{}", a => Box(L(a).MoveScreenInHourAsync(1, H, 3, 5, 12, ScreenMoveTiming.Ask)));
        await Add("log_ecran_deplace_ancien", 33, One(), a => Box(L(a).MoveScreenInHourAsync(1, H, 3, 5, null)));
        await Add("log_ecran_apercu", "{}", a => Box(L(a).PreviewScreenMoveAsync(1, H, 3, 5)));
        await Add("log_ecran_apercu_404", 37, new() { Error(404) }, a => Box(L(a).PreviewScreenMoveAsync(1, H, 3, 5)));
        await Add("log_retrait_groupe", "{}", a => Box(L(a).RemoveEntriesAsync(1, new long[] { 4, 5 })));
        await Add("log_retrait_groupe_ancien", 31, One(), a => Box(L(a).RemoveEntriesAsync(1, new long[] { 4 })));
        await Add("log_retrait_groupe_404", 37, new() { Error(404) }, a => Box(L(a).RemoveEntriesAsync(1, new long[] { 4 })));
        await Add("log_insere", "{}", a => Box(L(a).InsertEntryAsync(1, H, 2, 55)));
        await Add("log_insere_fin", "{}", a => Box(L(a).InsertEntryAsync(1, H, int.MaxValue, 55, 3)));
        await Add("log_listes", "[]", a => Box(L(a).GetListsAsync(1)));
        const string list = """{"id":3,"stationId":1,"code":"PUB","name":"Pub","insertOffsetMin":20,"sortOrder":1}""";
        await Add("log_liste_enregistree", "{}", a => Box(L(a).SaveListAsync(Arg<LogListDto>(list))), list);
        await Add("log_liste_supprimee", "true", a => Box(L(a).DeleteListAsync(1, 3)));
        await Add("horloges", "[]", a => Box(L(a).GetClocksAsync(1)));
        const string clock = """{"id":1,"stationId":1,"code":"H1","name":"Horloge","slots":[]}""";
        await Add("horloge_enregistree", "{}", a => Box(L(a).SaveClockAsync(Arg<ClockDto>(clock))), clock);
        await Add("horloge_supprimee", "true", a => Box(L(a).DeleteClockAsync(1, 2)));
        await Add("grille", "[]", a => Box(L(a).GetGridAsync(1, 2)));
        const string cells = """[{"dayOfWeek":1,"hour":6,"clockId":2},{"dayOfWeek":2,"hour":7,"clockId":0,"rotation":"A","logListId":3,"musicTemplateId":4}]""";
        await Add("grille_ecrite", "", a => Done(L(a).SetGridAsync(1, Arg<List<GridAssignmentDto>>(cells))), cells);
        await Add("grille_copiee", "", a => Done(L(a).CopyDayAsync(1, 1, 2, 3)));
        await Add("exceptions", "[]", a => Box(L(a).GetExceptionsAsync(1)));
        const string exception = """{"id":0,"date":"2026-12-25","hour":8,"clockId":2,"note":"Noël"}""";
        await Add("exception_ajoutee", "{}", a => Box(L(a).AddExceptionAsync(1, Arg<GridExceptionDto>(exception))), exception);
        await Add("exception_retiree", "true", a => Box(L(a).RemoveExceptionAsync(1, 6)));
        await Add("sequences", "[]", a => Box(L(a).GetTemplatesAsync(1)));
        const string template = """{"id":0,"stationId":1,"code":"S","name":"Séquence","slots":[]}""";
        await Add("sequence_enregistree", "{}", a => Box(L(a).SaveTemplateAsync(Arg<MusicTemplateDto>(template))), template);
        await Add("sequence_supprimee", "{}", a => Box(L(a).DeleteTemplateAsync(1, 6)));
        await Add("sequence_supprimee_ancien", 27, One(), a => Box(L(a).DeleteTemplateAsync(1, 6)));
        await Add("sequence_supprimee_404", 37, new() { Error(404) }, a => Box(L(a).DeleteTemplateAsync(1, 6)));
        await Add("sequence_supprimee_409", 37, new() { Error(409, Missing) }, a => Box(L(a).DeleteTemplateAsync(1, 6)));
        await Add("sequence_supprimee_500", 37, new() { Error(500, Missing) }, a => Box(L(a).DeleteTemplateAsync(1, 6)));
        await Add("log_categories", "[]", a => Box(L(a).GetCategoriesAsync(1)));
        await Add("regles", "{}", a => Box(L(a).GetRulesAsync(1)));
        const string rules = """{"artistSeparationMin":60,"titleSeparationMin":120,"albumSeparationMin":0,"noConsecutiveSlow":true,"slowEnergyMax":2,"randomWindowPercent":20,"hourToleranceSec":30}""";
        await Add("regles_enregistrees", "", a => Done(L(a).SaveRulesAsync(1, Arg<RotationRulesDto>(rules))), rules);
        await Add("regles_categories", "[]", a => Box(L(a).GetCategoryRulesAsync(1)));
        const string rule = """{"categoryId":3,"titleSeparationMin":90}""";
        await Add("regle_categorie", "", a => Done(L(a).SaveCategoryRuleAsync(Arg<CategoryRuleDto>(rule))), rule);
        await Add("campagnes", "[]", a => Box(L(a).GetCampaignsAsync(1)));
        await Add("campagnes_toutes", "[]", a => Box(L(a).GetCampaignsAsync(1, true)));
        const string campaign = """{"id":0,"stationId":1,"name":"Garage & fils","mediaItemId":5,"startDate":"2026-12-01","endDate":"2026-12-31","priority":1,"isActive":true,"slots":[]}""";
        await Add("campagne_enregistree", "{}", a => Box(L(a).SaveCampaignAsync(Arg<AdCampaignDto>(campaign))), campaign);
        await Add("campagne_supprimee", "true", a => Box(L(a).DeleteCampaignAsync(1, 8)));
        await Add("campagne_bilan", "{}", a => Box(L(a).CampaignReportAsync(1, 8, H, H2)));
        await Add("log_export", "#EXTM3U", a => Box(L(a).ExportHourAsync(1, H, "m3u", 2)));
        await Add("log_import_m3u", "{}", a => Box(L(a).ImportHourAsync(1, H, "#EXTM3U\né.wav", 2)));
        await Add("log_import_xml", "{}", a => Box(L(a).ImportHourAsync(1, H, "  <log/>")));
        const string overlay = """{"filePath":"/v.wav","title":"Voix","durationMs":4000,"cueInMs":10,"cueOutMs":3900,"offsetMs":2000,"gainDb":1.5}""";
        await Add("voix_posee", "{}", a => Box(L(a).SetOverlayAsync(1, 9, Arg<VoiceOverlayDto>(overlay))), overlay);
        await Add("voix_retiree", "{}", a => Box(L(a).SetOverlayAsync(1, 9, null)));
        await Add("voix_a_preparer", "{}", a => Box(L(a).GetVoiceTrackScheduleAsync(1, new DateOnly(2026, 1, 2), 7)));
        const string fill = """{"mediaItemId":77,"previousCues":{"cueInMs":0,"cueOutMs":1000,"gainDb":0},"duck":{"duckDb":-9}}""";
        await Add("emplacement_rempli", "{}", a => Box(L(a).FillVoiceSlotAsync(1, 9, Arg<VoiceSlotFillRequest>(fill))), fill);
        await Add("emplacement_vide", "{}", a => Box(L(a).ClearVoiceSlotAsync(1, 9)));
        await Add("generation_courante", Job, a => Box(L(a).CurrentGenerationAsync(1)));
        await Add("generation_courante_aucune", "null", a => Box(L(a).CurrentGenerationAsync(1)));
        await Add("generation_courante_404", 37, new() { Error(404) }, a => Box(L(a).CurrentGenerationAsync(1)));
        await Add("generation_courante_ancien", 26, One(), a => Box(L(a).CurrentGenerationAsync(1)));
        string done = JobIn(GenerationJobState.Succeeded, ",\"report\":{}");
        await Add("generation_simple", 37, new() { Ok(done) }, a => Box(L(a).GenerateAsync(1, H, H2, true)));
        await Add("generation_suivie", 37, new() { Ok(Job), Ok(Job), Ok(done) }, a => Box(L(a).RunGenerationAsync(1, Arg<GenerationRequestDto>(Generation))), new[] { Generation });
        await Add("generation_ancien", 26, One(), a => Box(L(a).RunGenerationAsync(1, Arg<GenerationRequestDto>(Generation))), new[] { Generation });
        await Add("generation_sans_route", 37, new() { Error(404), Ok() }, a => Box(L(a).RunGenerationAsync(1, Arg<GenerationRequestDto>(Generation))), new[] { Generation });
        await Add("generation_sans_route_plage", 37, new() { Error(404), Ok() }, a => Box(L(a).RunGenerationAsync(1, Arg<GenerationRequestDto>(HourRange))), new[] { HourRange });
    }

    private static async Task LogErrors()
    {
        Task<object?> Run(ApiClient a, TimeSpan? lost = null) => Box(L(a, lost).RunGenerationAsync(1, Arg<GenerationRequestDto>(Generation)));
        var args = new[] { Generation };
        const string busy = """{"error":"génération en cours","detail":"par marc","code":"generation_busy"}""";
        await Add("generation_occupee", 37, new() { Error(409, busy), Ok(Job) }, a => Run(a), args);
        await Add("generation_occupee_inconnue", 37, new() { Error(409, busy), Error(500) }, a => Run(a), args);
        await Add("generation_interrompue", 37, new() { Ok(JobIn(GenerationJobState.Failed, ",\"error\":\"disque plein\"")) }, a => Run(a), args);
        await Add("generation_reponse_perdue", 37, new() { Error(502), Ok(JobIn(GenerationJobState.Succeeded, ",\"report\":{}")) }, a => Run(a), args);
        await Add("generation_jamais_partie", 37, new() { Error(502), Error(504) }, a => Run(a, TimeSpan.Zero), args);
        await Add("generation_perdue", 37, new() { Ok(Job), Error(404, Missing) }, a => Run(a), args);
        await Add("generation_suivi_coupe", 37, new() { Ok(Job), Error(500), Ok(JobIn(GenerationJobState.Succeeded, ",\"report\":{}")) }, a => Run(a), args);
        await Add("generation_suivi_refuse", 37, new() { Ok(Job), Error(403, Missing) }, a => Run(a), args);
        await Add("generation_session_perdue", 37, new() { Ok(Job), Error(401), Error(401) }, a => Run(a), args);
        await Add("generation_refusee", 37, new() { Error(400, Missing) }, a => Run(a), args);
        await Add("generation_ancien_occupee", 26, new() { Error(409, busy) }, a => Run(a), args);
        await Add("generation_ancien_mandataire", 26, new() { Error(504) }, a => Run(a), args);
        await Add("generation_ancien_coupee", 26, new() { new Reply(0) }, a => Run(a), args);
        foreach (int status in new[] { 502, 503, 504 })
        {
            await Add($"heure_regeneree_{status}", 37, new() { Error(status) }, a => Box(L(a).RegenerateHourAsync(1, H, 0)));
            await Add($"suite_confirmee_{status}", 37, new() { Error(status) }, a => Box(L(a).RegenerateLoadedHourAsync(1, H, true)));
            await Add($"suite_apercu_{status}", 37, new() { Error(status) }, a => Box(L(a).RegenerateLoadedHourAsync(1, H, false)));
            await Add($"recharge_{status}", 37, new() { Error(status) }, a => Box(L(a).ReloadLoadedHourAsync(1, H, true)));
            await Add($"ecran_retire_{status}", 37, new() { Error(status) }, a => Box(L(a).RemoveScreenFromHourAsync(1, H, 3)));
            await Add($"ligne_retiree_{status}", 37, new() { Error(status) }, a => Box(L(a).RemoveScreenLineFromHourAsync(1, H, 3, 4)));
            await Add($"ecran_deplace_{status}", 37, new() { Error(status) }, a => Box(L(a).MoveScreenInHourAsync(1, H, 3, 4, null)));
            await Add($"retrait_{status}", 37, new() { Error(status) }, a => Box(L(a).RemoveEntriesAsync(1, new long[] { 1 })));
            await Add($"sequence_{status}", 37, new() { Error(status) }, a => Box(L(a).DeleteTemplateAsync(1, 6)));
        }
        await Add("heure_regeneree_503_ecrit", 37, new() { Error(503, Missing) }, a => Box(L(a).RegenerateHourAsync(1, H, 0)));
        await Add("heure_regeneree_coupee", 37, new() { new Reply(0) }, a => Box(L(a).RegenerateHourAsync(1, H, 0)));
        await Add("recharge_coupee", 37, new() { new Reply(0) }, a => Box(L(a).ReloadLoadedHourAsync(1, H, true)));
        await Add("retrait_500", 37, new() { Error(500, Missing) }, a => Box(L(a).RemoveEntriesAsync(1, new long[] { 1 })));
        await Add("retrait_coupe", 37, new() { new Reply(0) }, a => Box(L(a).RemoveEntriesAsync(1, new long[] { 1 })));
    }

    // ------------------------------------------------------------------ voix, fichiers

    private const string Voice = """{"cueInMs":10,"cueOutMs":3900,"segueMs":3500,"gainDb":-1.5}""";
    private const string Previous = """{"cueInMs":0,"cueOutMs":200000,"segueMs":195000,"fadeOutMs":2000,"gainDb":0}""";
    private static VoiceTrackPlanResult Plan(bool duck)
    {
        string file = _tmp.Write("prise é.wav", "RIFFson");
        var entry = new PlaylistEntry { Id = 1, Kind = ItemKind.Voicetrack, Title = "Voix é", Artist = "", FilePath = file, DurationMs = 4000, Cues = Arg<CuePointsDto>(Voice), Duck = duck ? new VoiceDuckDto(-9, 300, 700) : null };
        return new VoiceTrackPlanResult(entry, Arg<CuePointsDto>(Previous), new VoiceTrackTimeline(1, 2, 4000), Array.Empty<string>());
    }

    private static async Task Transfers()
    {
        const string placed = """{"track":{"mediaItemId":77,"filePath":"/srv/vt/x.wav","durationMs":4100,"cues":{"cueInMs":0,"gainDb":0},"recordedAtUtc":"2026-12-24T18:00:00Z","recordedBy":"admin","title":"Titre du serveur"},"hour":null}""";
        ApiVoiceTrackStore V(ApiClient a) => new(a, "TEST", "Élodie");
        await Add("voix_deposee", placed, async a =>
        {
            var plan = Plan(true);
            long id = await V(a).CommitAsync(1, 9, plan);
            return $"{id} {plan.VoiceTrack.FilePath}";
        });
        await Add("voix_apres", placed, a => Box(V(a).CommitToLogAsync(1, Plan(false), 5, 6)));
        await Add("voix_avant", placed, a => Box(V(a).CommitToLogAsync(1, Plan(true), null, 6)));
        await Add("voix_emplacement", placed, a => Box(V(a).CommitToSlotAsync(1, Plan(false), 8)));
        await Add("voix_deposee_rejouee", 37, new() { Error(401), Ok(Login(37, Renewed)), Ok(placed) }, a => Box(V(a).CommitAsync(1, 9, Plan(false))));
        const string overlay = """{"filePath":"FICHIER","title":"Voix","durationMs":4000,"cueInMs":10,"cueOutMs":3900,"offsetMs":2000,"gainDb":1.5}""";
        await Add("voix_posee_deposee", placed, async a =>
        {
            var o = await V(a).CommitOverlayAsync(1, Arg<VoiceOverlayDto>(overlay) with { FilePath = _tmp.Write("posee.wav", "RIFF") });
            return JsonSerializer.Serialize(o, ApiClient.Json);
        }, overlay);

        // Noms de fichier dans le multipart : guillemets, signes réservés, autres alphabets, nom long.
        var names = new[] { "simple.wav", "deux mots.wav", "l'été (1).wav", "prise 100%.wav", "a\"b.wav", "a;b=c,d.wav", "日本語.wav", "a*b!~@#&+.wav", "tab\tici.wav", "barre\\oblique.wav", "[a]{b}<c>?:.wav", new string('é', 40) + ".wav" };
        for (int i = 0; i < names.Length; i++)
        {
            string name = names[i];
            await Add($"voix_nom_{i}", placed, a => Box(V(a).CommitOverlayAsync(1, Arg<VoiceOverlayDto>(overlay) with { FilePath = _tmp.Write(name, "RIFF") })), overlay, name);
        }

        await Add("media_fichier", "contenu", async a =>
        {
            await a.DownloadMediaAsync(12, _tmp.At("media.wav"));
            return File.ReadAllText(_tmp.At("media.wav"));
        });
        async Task<object?> Resume(ApiClient a, string part)
        {
            File.Delete(_tmp.At("suite.mp3"));
            _tmp.Write("suite.mp3.part", part);
            var progress = new Steps();
            await a.DownloadFileAsync("/api/essai", _tmp.At("suite.mp3"), progress);
            return File.ReadAllText(_tmp.At("suite.mp3")) + " " + string.Join('/', progress.Values.Select(v => v.ToString("0.###", System.Globalization.CultureInfo.InvariantCulture)));
        }
        await Add("telechargement_repris", 37, new() { new Reply(206, "fin", "audio/mpeg") }, a => Resume(a, "debut-"));
        await Add("telechargement_recommence", 37, new() { new Reply(200, "entier", "audio/mpeg") }, a => Resume(a, "debut-"));
        await Add("telechargement_hors_plage", 37, new() { new Reply(416), new Reply(200, "entier", "audio/mpeg") }, a => Resume(a, "debut-"));
        await Add("telechargement_deux_416", 37, new() { new Reply(416), new Reply(416) }, a => Resume(a, "debut-"));
        await Add("telechargement_vide", 37, new() { new Reply(200, "", "audio/mpeg") }, a => Resume(a, ""));
        await Add("telechargement_compresse", 37, new() { new Reply(206, "fin", "audio/mpeg") }, a => Resume(a, "debut-"), policy: true);
        await Add("octets", 37, new() { new Reply(200, "abc", "Audio/MPEG; x=1") }, async a =>
        {
            var (bytes, type) = await a.GetBytesAsync("/api/essai");
            return bytes.Length + " " + type;
        });
    }

    private sealed class Steps : IProgress<double>
    {
        public List<double> Values { get; } = new();
        public void Report(double value) => Values.Add(value);
    }

    // ------------------------------------------------------------------ liaison de station

    private static async Task Link()
    {
        async Task<object?> On(ApiClient a, Func<HttpStationLink, Task<object?>> call, string code = "TEST")
        {
            await using var link = new HttpStationLink(a, code);
            return await call(link);
        }
        const string beat = """{"stationId":1,"clientId":"poste-1","clientName":"Studio é","holdsAir":true,"lockToken":"11111111-2222-3333-4444-555555555555","contractMajor":1}""";
        const string asrun = """[{"clientKey":"p:1:2","mediaItemId":5,"playlistEntryId":1,"kind":1,"title":"T","artist":"A","startedAtUtc":"2026-12-24T18:00:00.1234567Z","endedAtUtc":"2026-12-24T18:03:00Z","playedMs":180000,"source":"client","holderName":"Studio"}]""";
        const string command = """{"kind":"seek","entryId":4,"hourUtc":"2026-12-24T18:00:00Z"}""";
        const string incident = """{"atUtc":"2026-12-24T18:00:00Z","kind":"poste","message":"panne","source":"client"}""";
        await Add("etat", "{}", a => On(a, l => Box(l.GetStateAsync())));
        await Add("etat_code_exotique", "{}", a => On(a, l => Box(l.GetStateAsync()), "Radio é/1?#%20 {x}"));
        await Add("battement", "{}", a => On(a, l => Box(l.HeartbeatAsync(Arg<HeartbeatRequest>(beat)))), beat);
        await Add("antenne_demandee", "{}", a => On(a, l => Box(l.RequestControlAsync("poste-1", "Studio é", true))));
        await Add("antenne_rendue", "true", a => On(a, l => Box(l.ReleaseControlAsync("poste-1", Guid.Parse("11111111-2222-3333-4444-555555555555")))));
        await Add("diffusion_poussee", "1", a => On(a, l => Box(l.PushAsRunAsync(Arg<List<AsRunDto>>(asrun)))), asrun);
        await Add("commande", "{}", a => On(a, l => Box(l.CommandAsync(Arg<AirCommandDto>(command)))), command);
        await Add("incident", "", a => On(a, l => Done(l.ReportIncidentAsync(Arg<IncidentDto>(incident)))), incident);
        await Add("sante_station", "{}", a => On(a, l => Box(l.HealthAsync())));
        await Add("encodeurs", "[]", a => On(a, l => Box(l.EncoderStatusAsync())));
        await Add("traitement_station", "{}", a => On(a, l => Box(l.StereoToolStatusAsync())));
        await Add("synchronisation", "{}", a => On(a, l => Box(l.GetSyncAsync())));
        await Add("antenne_absente", 37, new() { Error(404, """{"error":"antenne absente","detail":"TEST : arrêtée — station désactivée","code":"station_not_hosted"}""") }, a => On(a, async l =>
        {
            try { await l.GetStateAsync(); return "non"; }
            catch (ApiException ex) { return $"{ex.IsStationNotHosted} {ex.NotHostedReason}"; }
        }));
        await Add("socket", 37, new() { Error(404) }, a => On(a, async l =>
        {
            using var socket = l.CreateSocket();
            try { await socket.ConnectAsync(a.WebSocketUri("TEST"), CancellationToken.None); return "ouvert"; }
            catch (WebSocketException) { return "refus " + (int)socket.HttpStatusCode; }
        }));
    }
}
