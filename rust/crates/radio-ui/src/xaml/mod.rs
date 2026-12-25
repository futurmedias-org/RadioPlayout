//! Lecture d'un fichier AXAML en arbre : elements, attributs, elements de propriete et extensions de balisage. Rien n'est interprete ici.

mod markup;

pub use markup::{MarkupError, MarkupExtension, MarkupValue};

/// Espace de noms des controles d'Avalonia.
pub const AVALONIA_NS: &str = "https://github.com/avaloniaui";
/// Espace de noms du langage XAML (`x:`).
pub const XAML_NS: &str = "http://schemas.microsoft.com/winfx/2006/xaml";

#[derive(Debug, thiserror::Error)]
pub enum XamlError {
    #[error("XML illisible : {0}")]
    Xml(#[from] roxmltree::Error),
    #[error("ligne {line} : {source}")]
    Markup { line: u32, source: MarkupError },
}

/// Un nom qualifie : `Button`, `c:Icon`, ou un type et sa propriete (`Grid.Row`).
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct XamlName {
    /// Espace de noms complet (`using:Radio.Client.Desktop.Controls`), vide pour un attribut sans prefixe.
    pub namespace: String,
    /// Type qui porte la propriete, dans `Grid.Row` ou `<Button.Flyout>`.
    pub owner: Option<String>,
    pub local: String,
}

/// Valeur d'un attribut.
#[derive(Debug, Clone, PartialEq)]
pub enum XamlValue {
    Text(String),
    Markup(MarkupExtension),
}

#[derive(Debug, Clone, PartialEq)]
pub struct XamlAttribute {
    pub name: XamlName,
    pub value: XamlValue,
}

/// Un objet : `<Button Classes="primary">...</Button>`.
#[derive(Debug, Clone, PartialEq)]
pub struct XamlObject {
    pub name: XamlName,
    pub attributes: Vec<XamlAttribute>,
    /// Elements de propriete : `<Button.Flyout>...</Button.Flyout>`.
    pub properties: Vec<XamlProperty>,
    /// Contenu : objets et texte, dans l'ordre du fichier.
    pub content: Vec<XamlNode>,
    pub line: u32,
}

#[derive(Debug, Clone, PartialEq)]
pub struct XamlProperty {
    pub name: XamlName,
    pub content: Vec<XamlNode>,
    pub line: u32,
}

#[derive(Debug, Clone, PartialEq)]
pub enum XamlNode {
    Object(XamlObject),
    /// Texte, blancs normalises comme en XAML : suites reduites a une espace, bords contre une balise ou une fin de ligne retires.
    Text(String),
    /// Blancs entre deux objets : une espace dans un texte enrichi (`<Run/> <Run/>`), rien ailleurs.
    Blank,
}

impl XamlNode {
    /// L'objet, si ce n'est pas du texte.
    pub fn as_object(&self) -> Option<&XamlObject> {
        match self {
            Self::Object(object) => Some(object),
            Self::Text(_) | Self::Blank => None,
        }
    }
}

impl XamlObject {
    /// Valeur d'un attribut sans prefixe ni proprietaire.
    pub fn attribute(&self, local: &str) -> Option<&XamlValue> {
        self.attributes
            .iter()
            .find(|a| a.name.namespace.is_empty() && a.name.owner.is_none() && a.name.local == local)
            .map(|a| &a.value)
    }

    /// Valeur texte d'un attribut `x:`.
    pub fn directive(&self, local: &str) -> Option<&str> {
        self.attributes
            .iter()
            .find(|a| a.name.namespace == XAML_NS && a.name.local == local)
            .and_then(|a| match &a.value {
                XamlValue::Text(text) => Some(text.as_str()),
                XamlValue::Markup(_) => None,
            })
    }

