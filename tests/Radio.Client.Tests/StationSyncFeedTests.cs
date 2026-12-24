using System.Net;
using System.Text.Json;
using FluentAssertions;
using Radio.Client.Core.Api;
using Radio.Contracts;
using Xunit;

namespace Radio.Client.Tests;

/// <summary>
/// Flux de synchronisation du poste (contrat 1.14) : les versions recues par le WebSocket sont comparees a celles connues (la premiere sert de
/// reference), les domaines changes sont signales ; WebSocket coupe : lecture periodique de GET S/sync ; reconnexion : les versions completes
/// rattrapent la coupure ; serveur 1.13 (404) : plus de lecture.
/// </summary>
public sealed class StationSyncFeedTests
{
    private sealed class FakeSource : ISyncSource
    {
        public event Action<string, JsonElement>? EventReceived;
        public event Action<bool>? WebSocketChanged;
        public bool IsWebSocketConnected { get; private set; }
        public Dictionary<string, long> Server { get; } = SyncDomains.All.ToDictionary(d => d, _ => 0L);
        public int Gets;
        public bool NotFound;

        public Task<SyncVersionsDto> GetSyncAsync(CancellationToken ct = default)
        {
            Interlocked.Increment(ref Gets);
            if (NotFound) throw new ApiException(HttpStatusCode.NotFound, null, "404");
            lock (Server) return Task.FromResult(new SyncVersionsDto(1, "DEMO", new Dictionary<string, long>(Server), true, DateTime.UtcNow));
        }

        public void Bump(string domain) { lock (Server) Server[domain]++; }

        public void Raw(string type, string json) => EventReceived?.Invoke(type, JsonDocument.Parse(json).RootElement);

        /// <summary>Message « sync » tel que le pousse le serveur (JSON Web, camelCase).</summary>
        public void Push(bool full, params string[] domains)
        {
            Dictionary<string, long> versions;
            lock (Server) versions = full ? new Dictionary<string, long>(Server) : domains.ToDictionary(d => d, d => Server[d]);
            var json = JsonSerializer.SerializeToElement(new SyncVersionsDto(1, "DEMO", versions, full, DateTime.UtcNow), ApiClient.Json);
            EventReceived?.Invoke("sync", json);
        }

        public void SetConnected(bool connected)
        {
            IsWebSocketConnected = connected;
            WebSocketChanged?.Invoke(connected);
            if (connected) Push(full: true); // le serveur envoie les versions completes a l'ouverture
        }
    }

    private static async Task<bool> UntilAsync(Func<bool> done, int ms = 3000)
    {
        var until = DateTime.UtcNow.AddMilliseconds(ms);
        while (DateTime.UtcNow < until) { if (done()) return true; await Task.Delay(10); }
        return done();
    }

    private static (StationSyncFeed Feed, List<string[]> Changes) Feed(FakeSource source, TimeSpan? interval = null)
    {
        var feed = new StationSyncFeed(source, fallbackInterval: interval ?? TimeSpan.FromMilliseconds(60));
        var changes = new List<string[]>();
        feed.Changed += d => { lock (changes) changes.Add(d.OrderBy(x => x).ToArray()); };
        return (feed, changes);
    }

    [Fact]
    public async Task The_first_versions_are_a_reference_then_only_the_domains_that_differ_are_signalled()
    {
        var source = new FakeSource();
        var (feed, changes) = Feed(source);
        await using var _ = feed;
        source.SetConnected(true);
        changes.Should().BeEmpty("les premieres versions connues servent de reference");
        feed.Known.Should().HaveCount(SyncDomains.All.Count);

        source.Bump(SyncDomains.Categories);
        source.Push(full: false, SyncDomains.Categories);
        changes.Should().ContainSingle().Which.Should().Equal(SyncDomains.Categories);

        source.Push(full: false, SyncDomains.Categories);
        source.Push(full: true);
        changes.Should().HaveCount(1, "une version deja connue ne recharge rien");

        // Base restauree : une version qui recule compte aussi.
        lock (source.Server) source.Server[SyncDomains.Clocks] = 0;
        lock (source.Server) source.Server[SyncDomains.Categories] = 0;
        source.Push(full: true);
        changes.Should().HaveCount(2);
        changes[1].Should().Equal(SyncDomains.Categories);
    }

    [Fact]
    public async Task With_the_websocket_down_the_feed_reads_get_sync_periodically_and_stops_once_it_is_back()
    {
        var source = new FakeSource();
        var (feed, changes) = Feed(source);
        await using var _ = feed;
        feed.Start();
        (await UntilAsync(() => feed.Known.Count > 0)).Should().BeTrue("reference lue au demarrage, socket pas encore ouvert");
        source.Bump(SyncDomains.Grid);
        source.Bump(SyncDomains.Log);
        (await UntilAsync(() => { lock (changes) return changes.Count > 0; })).Should().BeTrue("GET S/sync lu toutes les periodes tant que le socket est coupe");
        lock (changes) changes[0].Should().Equal(SyncDomains.Grid, SyncDomains.Log);
        int polls = source.Gets;
        polls.Should().BeGreaterThan(1);

        source.SetConnected(true);
        await Task.Delay(300);
        int whileConnected = source.Gets;
        await Task.Delay(300);
        source.Gets.Should().Be(whileConnected, "le socket pousse : plus de lecture");
        lock (changes) changes.Should().HaveCount(1, "les versions completes de l'ouverture sont deja connues");
    }

    [Fact]
    public async Task On_reconnection_the_full_versions_reload_what_changed_during_the_cut()
    {
        var source = new FakeSource();
        var (feed, changes) = Feed(source, TimeSpan.FromHours(1)); // pas de lecture de secours pendant la coupure
        await using var _ = feed;
        feed.Start();
        source.SetConnected(true);
        changes.Should().BeEmpty();

        source.SetConnected(false);
        source.Bump(SyncDomains.Categories);
        source.Bump(SyncDomains.Campaigns);
        source.Bump(SyncDomains.Campaigns);
        changes.Should().BeEmpty("rien n'arrive pendant la coupure");

        source.SetConnected(true);
        lock (changes) changes.Should().ContainSingle().Which.Should().Equal(SyncDomains.Campaigns, SyncDomains.Categories);
    }

    [Fact]
    public async Task A_1_13_server_without_get_sync_is_not_read_again_until_the_socket_reopens()
    {
        var source = new FakeSource { NotFound = true };
        var (feed, changes) = Feed(source);
        await using var _ = feed;
        feed.Start();
        (await UntilAsync(() => feed.IsUnsupported)).Should().BeTrue();
        int gets = source.Gets;
        await Task.Delay(300);
        source.Gets.Should().Be(gets, "un serveur 1.13 n'est plus interroge");
        (await feed.PollAsync()).Should().BeFalse();
        source.NotFound = false;
        source.SetConnected(true);
        feed.IsUnsupported.Should().BeFalse("le serveur a peut-etre ete mis a jour");
        changes.Should().BeEmpty();
    }

    [Fact]
    public async Task An_unreadable_message_or_another_event_type_changes_nothing()
    {
        var source = new FakeSource();
        var (feed, changes) = Feed(source);
        await using var _ = feed;
        source.SetConnected(true);
        source.Raw("sync", "{\"versions\": 3}");
        source.Raw("incident", "{\"versions\": {\"categories\": 9}}");
        source.Raw("sync", "[1, 2]");
        changes.Should().BeEmpty();
        feed.Known[SyncDomains.Categories].Should().Be(0);
    }
}
