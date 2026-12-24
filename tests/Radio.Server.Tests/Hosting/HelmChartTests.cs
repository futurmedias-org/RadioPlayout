using System.Diagnostics;
using FluentAssertions;
using Xunit;

namespace Radio.Server.Tests.Hosting;

/// <summary>
/// Rendu du chart Helm (helm template, ignore sans helm) dans les deux modes d'hebergement (ADR-0049) : « single » inchange (run CODE, aucune
/// variable de stations), « all » (run --all, RADIO_STATIONS, RADIO_MAX_STATIONS) ; variables de l'Icecast maison remplies par le chart (mot de
/// passe par le Secret) ; ingress du flux limite aux points de montage ; fileserve desactive ; validations.
/// </summary>
public sealed class HelmChartTests
{
    internal static readonly string? Chart = FindChart();

    private static string? FindChart()
    {
        var dir = new DirectoryInfo(AppContext.BaseDirectory);
        for (int i = 0; i < 10 && dir is not null; i++, dir = dir.Parent)
        {
            string candidate = Path.Combine(dir.FullName, "deploy", "helm", "radio-server");
            if (File.Exists(Path.Combine(candidate, "Chart.yaml"))) return candidate;
        }
        return null;
    }

    internal static (int Code, string Output) Helm(params string[] args)
    {
        var psi = new ProcessStartInfo("helm") { RedirectStandardOutput = true, RedirectStandardError = true, UseShellExecute = false, StandardOutputEncoding = System.Text.Encoding.UTF8, StandardErrorEncoding = System.Text.Encoding.UTF8 };
        foreach (var a in args) psi.ArgumentList.Add(a);
        try
        {
            using var p = Process.Start(psi)!;
            var stdout = p.StandardOutput.ReadToEndAsync();
            var stderr = p.StandardError.ReadToEndAsync();
            p.WaitForExit(60_000);
            return (p.ExitCode, (stdout.Result + stderr.Result).Replace("\r\n", "\n"));
        }
        catch (System.ComponentModel.Win32Exception) { return (-1, "helm introuvable"); }
    }

    internal static bool HelmAvailable => Chart is not null && Helm("version", "--short").Code == 0;

    internal static string Render(params string[] sets)
    {
        var args = new List<string> { "template", "radio-server", Chart!, "-n", "radio" };
        foreach (var s in sets) { args.Add("--set"); args.Add(s); }
        var (code, output) = Helm(args.ToArray());
        code.Should().Be(0, output);
        return output;
    }

    /// <summary>Document du rendu dont l'en-tete « # Source: radio-server/templates/&lt;fichier&gt; » correspond.</summary>
    internal static string Doc(string rendered, string template)
        => string.Join("\n---\n", rendered.Split("\n---\n").Where(d => d.Contains("# Source: radio-server/templates/" + template, StringComparison.Ordinal)));

    [SkippableFact]
    public void Single_mode_renders_like_before()
    {
        Skip.IfNot(HelmAvailable, "helm introuvable");
        var output = Render();
        var deployment = Doc(output, "deployment.yaml");
        deployment.Should().Contain("- run\n            - \"RADIO\"").And.NotContain("--all");
        var config = Doc(output, "configmap.yaml");
        config.Should().Contain("RADIO_STATION: \"RADIO\"").And.NotContain("RADIO_STATIONS").And.NotContain("RADIO_MAX_STATIONS").And.NotContain("RADIO_ICECAST");
        output.Should().NotContain("ingress-stream.yaml");
    }

    [SkippableFact]
    public void The_phone_code_has_its_own_value_on_by_default()
    {
        Skip.IfNot(HelmAvailable, "helm introuvable");
        Doc(Render(), "configmap.yaml").Should().Contain("RADIO_TOTP: \"on\"");
        Doc(Render("api.totp.enabled=false"), "configmap.yaml").Should().Contain("RADIO_TOTP: \"off\"");
    }

