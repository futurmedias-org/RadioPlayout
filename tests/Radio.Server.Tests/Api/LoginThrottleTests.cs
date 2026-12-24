using FluentAssertions;
using Radio.Server.Api.Security;
using Xunit;

namespace Radio.Server.Tests.Api;

/// <summary>Limitation des tentatives de connexion (poste et administration web, ADR-0044), horloge simulee.</summary>
public sealed class LoginThrottleTests
{
    private DateTime _now = new(2026, 10, 31, 12, 0, 0, DateTimeKind.Utc);

    private LoginThrottle Create(int perAccount = 3, int perAddress = 5) =>
        new(new LoginThrottleOptions(perAccount, perAddress, TimeSpan.FromMinutes(15), TimeSpan.FromMinutes(10)), () => _now);

    [Fact]
    public void An_account_is_locked_from_one_address_after_too_many_failures_then_released()
    {
        var t = Create();
        t.RetryAfter("10.0.0.1", "admin").Should().BeNull();
        t.Failure("10.0.0.1", "admin").Should().BeFalse();
        t.Failure("10.0.0.1", "Admin").Should().BeFalse();
        t.Failure("10.0.0.1", "admin ").Should().BeTrue("troisième échec, casse et espaces ignorés");
        t.RetryAfter("10.0.0.1", "admin").Should().Be(TimeSpan.FromMinutes(10));
        t.RetryAfter("10.0.0.2", "admin").Should().BeNull("jamais un compte bloqué pour toutes les adresses");
        t.RetryAfter("10.0.0.1", "julie").Should().BeNull("un autre compte depuis la même adresse reste possible");
        _now = _now.AddMinutes(10).AddSeconds(1);
        t.RetryAfter("10.0.0.1", "admin").Should().BeNull();
    }

    [Fact]
    public void Failures_outside_the_window_are_forgotten_and_a_success_clears_the_account()
    {
        var t = Create();
        t.Failure("10.0.0.1", "admin");
        t.Failure("10.0.0.1", "admin");
        _now = _now.AddMinutes(16);
        t.Failure("10.0.0.1", "admin").Should().BeFalse("les deux premiers sont hors fenêtre");
        t.Failure("10.0.0.1", "admin");
        t.Success("10.0.0.1", "admin");
        t.Failure("10.0.0.1", "admin").Should().BeFalse("une connexion réussie efface les échecs du couple");
    }

    [Fact]
    public void An_address_trying_many_accounts_is_locked()
    {
        var t = Create(perAccount: 10, perAddress: 5);
        for (int i = 0; i < 4; i++) t.Failure("192.0.2.9", "compte" + i).Should().BeFalse();
        t.Failure("192.0.2.9", "compte4").Should().BeTrue();
        t.RetryAfter("192.0.2.9", "nimporte").Should().NotBeNull();
        t.RetryAfter("192.0.2.10", "nimporte").Should().BeNull();
    }

    [Fact]
    public void Wait_is_described_in_french()
    {
        LoginThrottle.Describe(TimeSpan.FromSeconds(30)).Should().Be("30 s");
        LoginThrottle.Describe(TimeSpan.FromMinutes(9.2)).Should().Be("10 min");
    }
}