    /// Les objets du contenu, sans le texte.
    pub fn objects(&self) -> impl Iterator<Item = &XamlObject> {
        self.content.iter().filter_map(|n| match n {
            XamlNode::Object(object) => Some(object),
            XamlNode::Text(_) | XamlNode::Blank => None,
        })
    }
}

/// Un fichier lu : son objet racine, et les prefixes d'espaces de noms que citent ses selecteurs et ses extensions.
#[derive(Debug, Clone, PartialEq)]
pub struct XamlDocument {
    pub root: XamlObject,
    pub prefixes: Vec<(String, String)>,
}

/// Lit un fichier AXAML.
pub fn parse(source: &str) -> Result<XamlObject, XamlError> {
    parse_document(source).map(|document| document.root)
}

/// Lit un fichier AXAML et ses prefixes.
pub fn parse_document(source: &str) -> Result<XamlDocument, XamlError> {
    let source = source.strip_prefix('\u{feff}').unwrap_or(source);
    let document = roxmltree::Document::parse(source)?;
    let mut prefixes: Vec<(String, String)> = Vec::new();
    for namespace in document
        .descendants()
        .filter(roxmltree::Node::is_element)
        .flat_map(|n| n.namespaces())
    {
        let prefix = namespace.name().unwrap_or_default();
        if !prefixes.iter().any(|(p, _)| p == prefix) {
            prefixes.push((prefix.to_owned(), namespace.uri().to_owned()));
        }
    }
    let root = object(&document, document.root_element())?;
    Ok(XamlDocument { root, prefixes })
}

fn qualified(namespace: Option<&str>, name: &str) -> XamlName {
    let (owner, local) = match name.split_once('.') {
        Some((owner, local)) => (Some(owner.to_owned()), local.to_owned()),
        None => (None, name.to_owned()),
    };
    XamlName {
        namespace: namespace.unwrap_or_default().to_owned(),
        owner,
        local,
    }
}

fn line(document: &roxmltree::Document<'_>, node: roxmltree::Node<'_, '_>) -> u32 {
    document.text_pos_at(node.range().start).row
}

fn object(document: &roxmltree::Document<'_>, node: roxmltree::Node<'_, '_>) -> Result<XamlObject, XamlError> {
    let line = line(document, node);
    let mut attributes = Vec::new();
    for attribute in node.attributes() {
        let value = markup::value(attribute.value()).map_err(|source| XamlError::Markup { line, source })?;
        attributes.push(XamlAttribute {
            name: qualified(attribute.namespace(), attribute.name()),
            value,
        });
    }
    let mut properties = Vec::new();
    let content = content(document, node, Some(&mut properties))?;
    Ok(XamlObject {
        name: qualified(node.tag_name().namespace(), node.tag_name().name()),
        attributes,
        properties,
        content,
        line,
    })
}

/// Contenu d'un element. Les elements de propriete vont dans `properties` ; dans un element de propriete, il n'y en a pas.
fn content(
    document: &roxmltree::Document<'_>,
    node: roxmltree::Node<'_, '_>,
    mut properties: Option<&mut Vec<XamlProperty>>,
) -> Result<Vec<XamlNode>, XamlError> {
    let preserve = node.ancestors().find_map(|n| n.attribute((roxmltree::NS_XML_URI, "space"))) == Some("preserve");
    let mut nodes = Vec::new();
    for child in node.children() {
        if child.is_element() {
            if let Some(properties) = properties.as_deref_mut()
                && child.tag_name().name().contains('.')
            {
                properties.push(XamlProperty {
                    name: qualified(child.tag_name().namespace(), child.tag_name().name()),
                    content: content(document, child, None)?,
                    line: line(document, child),
                });
            } else {
                nodes.push(XamlNode::Object(object(document, child)?));
            }
        } else if child.is_text() {
            let text = child.text().unwrap_or_default();
            if preserve {
                nodes.push(XamlNode::Text(text.to_owned()));
            } else if !text.trim_matches(is_blank).is_empty() {
                nodes.push(XamlNode::Text(collapse(text)));
            } else {
                nodes.push(XamlNode::Blank);
            }
        }
    }
    if !preserve {
        nodes.dedup_by(|a, b| *a == XamlNode::Blank && *b == XamlNode::Blank);
        if nodes.first() == Some(&XamlNode::Blank) {
            nodes.remove(0);
        }
        nodes.pop_if(|last| *last == XamlNode::Blank);
        if let Some(XamlNode::Text(first)) = nodes.first_mut() {
            *first = first.trim_start_matches(is_blank).to_owned();
        }
        if let Some(XamlNode::Text(last)) = nodes.last_mut() {
            *last = last.trim_end_matches(is_blank).to_owned();
        }
    }
    Ok(nodes)
}

/// Les blancs de XAML : l'espace insecable, elle, est gardee.
fn is_blank(c: char) -> bool {
    matches!(c, ' ' | '\t' | '\r' | '\n')
}

fn collapse(text: &str) -> String {
    let mut result = String::with_capacity(text.len());
    let mut blank = false;
    for c in text.chars() {
        if is_blank(c) {
            blank = true;
            continue;
        }
        if blank {
            result.push(' ');
            blank = false;
        }
        result.push(c);
    }
    if blank {
        result.push(' ');
    }
    result
}