    [SkippableFact]
    public void All_mode_hosts_every_active_station_and_fills_the_house_icecast_variables()
    {
        Skip.IfNot(HelmAvailable, "helm introuvable");
        var output = Render("station.mode=all", "stations.max=4", "icecast.enabled=true", "icecast.ingress.enabled=true", "icecast.ingress.host=flux.example.org");
        var deployment = Doc(output, "deployment.yaml");
        deployment.Should().Contain("- run\n            # Toutes les stations actives").And.Contain("- --all");
        deployment.Should().Contain("name: RADIO_ICECAST_SOURCE_PASSWORD").And.Contain("key: source-password");
        // La station de station.code reste creee au premier demarrage (bootstrap) : c'est la premiere station de la base.
        deployment.Should().Contain("station add \"$RADIO_STATION\"");
        var config = Doc(output, "configmap.yaml");
        config.Should().Contain("RADIO_STATIONS: \"*\"").And.Contain("RADIO_MAX_STATIONS: \"4\"");
        config.Should().Contain("RADIO_ICECAST_HOST: \"radio-server-icecast\"").And.Contain("RADIO_ICECAST_PORT: \"8000\"").And.Contain("RADIO_ICECAST_PUBLIC_URL: \"https://flux.example.org\"");
        config.Should().NotContain("SOURCE_PASSWORD", "le mot de passe vient du Secret, jamais de la ConfigMap");
        var icecast = Doc(output, "icecast.yaml");
        icecast.Should().Contain("<fileserve>0</fileserve>").And.Contain("<sources>5</sources>", "une source par station : stations.max + 1");
        var stream = Doc(output, "ingress-stream.yaml");
        stream.Should().Contain("name: radio-server-stream").And.Contain("host: \"flux.example.org\"").And.Contain("nginx.ingress.kubernetes.io/use-regex: \"true\"");
        stream.Should().Contain("path: \"/[a-z0-9][a-z0-9_-]*$\"").And.Contain("name: radio-server-icecast").And.Contain("proxy-buffering: \"off\"");
        stream.Should().NotContain("/admin").And.NotContain("xsl");

        var list = Doc(Render("station.mode=all", "stations.codes={RADIO,AUTRE}"), "configmap.yaml");
        list.Should().Contain("RADIO_STATIONS: \"RADIO,AUTRE\"");

        var inc = Doc(Render("station.mode=all", "icecast.enabled=true", "icecast.ingress.enabled=true", "icecast.ingress.host=flux.example.org", "icecast.ingress.controller=nginx-inc"), "ingress-stream.yaml");
        inc.Should().Contain("nginx.org/path-regex: case_sensitive").And.Contain("path: \"/[a-z0-9][a-z0-9_-]*$\"").And.Contain("nginx.org/proxy-buffering: \"False\"");
    }

    [SkippableFact]
    public void The_stream_ingress_can_take_over_an_existing_object_with_exact_mounts()
    {
        Skip.IfNot(HelmAvailable, "helm introuvable");
        var output = Render("station.code=RADIO", "icecast.enabled=true", "icecast.publicUrl=https://flux.example.org", "icecast.ingress.enabled=true", "icecast.ingress.name=radio-stream",
            "icecast.ingress.host=flux.example.org", "icecast.ingress.controller=other", "icecast.ingress.tls.secretName=radio-stream-tls");
        var stream = Doc(output, "ingress-stream.yaml");
        stream.Should().Contain("name: radio-stream\n").And.Contain("path: \"/radio\"\n            pathType: Exact").And.Contain("secretName: radio-stream-tls");
        stream.Should().NotContain("use-regex").And.NotContain("path-regex");
        Doc(output, "configmap.yaml").Should().Contain("RADIO_ICECAST_PUBLIC_URL: \"https://flux.example.org\"");
        // Publier ou retirer l'ingress du flux ne relance pas Icecast (ni le serveur : adresse publique fixee).
        string Checksum(string rendered, string template, string marker) => Doc(rendered, template).Split('\n').First(l => l.Contains(marker)).Trim();
        var without = Render("station.code=RADIO", "icecast.enabled=true", "icecast.publicUrl=https://flux.example.org");
        Checksum(output, "icecast.yaml", "checksum/config").Should().Be(Checksum(without, "icecast.yaml", "checksum/config"));
        Checksum(output, "deployment.yaml", "checksum/config").Should().Be(Checksum(without, "deployment.yaml", "checksum/config"));
    }

    /// <summary>Etiquettes du gabarit de pod d'un document rendu (bloc « template: metadata: labels: »).</summary>
    private static string PodLabels(string doc, string kind)
    {
        var part = doc.Split("\n---\n").First(d => d.Contains("kind: " + kind + "\n", StringComparison.Ordinal));
        int template = part.IndexOf("\n  template:\n", StringComparison.Ordinal);
        template.Should().BeGreaterThan(0);
        int labels = part.IndexOf("labels:\n", template, StringComparison.Ordinal);
        int end = part.IndexOf("\n      annotations:", labels, StringComparison.Ordinal);
        int spec = part.IndexOf("\n    spec:", labels, StringComparison.Ordinal);
        return part[labels..(end > 0 && end < spec ? end : spec)];
    }

