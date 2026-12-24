using System.Text.RegularExpressions;
using FluentAssertions;
using Radio.Server.Tests.Api;
using Xunit;
using static Radio.Server.Tests.Hosting.HelmChartTests;

namespace Radio.Server.Tests.Hosting;

/// <summary>
/// Chart (helm template, ignore sans helm), tableau de bord et alertes (ADR-0052) : rien de rendu par defaut, tout ce qui est attendu une fois active ;
/// tableau de bord et regles n'utilisent que des metriques que l'export produit, et aucun nom de station.
/// </summary>
public sealed class MetricsChartTests
{
    private static string RepositoryFile(params string[] parts)
    {
        var dir = new DirectoryInfo(AppContext.BaseDirectory);
        for (int i = 0; i < 10 && dir is not null; i++, dir = dir.Parent)
        {
            string candidate = Path.Combine(new[] { dir.FullName }.Concat(parts).ToArray());
            if (File.Exists(candidate)) return candidate;
        }
        throw new FileNotFoundException(Path.Combine(parts));
    }

    private static string Text(params string[] parts) => File.ReadAllText(RepositoryFile(parts)).Replace("\r\n", "\n");

    private static IEnumerable<string> MetricNames(string text)
        => Regex.Matches(text, @"\b(?:radio|process|dotnet)_[a-z0-9_]+\b").Select(m => m.Value).Distinct();

    [Fact]
    public void The_dashboard_copy_in_the_chart_is_identical()
        => Text("deploy", "helm", "radio-server", "dashboards", "radio-playout.json").Should().Be(Text("deploy", "grafana", "radio-playout.json"));

    [Fact]
    public void The_dashboard_is_valid_generic_and_uses_only_exported_metrics()
    {
        string text = Text("deploy", "grafana", "radio-playout.json");
        using var doc = System.Text.Json.JsonDocument.Parse(text);
        var root = doc.RootElement;
        root.GetProperty("uid").GetString().Should().Be("radio-playout");
        root.TryGetProperty("__inputs", out _).Should().BeFalse("la variable de source de donnees suffit, y compris au sidecar qui ne sait pas remplir __inputs");

        var variables = root.GetProperty("templating").GetProperty("list").EnumerateArray().ToList();
        variables.Select(v => v.GetProperty("name").GetString()).Should().Equal("datasource", "station");
        variables[0].GetProperty("type").GetString().Should().Be("datasource");
        variables[1].GetProperty("query").GetProperty("query").GetString().Should().Be("label_values(radio_station_on_air, station)");

        var panels = root.GetProperty("panels").EnumerateArray().ToList();
        panels.Select(p => p.GetProperty("id").GetInt32()).Should().OnlyHaveUniqueItems();
        var occupied = new HashSet<(int X, int Y)>();
        foreach (var panel in panels)
        {
            var pos = panel.GetProperty("gridPos");
            int x = pos.GetProperty("x").GetInt32(), y = pos.GetProperty("y").GetInt32(), w = pos.GetProperty("w").GetInt32(), h = pos.GetProperty("h").GetInt32();
            (x + w).Should().BeLessOrEqualTo(24);
            for (int i = x; i < x + w; i++)
                for (int j = y; j < y + h; j++)
                    occupied.Add((i, j)).Should().BeTrue($"panneaux superposes en {i},{j} : {panel.GetProperty("title").GetString()}");
            if (panel.GetProperty("type").GetString() == "row") continue;
            panel.GetProperty("datasource").GetProperty("uid").GetString().Should().Be("${datasource}");
            foreach (var t in panel.GetProperty("targets").EnumerateArray())
            {
                string expr = t.GetProperty("expr").GetString()!;
                t.GetProperty("datasource").GetProperty("uid").GetString().Should().Be("${datasource}");
                // Chaque filtre de station passe par la variable : aucun code en dur.
                foreach (Match m in Regex.Matches(expr, "station(=~?|!=|!~)\"([^\"]*)\"")) m.Groups[2].Value.Should().Be("$station", expr);
                expr.Count(c => c == '(').Should().Be(expr.Count(c => c == ')'), expr);
                expr.Count(c => c == '{').Should().Be(expr.Count(c => c == '}'), expr);
            }
        }
        MetricNames(text).Should().BeSubsetOf(MetricsExportTests.AllFamilies);
        MetricNames(text).Should().Contain(new[] { "radio_station_on_air", "radio_station_air_peak_dbfs", "radio_encoder_connected", "radio_incidents_total", "radio_station_scheduled_ahead_seconds", "process_resident_memory_bytes" });
    }

    [SkippableFact]
    public void Disabled_by_default_nothing_is_rendered()
    {
        Skip.IfNot(HelmAvailable, "helm introuvable");
        string output = Render();
        output.Should().NotContainAny("metrics", "RADIO_METRICS_PORT", "prometheus.io", "ServiceMonitor", "PrometheusRule", "grafana_dashboard");
    }

