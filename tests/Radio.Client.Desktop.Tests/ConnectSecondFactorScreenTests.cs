using System.Net;
using System.Net.Http;
using System.Text;
using System.Text.Json;
using Avalonia;
using Avalonia.Controls;
using Avalonia.Headless;
using Avalonia.Headless.XUnit;
using Avalonia.Input;
using Avalonia.VisualTree;
using FluentAssertions;
using Radio.Client.Core;
using Radio.Client.Core.Api;
using Radio.Client.Desktop.Controls;
using Radio.Client.Presentation.ViewModels;
using Radio.Contracts;
using Xunit;

namespace Radio.Client.Desktop.Tests;

/// <summary>
/// Le second facteur a l'ecran du poste (contrat 1.20, ADR-0056 du serveur), rendu headless : instructions pas a pas de la premiere connexion avec le QR code dessine et la cle, codes de secours,
/// saisie du code aux connexions suivantes, erreur sous le champ. Sans fenetre reelle ni profil de l'utilisateur. Captures 1280 et 1600 dans RADIO_SHOTS_DIR_TOTP.
/// </summary>
public sealed class ConnectSecondFactorScreenTests
{
    public static readonly string ShotsDir = Environment.GetEnvironmentVariable("RADIO_SHOTS_DIR_TOTP") ?? Path.Combine(Path.GetTempPath(), "radio-shots", "double-authentification");

    private const string SecretKey = "JBSWY3DPEHPK3PXPJBSWY3DPEHPK3PXP";
    private static readonly string[] Codes = { "7KQ2-M9XA-4TPF-H3ZC", "A1B2-C3D4-E5F6-G7H8", "J9K8-M7N6-P5Q4-R3S2", "T1V2-W3X4-Y5Z6-0A1B", "C2D3-E4F5-G6H7-J8K9", "M0N1-P2Q3-R4S5-T6V7", "W8X9-Y0Z1-A2B3-C4D5", "E6F7-G8H9-J0K1-M2N3", "P4Q5-R6S7-T8V9-W0X1", "Y2Z3-A4B5-C6D7-E8F9" };

    /// <summary>Matrice d'un vrai QR code version 6 (41 modules) n'est pas necessaire ici : un damier avec les trois reperes suffit a verifier le dessin.</summary>
    private static string[] Matrix()
    {
        const int n = 41;
        var rows = new char[n][];
        for (int y = 0; y < n; y++)
        {
            rows[y] = new char[n];
            for (int x = 0; x < n; x++) rows[y][x] = (x * 7 + y * 13 + x * y) % 3 == 0 ? '1' : '0';
        }
        void Finder(int ox, int oy)
        {
            for (int y = -1; y <= 7; y++)
                for (int x = -1; x <= 7; x++)
                {
                    if (oy + y < 0 || oy + y >= n || ox + x < 0 || ox + x >= n) continue;
                    bool ring = x is 0 or 6 || y is 0 or 6;
                    bool core = x is >= 2 and <= 4 && y is >= 2 and <= 4;
                    bool inside = x is >= 0 and <= 6 && y is >= 0 and <= 6;
                    rows[oy + y][ox + x] = inside && (ring || core) ? '1' : '0';
                }
        }
        Finder(0, 0);
        Finder(n - 7, 0);
        Finder(0, n - 7);
        return rows.Select(r => new string(r)).ToArray();
    }

    private sealed class Server : HttpMessageHandler
    {
        public string Next = ApiErrorCodes.TotpEnrollmentRequired;