    [SkippableFact]
    public void Icecast_and_mariadb_pods_do_not_depend_on_the_server_tag_nor_on_the_chart_version()
    {
        Skip.IfNot(HelmAvailable, "helm introuvable");
        // Un changement de tag relancerait Icecast (et les auditeurs avec) : le repli Icecast ne servirait a rien (ADR-0051).
        var v1 = Render("icecast.enabled=true", "image.tag=v1");
        var v2 = Render("icecast.enabled=true", "image.tag=v2");
        foreach (var (template, kind) in new[] { ("icecast.yaml", "Deployment"), ("mariadb.yaml", "StatefulSet") })
        {
            var labels = PodLabels(Doc(v1, template), kind);
            labels.Should().NotContain("app.kubernetes.io/version").And.NotContain("helm.sh/chart").And.Contain("app.kubernetes.io/component:");
            PodLabels(Doc(v2, template), kind).Should().Be(labels);
            // Les selecteurs et les etiquettes de l'objet lui-meme ne bougent pas.
            Doc(v1, template).Split("\n---\n").First(d => d.Contains("kind: " + kind + "\n", StringComparison.Ordinal))
                .Should().Contain("app.kubernetes.io/version: \"v1\"", "l'objet garde son etiquette de version");
        }
        // Le serveur, lui, porte toujours son tag dans son pod.
        PodLabels(Doc(v1, "deployment.yaml"), "Deployment").Should().Contain("app.kubernetes.io/version: \"v1\"");
    }

    // ------------------------------------------------------------------ flux de secours (ADR-0051)

    private static readonly string[] SecoursOn = { "icecast.enabled=true", "secours.enabled=true", "secours.image.tag=v1" };

    [SkippableFact]
    public void Secours_is_absent_by_default_and_changes_nothing_when_disabled()
    {
        Skip.IfNot(HelmAvailable, "helm introuvable");
        var output = Render("icecast.enabled=true");
        output.Should().NotContain("templates/secours.yaml").And.NotContain("secours").And.NotContain("fallback-mount");
        Doc(output, "icecast.yaml").Should().Contain("<sources>4</sources>");
    }

    [SkippableFact]
    public void Secours_declares_the_fallback_of_each_mount_and_enough_sources()
    {
        Skip.IfNot(HelmAvailable, "helm introuvable");
        var icecast = Doc(Render(SecoursOn), "icecast.yaml");
        icecast.Should().Contain("<mount-name>/radio</mount-name>\n            <fallback-mount>/radio-secours</fallback-mount>\n            <fallback-override>1</fallback-override>");
        icecast.Should().Contain("<mount-name>/radio-secours</mount-name>\n            <hidden>1</hidden>");
        icecast.Should().Contain("<sources>4</sources>", "deux sources + 1 pour une station, deja dans le minimum");

        var two = Doc(Render(SecoursOn.Concat(new[] { "station.mode=all", "stations.max=3", "secours.stations={RADIO,AUTRE}" }).ToArray()), "icecast.yaml");
        two.Should().Contain("<fallback-mount>/radio-secours</fallback-mount>").And.Contain("<fallback-mount>/autre-secours</fallback-mount>");
        two.Should().Contain("<sources>7</sources>", "stations.max stations, chacune sa source et son secours, + 1");

        var limit = Doc(Render(SecoursOn.Concat(new[] { "secours.stations={A,B,C}" }).ToArray()), "icecast.yaml");
        limit.Should().Contain("<sources>7</sources>");
        // Le secours active change icecast.xml : Icecast repart, et son empreinte le dit.
        string Checksum(string r) => Doc(r, "icecast.yaml").Split('\n').First(l => l.Contains("checksum/config")).Trim();
        Checksum(Render(SecoursOn)).Should().NotBe(Checksum(Render("icecast.enabled=true")));
    }

