/// Themes de l'interface (« Thème suivant »).
pub trait SkinManager {
    fn skins(&self) -> Vec<String>;
    fn current(&self) -> String;
    fn apply(&self, skin: &str);
}

/// Theme unique : `apply` ne fait rien.
#[derive(Debug, Clone)]
pub struct SingleSkinManager(String);

impl SingleSkinManager {
    pub fn new(name: &str) -> Self {
        Self(name.to_owned())
    }
}

impl Default for SingleSkinManager {
    fn default() -> Self {
        Self::new("Studio sombre pro")
    }
}

impl SkinManager for SingleSkinManager {
    fn skins(&self) -> Vec<String> {
        vec![self.0.clone()]
    }

    fn current(&self) -> String {
        self.0.clone()
    }

    fn apply(&self, _skin: &str) {}
}