        protected override async Task<HttpResponseMessage> SendAsync(HttpRequestMessage request, CancellationToken ct)
        {
            string path = request.RequestUri!.AbsolutePath;
            string body = request.Content is null ? "" : await request.Content.ReadAsStringAsync(ct);
            var user = new UserDto(1, "julie", "Julie Martin", UserRole.Host, true, Array.Empty<string>(), null);
            var stations = new[] { new StationSummaryDto(1, "RADIO", "Ma radio", "Europe/Paris", true, 1200, true, StationHostingStates.OnAir) };
            LoginResponse Session() => new("jeton", DateTime.UtcNow.AddHours(12), user, stations, ContractVersion.Full, "0.1.0-test");
            switch (path)
            {
                case "/api/version": return Json(HttpStatusCode.OK, new ServerInfoDto("0.1.0-test", ContractVersion.Full, DateTime.UtcNow, new[] { "RADIO" }));
                case "/api/auth/login": return Json(HttpStatusCode.Forbidden, new ApiErrorDto("code requis", null, ContractVersion.Full, Next, "jeton-court"));
                case "/api/auth/totp/enroll":
                    return Json(HttpStatusCode.OK, new TotpEnrollmentDto(TotpGuide.Issuer, "julie", SecretKey, "otpauth://totp/x", Matrix(), 6, 30));
                case "/api/auth/totp/enroll/confirm":
                    return JsonSerializer.Deserialize<TotpEnrollConfirmRequest>(body, ApiClient.Json)!.Code == "123456"
                        ? Json(HttpStatusCode.OK, new TotpEnrollConfirmResponse(Session(), Codes))
                        : Json(HttpStatusCode.Unauthorized, new ApiErrorDto("code refusé", null, null, ApiErrorCodes.TotpInvalid));
                case "/api/auth/totp/verify":
                    return JsonSerializer.Deserialize<TotpVerifyRequest>(body, ApiClient.Json)!.Code == "123456"
                        ? Json(HttpStatusCode.OK, Session())
                        : Json(HttpStatusCode.Unauthorized, new ApiErrorDto("code refusé", null, null, ApiErrorCodes.TotpInvalid));
                default: return Json(HttpStatusCode.NotFound, new ApiErrorDto("inconnu"));
            }
        }

        private static HttpResponseMessage Json(HttpStatusCode code, object body) => new(code) { Content = new StringContent(JsonSerializer.Serialize(body, body.GetType(), ApiClient.Json), Encoding.UTF8, "application/json") };
    }

    private static (ConnectViewModel Vm, Server Server) Open(DemoPost post, string next)
    {
        var server = new Server { Next = next };
        post.Config.ServerUrl = "https://serveur.exemple:8443";
        var connect = new ConnectViewModel(post.Config, u => new ApiClient(u, handler: server)) { Username = "julie", Password = "secret" };
        post.Root.Page = connect;
        post.Tick(5);
        return (connect, server);
    }

    private static IEnumerable<T> Shown<T>(Visual root) where T : Control
        => root.GetVisualDescendants().OfType<T>().Where(c => c.IsEffectivelyVisible && c.Bounds.Width > 0 && c.Bounds.Height > 0);

    private static List<string> Texts(Visual root) => Shown<TextBlock>(root).Select(t => t.Text ?? "").ToList();

    /// <summary>Les captures reelles restent dans la fenetre : ni texte ni bouton coupe a droite de la colonne du formulaire.</summary>
    private static void NothingOverflows(DemoPost post)
    {
        var view = post.Window.GetVisualDescendants().OfType<Radio.Client.Desktop.Views.Connect.ConnectView>().Single();
        foreach (var t in Shown<TextBlock>(view).Where(t => t.TextWrapping == Avalonia.Media.TextWrapping.Wrap))
            t.TextLayout.WidthIncludingTrailingWhitespace.Should().BeLessThanOrEqualTo(t.Bounds.Width + 1, $"« {t.Text} »");
    }