    [SkippableFact]
    public void Secours_runs_in_its_own_restricted_pod_with_its_own_tag_and_survives_a_server_upgrade()
    {
        Skip.IfNot(HelmAvailable, "helm introuvable");
        var values = SecoursOn.Concat(new[] { "media.type=existingClaim", "media.existingClaim=radio-media", "secours.gainDb=-3" }).ToArray();
        var v1 = Render(values.Append("image.tag=srv1").ToArray());
        var v2 = Render(values.Append("image.tag=srv2").ToArray());
        var pod = Doc(v1, "secours.yaml");
        pod.Should().Be(Doc(v2, "secours.yaml"), "rien dans le secours ne suit le tag du serveur : c'est ce qui le fait survivre");
        pod.Should().Contain("image: ghcr.io/futurmedias-org/radio-server:v1").And.NotContain("srv1");
        pod.Should().Contain("- secours\n").And.Contain("name: RADIO_SECOURS_STATIONS\n              value: \"RADIO\"").And.Contain("name: RADIO_SECOURS_GAIN_DB\n              value: \"-3\"");
        pod.Should().Contain("name: RADIO_DB\n").And.Contain("name: RADIO_ICECAST_HOST\n              value: \"radio-server-icecast\"");
        pod.Should().NotContain("checksum/config").And.NotContain("helm.sh/chart").And.NotContain("configMapRef").And.NotContain("RADIO_ADMIN_PASSWORD").And.NotContain("stereo").And.NotContain("Stereo Tool");
        pod.Should().NotContain("initContainers", "le secours ne migre pas : il n'ecrit jamais");
        // Pod Security « restricted ».
        pod.Should().Contain("runAsNonRoot: true").And.Contain("type: RuntimeDefault").And.Contain("allowPrivilegeEscalation: false").And.Contain("readOnlyRootFilesystem: true").And.Contain("- ALL");
        // Mediatheque et donnees en lecture seule, sur le noeud du serveur.
        pod.Should().Contain("name: media\n              mountPath: /srv/audio\n              readOnly: true").And.Contain("claimName: radio-media\n            readOnly: true");
        pod.Should().Contain("mountPath: /var/lib/radio-server\n              readOnly: true").And.Contain("claimName: radio-server-data\n            readOnly: true");
        pod.Should().Contain("requiredDuringSchedulingIgnoredDuringExecution").And.Contain("app.kubernetes.io/component: server").And.Contain("topologyKey: kubernetes.io/hostname");
        Doc(Render(values.Append("secours.sameNodeAsServer=false").ToArray()), "secours.yaml").Should().NotContain("podAffinity");

    }

    /// <summary>
    /// Le serveur sait quelles stations sont couvertes par sa ConfigMap, pour avertir quand l'une d'elles n'a plus de sortie locale active. Rendu inchange sans secours ; le pod du secours ne depend ni
    /// de cette ConfigMap ni de sa somme de controle : il ne redemarre pas. Activer le secours relance le serveur une fois, il faut bien qu'il l'apprenne.
    /// </summary>
    [SkippableFact]
    public void The_server_learns_the_covered_stations_from_its_config_map_and_the_secours_pod_does_not_move()
    {
        Skip.IfNot(HelmAvailable, "helm introuvable");
        var values = SecoursOn.Concat(new[] { "media.type=existingClaim", "media.existingClaim=radio-media" }).ToArray();
        var withSecours = Render(values);
        Doc(withSecours, "configmap.yaml").Should().Contain("RADIO_SECOURS_STATIONS: \"RADIO\"");
        Doc(Render(values.Concat(new[] { "station.mode=all", "secours.stations={UNE,DEUX}" }).ToArray()), "configmap.yaml").Should().Contain("RADIO_SECOURS_STATIONS: \"UNE,DEUX\"");

        var without = Render("icecast.enabled=true", "media.type=existingClaim", "media.existingClaim=radio-media");
        Doc(without, "configmap.yaml").Should().NotContain("SECOURS");
        Doc(without, "deployment.yaml").Should().NotContain("SECOURS");

        // Seule la somme de controle change dans le pod du serveur.
        static string NoChecksum(string doc) => string.Join('\n', doc.Split('\n').Where(l => !l.Contains("checksum/config")));
        Doc(withSecours, "deployment.yaml").Should().NotBe(Doc(without, "deployment.yaml"));
        NoChecksum(Doc(withSecours, "deployment.yaml")).Should().Be(NoChecksum(Doc(without, "deployment.yaml")));

        var pod = Doc(withSecours, "secours.yaml");
        pod.Should().NotContain("checksum/config").And.NotContain("configMapRef", "son gabarit ne depend pas de la ConfigMap du serveur");
    }

