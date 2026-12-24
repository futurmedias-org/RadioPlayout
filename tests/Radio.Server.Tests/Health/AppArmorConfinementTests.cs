using FluentAssertions;
using Radio.Server.Core.Health;
using Xunit;

namespace Radio.Server.Tests.Health;

/// <summary>
/// Detection du profil AppArmor empile des commandes lancees par kubectl exec (Ubuntu 26.04, noyau 7.0) : etiquettes relevees sur un pod
/// (processus principal, kubectl exec, pod « appArmorProfile: Unconfined »).
/// </summary>
public sealed class AppArmorConfinementTests
{
    [Theory]
    [InlineData("cri-containerd.apparmor.d//&unconfined (enforce)", true)]
    [InlineData("cri-containerd.apparmor.d//&unconfined", true)]
    [InlineData("cri-containerd.apparmor.d (enforce)", false)]
    [InlineData("unconfined", false)]
    [InlineData("system_u:system_r:container_t:s0:c1,c2", false)]
    [InlineData(null, false)]
    public void Stacked_label_is_recognised(string? label, bool stacked)
        => AppArmorConfinement.IsStacked(label).Should().Be(stacked);
}