    [SkippableFact]
    public void Enabled_the_port_service_annotations_and_network_rule_appear()
    {
        Skip.IfNot(HelmAvailable, "helm introuvable");
        string output = Render("metrics.enabled=true", "metrics.networkPolicy.from[0].namespaceSelector.matchLabels.team=supervision");
        Doc(output, "configmap.yaml").Should().Contain("RADIO_METRICS_PORT: \"8082\"");
        var deployment = Doc(output, "deployment.yaml");
        deployment.Should().Contain("prometheus.io/scrape: \"true\"").And.Contain("prometheus.io/port: \"8082\"").And.Contain("prometheus.io/path: /metrics");
        deployment.Should().Contain("- name: metrics\n              containerPort: 8082");
        var service = Doc(output, "metrics.yaml");
        service.Should().Contain("name: radio-server-metrics").And.Contain("type: ClusterIP").And.Contain("targetPort: metrics").And.Contain("app.kubernetes.io/component: metrics");
        Doc(output, "service.yaml").Should().NotContain("metrics", "le Service principal peut etre un LoadBalancer");
        var policy = Doc(output, "networkpolicy.yaml");
        policy.Should().Contain("team: supervision").And.Contain("- port: metrics");
        output.Should().NotContainAny("kind: ServiceMonitor", "kind: PrometheusRule", "grafana_dashboard");

        // Sans source declaree : aucune regle (une regle sans « from » ouvrirait le port a tout le monde).
        var closed = Render("metrics.enabled=true");
        Doc(closed, "networkpolicy.yaml").Should().NotContain("port: metrics");
    }

    [SkippableFact]
    public void Service_monitor_rules_and_dashboard_are_rendered_on_request_without_touching_the_pod()
    {
        Skip.IfNot(HelmAvailable, "helm introuvable");
        string baseOnly = Render("metrics.enabled=true");
        string full = Render("metrics.enabled=true", "metrics.networkPolicy.from[0].namespaceSelector.matchLabels.team=supervision",
            "metrics.serviceMonitor.enabled=true", "metrics.serviceMonitor.labels.release=supervision", "metrics.serviceMonitor.interval=15s",
            "metrics.prometheusRule.enabled=true", "metrics.prometheusRule.labels.release=supervision",
            "metrics.grafanaDashboard.enabled=true", "metrics.grafanaDashboard.namespace=supervision");

        var monitor = Doc(full, "metrics.yaml");
        monitor.Should().Contain("kind: ServiceMonitor").And.Contain("release: supervision").And.Contain("interval: 15s").And.Contain("- port: metrics");

        var rule = Doc(full, "metrics-prometheusrule.yaml");
        rule.Should().Contain("kind: PrometheusRule").And.Contain("release: supervision");
        foreach (string alert in new[] { "RadioServerDown", "RadioStationOffAir", "RadioStationSilence", "RadioEncoderDisconnected", "RadioAircheckS3Late", "RadioStationFewHoursAhead" }) rule.Should().Contain("alert: " + alert);
        rule.Should().Contain("absent(radio_server_info{namespace=\"radio\"})");
        rule.Should().Contain("radio_station_on_air{namespace=\"radio\"} == 0 and radio_station_studio_on_air{namespace=\"radio\"} == 0");
        rule.Should().Contain("radio_station_scheduled_ahead_seconds{namespace=\"radio\"} < 86400");
        rule.Should().Contain("\"Station {{ $labels.station }} hors antenne\"", "gabarit de Prometheus, pas de Helm");
        rule.Should().NotContain("RadioSecoursWithoutSource", "pas de flux de secours");
        Doc(Render("metrics.enabled=true", "metrics.prometheusRule.enabled=true", "icecast.enabled=true", "secours.enabled=true", "secours.image.tag=v1"), "metrics-prometheusrule.yaml")
            .Should().Contain("alert: RadioSecoursWithoutSource").And.Contain("radio_station_secours_ready{namespace=\"radio\"} == 0").And.Contain("\"Flux de secours sans source pour {{ $labels.station }}\"");
        MetricNames(rule).Should().BeSubsetOf(MetricsExportTests.AllFamilies.Concat(MetricsExportTests.AircheckS3Families));

        Render("metrics.enabled=true", "metrics.prometheusRule.enabled=true", "metrics.prometheusRule.minHoursAhead=0", "metrics.prometheusRule.selector=job=\"radio\"")
            .Should().NotContain("RadioStationFewHoursAhead").And.Contain("absent(radio_server_info{job=\"radio\"})");

        var dashboard = Doc(full, "metrics-grafana-dashboard.yaml");
        dashboard.Should().Contain("grafana_dashboard: \"1\"").And.Contain("namespace: supervision").And.Contain("radio-playout.json: |-").And.Contain("\"uid\": \"radio-playout\"");
        dashboard.Should().Contain("{{version}}, contrat {{contract}}", "le JSON passe tel quel, sans etre lu comme un gabarit de Helm");

        // Ces reglages ne touchent ni au Deployment ni a sa ConfigMap : le pod ne redemarre pas.
        Doc(full, "deployment.yaml").Should().Be(Doc(baseOnly, "deployment.yaml"));
        Doc(full, "configmap.yaml").Should().Be(Doc(baseOnly, "configmap.yaml"));
    }

    [SkippableFact]
    public void Incomplete_settings_are_refused()
    {
        Skip.IfNot(HelmAvailable, "helm introuvable");
        Helm("template", "r", Chart!, "--set", "metrics.serviceMonitor.enabled=true").Output.Should().Contain("metrics.serviceMonitor.enabled exige metrics.enabled");
        Helm("template", "r", Chart!, "--set", "metrics.prometheusRule.enabled=true").Output.Should().Contain("metrics.prometheusRule.enabled exige metrics.enabled");
        Helm("template", "r", Chart!, "--set", "metrics.grafanaDashboard.enabled=true").Output.Should().Contain("metrics.grafanaDashboard.enabled exige metrics.enabled");
        Helm("template", "r", Chart!, "--set", "metrics.enabled=true", "--set", "metrics.port=8081").Output.Should().Contain("doivent être distincts");
        Helm("template", "r", Chart!, "--set", "metrics.inconnu=true").Output.Should().ContainAny("additional properties", "additionalProperties", "inconnu");
    }
}