    [AvaloniaTheory]
    [InlineData(1280, 800)]
    [InlineData(1600, 900)]
    public async Task First_connection_walks_through_the_instructions_the_qr_code_and_the_recovery_codes(int width, int height)
    {
        await using var post = new DemoPost(width, height);
        var (vm, _) = Open(post, ApiErrorCodes.TotpEnrollmentRequired);
        post.Wait(vm.LoginCommand.ExecuteAsync(null));
        post.Tick(5);

        vm.Step.Should().Be(ConnectStep.Enroll);
        var texts = Texts(post.Window);
        foreach (string text in new[] { TotpGuide.EnrollTitle, TotpGuide.Step1Title, TotpGuide.Step1Text, TotpGuide.Step2Title, TotpGuide.Step2Text, TotpGuide.Step2ManualLabel, TotpGuide.Step3Title, TotpGuide.Step3Text })
            texts.Should().Contain(text);
        texts.Should().NotContain(t => t.Contains("TOTP", StringComparison.Ordinal), "pas de jargon a l'ecran");
        texts.Should().NotContain(t => t.Contains(ContractVersion.Full, StringComparison.Ordinal), "regle T1");
        post.Find<Button>("DemoButton")!.IsEffectivelyVisible.Should().BeFalse("une seule chose a faire");
        post.Find<Button>("LoginButton")!.IsEffectivelyVisible.Should().BeFalse();

        var qr = post.Find<QrCodeView>("EnrollQr")!;
        qr.IsEffectivelyVisible.Should().BeTrue();
        qr.Rows.Should().HaveCount(41);
        qr.Bounds.Width.Should().Be(208);
        post.Find<SelectableTextBlock>("EnrollKey")!.Text.Should().Be("JBSW Y3DP EHPK 3PXP JBSW Y3DP EHPK 3PXP");
        NothingOverflows(post);
        post.Shot($"enrolement-haut-{width}x{height}", ShotsDir);

        // Le bas de l'ecran : le champ du code, puis un code refuse, ecrit sous le champ.
        post.Find<ScrollViewer>("FormScroll")!.Offset = new Vector(0, 100_000);
        post.Tick(3);
        post.Find<Button>("SubmitCodeButton")!.IsEffectivelyVisible.Should().BeTrue();
        vm.SubmitCodeCommand.CanExecute(null).Should().BeFalse("pas de code saisi");
        vm.TotpCode = "000000";
        post.Wait(vm.SubmitCodeCommand.ExecuteAsync(null));
        post.Tick(3);
        var error = post.Find<TextBlock>("CodeError")!;
        error.IsEffectivelyVisible.Should().BeTrue();
        error.Text.Should().Be(TotpGuide.EnrollInvalid);
        post.Find<ScrollViewer>("FormScroll")!.Offset = new Vector(0, 100_000);
        post.Tick(3);
        post.Shot($"enrolement-bas-erreur-{width}x{height}", ShotsDir);

        // Bon code : les codes de secours, la session n'est pas encore ouverte a l'ecran.
        vm.TotpCode = "123456";
        post.Wait(vm.SubmitCodeCommand.ExecuteAsync(null));
        post.Tick(5);
        vm.Step.Should().Be(ConnectStep.RecoveryCodes);
        post.Find<QrCodeView>("EnrollQr")!.IsEffectivelyVisible.Should().BeFalse();
        var recovery = post.Find<SelectableTextBlock>("RecoveryCodes")!;
        recovery.IsEffectivelyVisible.Should().BeTrue();
        recovery.Text.Should().Contain(Codes[0]).And.Contain(Codes[9]);
        var after = Texts(post.Window);
        after.Should().Contain(TotpGuide.RecoveryTitle).And.Contain(TotpGuide.RecoveryOnce).And.Contain(TotpGuide.RecoveryKeep);
        post.Find<Button>("RecoveryContinue")!.Content.Should().Be(TotpGuide.RecoveryContinue);
        NothingOverflows(post);
        post.Shot($"codes-de-secours-{width}x{height}", ShotsDir);

        // On entre : le choix de l'antenne, comme toute connexion.
        vm.FinishRecoveryCodesCommand.Execute(null);
        post.Tick(5);
        vm.IsAuthenticated.Should().BeTrue();
        post.Find<ListBox>("StationList")!.IsEffectivelyVisible.Should().BeTrue();
        post.Find<SelectableTextBlock>("RecoveryCodes")!.IsEffectivelyVisible.Should().BeFalse();
    }

