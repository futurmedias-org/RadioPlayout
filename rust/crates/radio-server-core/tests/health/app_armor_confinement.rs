//! Porte de `AppArmorConfinementTests.cs` : etiquettes relevees sur un pod (processus principal, kubectl exec, pod « appArmorProfile: Unconfined »).

use radio_server_core::health::is_stacked;

#[test]
fn stacked_label_is_recognised() {
    for (label, stacked) in [
        (Some("cri-containerd.apparmor.d//&unconfined (enforce)"), true),
        (Some("cri-containerd.apparmor.d//&unconfined"), true),
        (Some("cri-containerd.apparmor.d (enforce)"), false),
        (Some("unconfined"), false),
        (Some("system_u:system_r:container_t:s0:c1,c2"), false),
        (None, false),
    ] {
        assert_eq!(is_stacked(label), stacked, "{label:?}");
    }
}