    [SkippableFact]
    public void Secours_reaches_the_database_and_icecast_through_the_network_policies()
    {
        Skip.IfNot(HelmAvailable, "helm introuvable");
        var output = Render(SecoursOn.Concat(new[] { "networkPolicy.egress[0].to[0].ipBlock.cidr=203.0.113.0/24" }).ToArray());
        var policies = Doc(output, "networkpolicy.yaml").Split("\n---\n");
        var mariadb = policies.Single(p => p.Contains("name: radio-server-mariadb\n"));
        mariadb.Should().Contain("app.kubernetes.io/component: server").And.Contain("app.kubernetes.io/component: secours");
        var secours = policies.Single(p => p.Contains("name: radio-server-secours\n"));
        secours.Should().Contain("ingress: []").And.Contain("port: 3306").And.Contain("port: 8000").And.Contain("port: 53").And.Contain("203.0.113.0/24", "un relais vers un Icecast externe passe par les regles de sortie");
        Doc(Render("icecast.enabled=true"), "networkpolicy.yaml").Should().NotContain("secours");
    }

    [SkippableFact]
    public void Secours_mounts_are_not_published_by_the_stream_ingress()
    {
        Skip.IfNot(HelmAvailable, "helm introuvable");
        var withIngress = new[] { "icecast.ingress.enabled=true", "icecast.ingress.host=flux.example.org" };
        Doc(Render(SecoursOn.Concat(withIngress).ToArray()), "ingress-stream.yaml").Should().Contain("path: \"/radio\"").And.NotContain("secours");
        Doc(Render(SecoursOn.Concat(withIngress).Concat(new[] { "station.mode=all", "secours.stations={RADIO}" }).ToArray()), "ingress-stream.yaml")
            .Should().Contain("path: \"/(?!.*-secours$)[a-z0-9][a-z0-9_-]*$\"");
    }

    [SkippableFact]
    public void Secours_is_refused_without_its_tag_without_icecast_or_without_a_list_of_stations()
    {
        Skip.IfNot(HelmAvailable, "helm introuvable");
        Helm("template", "r", Chart!, "--set", "secours.enabled=true", "--set", "icecast.enabled=true").Output.Should().Contain("renseigner secours.image.tag");
        Helm("template", "r", Chart!, "--set", "secours.enabled=true", "--set", "icecast.enabled=true", "--set", "image.tag=v2").Output.Should().Contain("renseigner secours.image.tag", "jamais repris de image.tag");
        Helm("template", "r", Chart!, "--set", "secours.enabled=true", "--set", "icecast.enabled=true", "--set", "secours.image.tag=123").Output.Should().Contain("entre guillemets");
        Helm("template", "r", Chart!, "--set", "secours.enabled=true", "--set", "secours.image.tag=v1").Output.Should().Contain("secours.enabled exige icecast.enabled");
        Helm("template", "r", Chart!, "--set", "secours.enabled=true", "--set", "icecast.enabled=true", "--set", "secours.image.tag=v1", "--set", "station.mode=all").Output.Should().Contain("secours.stations");
        Render(SecoursOn.Concat(new[] { "station.mode=all", "stations.codes={RADIO,AUTRE}" }).ToArray()).Should().Contain("value: \"RADIO,AUTRE\"");
    }

    [SkippableFact]
    public void Invalid_combinations_are_refused_before_rendering()
    {
        Skip.IfNot(HelmAvailable, "helm introuvable");
        // Helm 3 ecrit « station.mode », Helm 4 « /station/mode » : on accepte les deux.
        Helm("template", "r", Chart!, "--set", "station.mode=partout").Output.Should().ContainAny("/station/mode", "station.mode").And.Contain("single");
        Helm("template", "r", Chart!, "--set", "icecast.ingress.enabled=true").Output.Should().Contain("icecast.ingress.enabled exige icecast.enabled");
        Helm("template", "r", Chart!, "--set", "station.mode=all", "--set", "icecast.enabled=true", "--set", "icecast.ingress.enabled=true", "--set", "icecast.ingress.host=f.example.org",
            "--set", "icecast.ingress.controller=other").Output.Should().Contain("icecast.ingress.mounts");
        Helm("template", "r", Chart!, "--set", "ingress.enabled=true", "--set", "ingress.host=radio.example.org", "--set", "icecast.enabled=true", "--set", "icecast.ingress.enabled=true",
            "--set", "icecast.ingress.host=radio.example.org").Output.Should().Contain("doit différer");
    }
}
