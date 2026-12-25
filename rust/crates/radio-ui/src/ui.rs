//! L'application : ses types, ses fichiers, ses polices, ses styles et ses ressources. L'arbre s'y refere, elle ne change pas avec lui.

use std::{
    cell::{OnceCell, RefCell},
    collections::{HashMap, HashSet},
    rc::Rc,
};

use chrono::{Datelike, Local, NaiveDate};

use crate::{
    assets::Assets,
    behaviour,
    converters::ValueConverter,
    input::Event,
    loader::{self, FileContext, LoadError},
    registry::{Registry, RegistryError},
    style::{ControlTheme, MotionStyles, ResourceBuilder, ResourceDictionary, Scope, StyleSheet, Template},
    text::FontLibrary,
    tree::{BindingFailure, ElementId, Source, Tree},
    value::{Brush, Color, Value},
    views,
    xaml::{self, XamlObject, XamlValue},
};

/// Adresse du theme Fluent, fourni avec cette bibliotheque.
pub const FLUENT_THEME: &str = "avares://Avalonia.Themes.Fluent/FluentTheme.xaml";

/// Themes essayes dans un dictionnaire : l'application est sombre, et le theme sombre de Fluent s'appelle `Default` ou `Dark`.
const VARIANTS: &[&str] = &["Dark", "Default"];