    [AvaloniaTheory]
    [InlineData(1280, 800)]
    [InlineData(1600, 900)]
    public async Task Later_connections_ask_the_code_with_the_focus_in_the_field_and_enter_validates(int width, int height)
    {
        await using var post = new DemoPost(width, height);
        var (vm, _) = Open(post, ApiErrorCodes.TotpRequired);
        post.Wait(vm.LoginCommand.ExecuteAsync(null));
        post.Tick(5);

        vm.Step.Should().Be(ConnectStep.Code);
        var texts = Texts(post.Window);
        texts.Should().Contain(TotpGuide.CodeTitle).And.Contain(TotpGuide.CodeIntro).And.Contain(TotpGuide.CodeRecoveryHint).And.Contain(vm.SecondFactorAccount);
        post.Find<QrCodeView>("EnrollQr")!.IsEffectivelyVisible.Should().BeFalse();
        post.Find<TextBox>("PasswordBox")!.IsEffectivelyVisible.Should().BeFalse();
        post.Find<Button>("DemoButton")!.IsEffectivelyVisible.Should().BeFalse();
        var box = post.Find<TextBox>("CodeBox")!;
        box.IsFocused.Should().BeTrue("le curseur attend le code");
        NothingOverflows(post);
        post.Shot($"code-{width}x{height}", ShotsDir);

        // Mauvais code, au clavier : erreur sous le champ, champ vide.
        post.Window.KeyTextInput("000000");
        post.Tick(2);
        vm.TotpCode.Should().Be("000000");
        post.Window.KeyPress(Key.Enter, RawInputModifiers.None, PhysicalKey.Enter, null);
        post.Tick(30);
        vm.Status.Should().Be(TotpGuide.CodeInvalid);
        vm.TotpCode.Should().BeEmpty();
        post.Find<TextBlock>("CodeError")!.IsEffectivelyVisible.Should().BeTrue();
        NothingOverflows(post);
        post.Shot($"code-refuse-{width}x{height}", ShotsDir);

        // Bon code, au clavier : on entre.
        vm.TotpCode = "123456";
        post.Tick(2);
        box.Focus();
        post.Window.KeyPress(Key.Enter, RawInputModifiers.None, PhysicalKey.Enter, null);
        post.Tick(30);
        vm.IsAuthenticated.Should().BeTrue(vm.Status);
        post.Find<ListBox>("StationList")!.IsEffectivelyVisible.Should().BeTrue();
    }

    [AvaloniaFact]
    public async Task Back_returns_to_the_password_screen()
    {
        await using var post = new DemoPost(1280, 800);
        var (vm, _) = Open(post, ApiErrorCodes.TotpRequired);
        post.Wait(vm.LoginCommand.ExecuteAsync(null));
        post.Tick(3);
        post.Find<Button>("CancelCodeButton")!.Command!.Execute(null);
        post.Tick(3);
        post.Find<TextBox>("PasswordBox")!.IsEffectivelyVisible.Should().BeTrue();
        post.Find<Button>("DemoButton")!.IsEffectivelyVisible.Should().BeTrue();
        post.Find<TextBox>("CodeBox")!.IsEffectivelyVisible.Should().BeFalse();
        vm.Heading.Should().Be("Radio Playout");
    }

