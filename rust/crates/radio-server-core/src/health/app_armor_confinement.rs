//! Porte de `Health/AppArmorConfinement.cs`.
//!
//! Profil AppArmor empile (`cri-containerd.apparmor.d//&unconfined`) : celui que containerd donne aux processus lances par `kubectl exec` sur certains hotes. Il
//! interdit a un processus de signaler ses propres threads, ce dont le ramasse-miettes .NET avait besoin. Le serveur Rust n'en a pas besoin : pour le diagnostic.

/// Etiquette AppArmor du processus courant ; `None` hors de Linux, sans AppArmor ou si elle est illisible.
pub fn current_label() -> Option<String> {
    let read = |path| {
        let label = std::fs::read_to_string(path).ok()?;
        let label = label.trim_matches(['\0', ' ', '\n']);
        (!label.is_empty()).then(|| label.to_owned())
    };
    ["/proc/self/attr/apparmor/current", "/proc/self/attr/current"]
        .into_iter()
        .find_map(read)
}

/// Vrai pour une etiquette empilee (`a//&b`, mode entre parentheses ou non).
pub fn is_stacked(label: Option<&str>) -> bool {
    label.is_some_and(|label| label.contains("//&"))
}