#[derive(Debug, thiserror::Error)]
pub enum UiError {
    #[error(transparent)]
    Registry(#[from] RegistryError),
    #[error(transparent)]
    Load(#[from] LoadError),
}

type File = (Rc<XamlObject>, Rc<FileContext>);
type NamedHandler = Rc<dyn Fn(&mut Tree, ElementId, &mut Event)>;
type ViewCode = Rc<dyn Fn(&mut Tree, ElementId)>;
/// Ecriture d'un raccourci sur ce systeme.
type ShortcutText = Rc<dyn Fn(&str) -> String>;

pub struct Ui {
    registry: Registry,
    assets: Rc<dyn Assets>,
    fonts: FontLibrary,
    resources: Rc<ResourceDictionary>,
    styles: OnceCell<StyleSheet>,
    no_styles: StyleSheet,
    motion: MotionStyles,
    files: RefCell<HashMap<String, File>>,
    /// Fichier de chaque vue, par le nom complet de sa classe.
    views: RefCell<HashMap<String, String>>,
    /// Membres statiques du programme que citent les vues, par `Type.Membre`.
    members: RefCell<HashMap<String, Value>>,
    converters: RefCell<HashMap<String, ValueConverter>>,
    /// Methodes que les vues nomment, par `Vue.Methode`.
    handlers: RefCell<HashMap<String, NamedHandler>>,
    /// Facon d'ecrire un geste, si l'application a la sienne.
    shortcut_text: RefCell<Option<ShortcutText>>,
    /// Code d'une vue, lance quand elle est construite.
    code: RefCell<HashMap<String, ViewCode>>,
    ready_code: RefCell<HashMap<String, ViewCode>>,
    /// Vue de chaque ViewModel (`ViewLocator`), par le nom de leurs types.
    located: RefCell<HashMap<String, String>>,
    errors: RefCell<Vec<LoadError>>,
    binding_failures: RefCell<HashSet<BindingFailure>>,
    content_template: OnceCell<Option<Rc<Template>>>,
}

impl Ui {
    /// Prepare une application sans styles. `default_family` est la police des textes qui n'en choisissent pas.
    pub fn new(assets: Rc<dyn Assets>, default_family: &str) -> Result<Self, UiError> {
        Ok(Self {
            registry: Registry::new()?,
            fonts: FontLibrary::new(assets.clone(), default_family),
            assets,
            resources: Rc::default(),
            styles: OnceCell::new(),
            no_styles: StyleSheet::default(),
            motion: MotionStyles::default(),
            files: RefCell::default(),
            views: RefCell::default(),
            members: RefCell::new(views::platform_members()),
            converters: RefCell::default(),
            handlers: RefCell::default(),
            code: RefCell::default(),
            ready_code: RefCell::default(),
            shortcut_text: RefCell::default(),
            located: RefCell::default(),
            errors: RefCell::default(),
            binding_failures: RefCell::default(),
            content_template: OnceCell::new(),
        })
    }

    /// Prepare une application depuis son `App.axaml` : ressources, theme et styles.
    pub fn with_application(assets: Rc<dyn Assets>, default_family: &str, uri: &str) -> Result<Self, UiError> {
        let ui = Self::new(assets, default_family)?;
        views::register_converters(&ui);
        let (object, context) = ui.file(uri)?;
        if let Some(resources) = object.properties.iter().find(|p| p.name.local == "Resources") {
            loader::load_resources(&ui, &ui.resources, &resources.content, &context)?;
        }
        let mut sheet = StyleSheet::default();
        let scope = Scope::default().inside(ui.resources.clone());
        if let Some(styles) = object.properties.iter().find(|p| p.name.local == "Styles") {
            for style in styles.content.iter() {
                if let xaml::XamlNode::Object(style) = style {
                    loader::load_styles(&ui, &mut sheet, style, &context, &scope)?;
                }
            }
        }
        // `styles` est vide jusqu'ici : la feuille vient d'etre construite.
        let _ = ui.styles.set(sheet);
        Ok(ui)
    }

    /// Charge les transitions de l'application (`Motion.axaml`), que `set_reduced_motion` coupe et remet. Elles passent apres tous les autres styles.
    pub fn load_motion(&mut self, uri: &str) -> Result<(), LoadError> {
        let (object, context) = self.file(uri)?;
        let mut sheet = StyleSheet::default();
        let scope = Scope::default().inside(self.resources.clone());
        loader::load_styles(self, &mut sheet, &object, &context, &scope)?;
        self.motion.sheet = sheet;
        Ok(())
    }

    /// Reduit les mouvements (`Motion.Apply`) : les transitions du theme restent, celles de l'application se coupent tout de suite.
    pub fn set_reduced_motion(&self, is_reduced: bool) {
        if self.motion.is_off.replace(is_reduced) != is_reduced {
            self.motion.changed.notify();
        }
    }

    /// Vrai si le poste demande moins de mouvement.
    pub fn is_motion_reduced(&self) -> bool {
        self.motion.changed.track();
        self.motion.is_off.get()
    }

    pub(crate) fn motion_styles(&self) -> &StyleSheet {
        if self.is_motion_reduced() {
            &self.no_styles
        } else {
            &self.motion.sheet
        }
    }

    /// Associe les vues d'un dossier et de ses sous-dossiers a leur classe, pour qu'un fichier puisse en contenir une autre (`<local:DeckCard/>`).
    pub fn add_views(&self, folder: &str) -> Result<(), LoadError> {
        for uri in self.assets.list(folder) {
            if !uri.ends_with(".axaml") {
                self.add_views(&uri)?;
                continue;
            }
            let (object, _) = self.file(&uri)?;
            if let Some(class) = object.directive("Class") {
                self.views.borrow_mut().insert(class.to_owned(), uri);
            }
        }
        Ok(())
    }

    /// Fichier d'une vue, par le nom complet de sa classe.
    pub fn view(&self, class: &str) -> Option<String> {
        self.views.borrow().get(class).cloned()
    }

    /// Fichier d'une vue, par le nom de sa classe sans son espace de noms.
    pub fn view_named(&self, name: &str) -> Option<String> {
        let views = self.views.borrow();
        views
            .iter()
            .find(|(class, _)| class.rsplit('.').next() == Some(name))
            .map(|(_, uri)| uri.clone())
    }

    /// Donne la valeur d'un membre statique du programme : `{x:Static vm:Reglages.Modes}` lit `Reglages.Modes`.
    pub fn set_member(&self, name: &str, value: Value) {
        self.members.borrow_mut().insert(name.to_owned(), value);
    }

    /// Jour courant : celui du poste, ou celui qu'un test a donne au membre `DateTime.Today`.
    pub(crate) fn today(&self) -> NaiveDate {
        let given = self.members.borrow().get("DateTime.Today").and_then(behaviour::date_of);
        given.unwrap_or_else(|| Local::now().date_naive())
    }

    pub(crate) fn member(&self, name: &str) -> Option<Value> {
        let own = self.members.borrow().get(name).cloned();
        own.or_else(|| (name == "DateTime.Today.Day").then(|| Value::Int(self.today().day().into())))
    }

    /// Donne les valeurs d'une enumeration du programme a `{x:Static dto:PlayoutMode.Auto}` : une valeur y est son nom.
    pub fn set_enum(&self, name: &str, variants: impl IntoIterator<Item = Value>) {
        for variant in variants {
            self.set_member(&format!("{name}.{}", variant.display()), variant);
        }
    }

    /// Ajoute un convertisseur de l'application, sous le nom que les vues citent sans prefixe : `DesignConverters.HexBrush`.
    pub fn set_converter(&self, name: &str, converter: ValueConverter) {
        self.converters.borrow_mut().insert(name.to_owned(), converter);
    }

    pub(crate) fn converter(&self, name: &str) -> Option<ValueConverter> {
        self.converters.borrow().get(name).cloned()
    }

    /// Donne une methode que le fichier d'une vue nomme : `Click="OnAdd"` dans `CartsPage.axaml` appelle `CartsPage.OnAdd`. Elle recoit l'element qui porte
    /// l'attribut.
    pub fn set_handler(&self, name: &str, run: impl Fn(&mut Tree, ElementId, &mut Event) + 'static) {
        self.handlers.borrow_mut().insert(name.to_owned(), Rc::new(run));
    }

    pub(crate) fn handler(&self, name: &str) -> Option<NamedHandler> {
        self.handlers.borrow().get(name).cloned()
    }

    /// Change la facon d'ecrire un geste (`ShortcutCatalog.DisplayText`) : `{c:Key Ctrl+S}` et le geste d'une entree de menu.
    pub fn set_shortcut_text(&self, write: impl Fn(&str) -> String + 'static) {
        *self.shortcut_text.borrow_mut() = Some(Rc::new(write));
    }

    pub(crate) fn shortcut_text(&self, text: &str) -> String {
        let write = self.shortcut_text.borrow().clone();
        write.map_or_else(|| views::shortcuts::display(text), |write| write(text))
    }

    /// Donne le code d'une vue (`CartsPage.axaml.cs`) : il est lance une fois chaque vue de cette classe construite, avec sa racine, comme son constructeur
    /// apres `InitializeComponent`.
    pub fn set_code(&self, view: &str, run: impl Fn(&mut Tree, ElementId) + 'static) {
        self.code.borrow_mut().insert(view.to_owned(), Rc::new(run));
    }

    /// Donne ce qu'une vue fait une fois a sa place, avec son `DataContext`, juste avant sa premiere mesure (`OnDataContextChanged`,
    /// `OnAttachedToVisualTree`). `Tree::on_change` suit ensuite les changements de son `DataContext`.
    pub fn set_ready_code(&self, view: &str, run: impl Fn(&mut Tree, ElementId) + 'static) {
        self.ready_code.borrow_mut().insert(view.to_owned(), Rc::new(run));
    }

    pub(crate) fn ready_code(&self, view: &str) -> Option<ViewCode> {
        self.ready_code.borrow().get(view).cloned()
    }

    pub(crate) fn code(&self, view: &str) -> Option<ViewCode> {
        self.code.borrow().get(view).cloned()
    }

    /// Montre un ViewModel par une vue, partout ou il est un contenu sans gabarit (`ViewLocator`).
    pub fn set_view_of(&self, view_model: &str, view: &str) {
        self.located.borrow_mut().insert(view_model.to_owned(), view.to_owned());
    }

    /// Fichier de la vue d'un ViewModel.
    pub(crate) fn view_of(&self, view_model: &str) -> Option<String> {
        let view = self.located.borrow().get(view_model).cloned()?;
        self.view_named(&view)
    }

    pub fn registry(&self) -> &Registry {
        &self.registry
    }

    pub fn fonts(&self) -> &FontLibrary {
        &self.fonts
    }

    pub fn styles(&self) -> &StyleSheet {
        self.styles.get().unwrap_or(&self.no_styles)
    }

    pub fn resources(&self) -> &Rc<ResourceDictionary> {
        &self.resources
    }

    /// Lit un fichier de l'interface, une seule fois.
    pub fn file(&self, uri: &str) -> Result<File, LoadError> {
        if let Some(file) = self.files.borrow().get(uri) {
            return Ok(file.clone());
        }
        let error = |line: u32, message: String| LoadError {
            file: uri.to_owned(),
            line,
            message,
        };
        let bytes = self
            .assets
            .load(uri)
            .or_else(|| crate::theme::load(uri).map(<[u8]>::to_vec))
            .ok_or_else(|| error(0, "fichier introuvable".to_owned()))?;
        let source = String::from_utf8(bytes).map_err(|_| error(0, "fichier qui n'est pas en UTF-8".to_owned()))?;
        let document = xaml::parse_document(&source).map_err(|e| LoadError::from_xaml(uri, &e))?;
        let class = document.root.directive("Class").and_then(|class| class.rsplit('.').next());
        let context = FileContext {
            uri: uri.to_owned(),
            class: class.map(str::to_owned),
            prefixes: document.prefixes,
        };
        let file = (Rc::new(document.root), Rc::new(context));
        self.files.borrow_mut().insert(uri.to_owned(), file.clone());
        Ok(file)
    }

    /// Ressource de l'application : ses dictionnaires, puis ceux de ses styles.
    pub fn find_resource(&self, key: &str) -> Option<Value> {
        let none = Scope::default();
        self.resources
            .find(key, self, &none)
            .or_else(|| self.styles().resources.find(key, self, &none.inside(self.resources.clone())))
    }

    /// Gabarit des `ContentControl` qu'aucun theme n'habille.
    pub(crate) fn content_template(&self) -> Option<Rc<Template>> {
        let load = || {
            let (object, context) = self.file(crate::theme::CONTENT_CONTROL)?;
            loader::build_value(self, &object, &context, &Scope::default())
        };
        let build = || match load() {
            Ok(Source::Value(Value::Template(template))) => Some(template),
            Ok(_) => None,
            Err(error) => {
                self.report_error(error);
                None
            }
        };
        self.content_template.get_or_init(build).clone()
    }

    /// Garde une erreur qui n'empeche pas l'ecran de s'afficher.
    pub(crate) fn report_error(&self, error: LoadError) {
        self.errors.borrow_mut().push(error);
    }

    /// Erreurs rencontrees dans des ressources construites a la demande, depuis le dernier appel.
    pub fn take_errors(&self) -> Vec<LoadError> {
        self.errors.take()
    }

    /// Note une liaison en faute, une seule fois.
    pub(crate) fn report_binding(&self, failure: BindingFailure) {
        self.binding_failures.borrow_mut().insert(failure);
    }

    /// Liaisons qui citent un membre inconnu, depuis le dernier appel. Avalonia les ecrit dans son journal et continue ; un essai peut les refuser :
    /// `assert!(ui.take_binding_failures().is_empty())`.
    pub fn take_binding_failures(&self) -> Vec<BindingFailure> {
        let mut failures: Vec<BindingFailure> = self.binding_failures.take().into_iter().collect();
        failures.sort_by_key(ToString::to_string);
        failures
    }

    /// Suit une source jusqu'a une valeur, hors de tout element.
    fn resolve(&self, source: Source) -> Option<Value> {
        match source {
            Source::Value(value) => Some(value),
            Source::Resource { key, scope } => scope.and_then(|scope| scope.find(&key, self)).or_else(|| self.find_resource(&key)),
            Source::Binding(_) => None,
        }
    }
}

impl ResourceBuilder for Ui {
    fn build(&self, object: &Rc<XamlObject>, context: &Rc<FileContext>, scope: &Scope) -> Result<Value, LoadError> {
        if object.name.local == "SolidColorBrush"
            && let Some(XamlValue::Markup(markup)) = object.attribute("Color")
        {
            let color = loader::resource_source(&self.registry, markup, context, scope, object.line)?;
            let opacity = match object.attribute("Opacity") {
                Some(XamlValue::Text(text)) => crate::value::number(text).unwrap_or(1.0),
                _ => 1.0,
            };
            let color = match self.resolve(color) {
                Some(Value::Color(color)) => color,
                Some(Value::Brush(brush)) => brush.color(),
                _ => Color::from_argb(0),
            };
            return Ok(Value::Brush(Brush::with_opacity(color, opacity)));
        }
        let source = loader::build_value(self, object, context, scope)?;
        let value = self.resolve(source).unwrap_or(Value::Null);
        if let Value::Theme(theme) = &value
            && object.name.local == "ControlTheme"
            && let Some(key) = loader::based_on(object, &self.registry, context, scope)
        {
            let based_on = scope.find(&key, self).or_else(|| self.find_resource(&key));
            let Some(Value::Theme(based_on)) = based_on else {
                return Err(LoadError::new(context, object.line, format!("thème « {key} » introuvable")));
            };
            return Ok(Value::Theme(Rc::new(ControlTheme {
                target: theme.target,
                based_on: Some(based_on),
                rules: theme.rules.clone(),
            })));
        }
        Ok(value)
    }

    fn report(&self, error: LoadError) {
        self.report_error(error);
    }

    fn variants(&self) -> &[&'static str] {
        VARIANTS
    }
}