    [AvaloniaFact]
    public async Task The_qr_code_is_drawn_black_on_white_with_its_quiet_zone_on_any_theme()
    {
        await using var post = new DemoPost(1280, 800);
        var (vm, _) = Open(post, ApiErrorCodes.TotpEnrollmentRequired);
        post.Wait(vm.LoginCommand.ExecuteAsync(null));
        post.Tick(5);
        var qr = post.Find<QrCodeView>("EnrollQr")!;
        var origin = qr.TranslatePoint(new Point(0, 0), post.Window)!.Value;
        post.Tick(2);
        using var frame = post.Window.CaptureRenderedFrame()!;
        // 41 modules + 2 x 4 de marge = 49 ; 208 / 49 => 4 pixels par module, cale en haut a gauche.
        const int module = 4, offset = 0;
        using var buffer = frame.Lock();
        var pixels = new byte[buffer.RowBytes * buffer.Size.Height];
        System.Runtime.InteropServices.Marshal.Copy(buffer.Address, pixels, 0, pixels.Length);
        int rowBytes = buffer.RowBytes;
        (byte B, byte G, byte R) At(int x, int y)
        {
            int i = y * rowBytes + x * 4;
            return (pixels[i], pixels[i + 1], pixels[i + 2]);
        }
        int left = (int)origin.X + offset, top = (int)origin.Y + offset;
        At(left + 2 * module, top + 2 * module).Should().Be(((byte)255, (byte)255, (byte)255), "zone de silence blanche");
        At(left + 4 * module + 1, top + 4 * module + 1).Should().Be(((byte)0, (byte)0, (byte)0), "coin du repere en haut a gauche");
        At(left + 5 * module + 1, top + 5 * module + 1).Should().Be(((byte)255, (byte)255, (byte)255), "interieur blanc du repere");
        At(left + 7 * module + 1, top + 7 * module + 1).Should().Be(((byte)0, (byte)0, (byte)0), "centre noir du repere");
    }

    [Fact]
    public void The_generated_json_context_alone_handles_the_second_factor_messages()
    {
        var context = typeof(ApiClient).Assembly.GetType("Radio.Client.Core.ClientApiJson")!.GetProperty("Default")!.GetValue(null);
        var options = new JsonSerializerOptions(JsonSerializerDefaults.Web) { TypeInfoResolver = (System.Text.Json.Serialization.Metadata.IJsonTypeInfoResolver)context! };

        // Requetes du poste : sans reflexion de repli (Native AOT).
        JsonSerializer.Serialize(new TotpVerifyRequest("c", "123456", "poste"), options).Should().Be("{\"challenge\":\"c\",\"code\":\"123456\",\"clientName\":\"poste\"}");
        JsonSerializer.Serialize(new TotpEnrollRequest("c"), options).Should().Be("{\"challenge\":\"c\"}");
        JsonSerializer.Serialize(new TotpEnrollConfirmRequest("c", "1", "p"), options).Should().Be("{\"challenge\":\"c\",\"code\":\"1\",\"clientName\":\"p\"}");

        // Reponses du serveur, telles qu'il les ecrit (camelCase).
        var enrollment = JsonSerializer.Deserialize<TotpEnrollmentDto>("{\"issuer\":\"Radio Playout\",\"account\":\"julie\",\"secret\":\"ABC\",\"otpAuthUri\":\"otpauth://x\",\"qrRows\":[\"10\",\"01\"],\"digits\":6,\"periodSeconds\":30}", options)!;
        enrollment.QrRows.Should().Equal("10", "01");
        enrollment.PeriodSeconds.Should().Be(30);
        var error = JsonSerializer.Deserialize<ApiErrorDto>("{\"error\":\"code requis\",\"detail\":null,\"serverContract\":\"1.20\",\"code\":\"totp_required\",\"challenge\":\"c\"}", options)!;
        error.Challenge.Should().Be("c");
        const string login = "{\"token\":\"t\",\"expiresUtc\":\"2026-11-06T12:00:00Z\",\"user\":{\"id\":1,\"username\":\"julie\",\"displayName\":\"Julie\",\"role\":1,\"isEnabled\":true,\"allowedStations\":[],\"lastLoginUtc\":null},\"stations\":[],\"serverContract\":\"1.20\",\"serverVersion\":\"x\",\"recoveryCodesLeft\":9}";
        JsonSerializer.Deserialize<LoginResponse>(login, options)!.RecoveryCodesLeft.Should().Be(9);
        var confirm = JsonSerializer.Deserialize<TotpEnrollConfirmResponse>("{\"login\":" + login + ",\"recoveryCodes\":[\"A\",\"B\"]}", options)!;
        confirm.RecoveryCodes.Should().Equal("A", "B");
        confirm.Login.Token.Should().Be("t");
    }
}
