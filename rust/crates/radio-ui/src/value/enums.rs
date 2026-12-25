//! Enumerations d'Avalonia lues depuis XAML.

/// Noms et valeurs d'une enumeration, pour la lecture d'un attribut.
#[derive(Debug)]
pub struct EnumInfo {
    pub name: &'static str,
    pub values: &'static [(&'static str, i32)],
}

impl EnumInfo {
    /// Valeur d'un nom, sans tenir compte de la casse, ou d'un nombre.
    pub fn parse(&self, text: &str) -> Option<i32> {
        let text = text.trim();
        self.values
            .iter()
            .find(|(name, _)| name.eq_ignore_ascii_case(text))
            .map(|(_, value)| *value)
            .or_else(|| text.parse().ok())
    }

    pub fn name_of(&self, value: i32) -> Option<&'static str> {
        self.values.iter().find(|(_, v)| *v == value).map(|(name, _)| *name)
    }
}

macro_rules! enums {
    ($($(#[$doc:meta])* $name:ident { $first:ident = $first_value:literal $(, $variant:ident = $value:literal)* $(,)? })*) => {
        $(
            $(#[$doc])*
            #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
            pub enum $name { $first = $first_value $(, $variant = $value)* }

            impl $name {
                pub const INFO: EnumInfo = EnumInfo {
                    name: stringify!($name),
                    values: &[(stringify!($first), $first_value) $(, (stringify!($variant), $value))*],
                };

                /// Valeur lue dans une propriete ; une valeur inconnue donne la premiere.
                pub fn from_value(value: i32) -> Self {
                    match value {
                        $($value => Self::$variant,)*
                        _ => Self::$first,
                    }
                }
            }
        )*
    };
}

enums! {
    HorizontalAlignment { Stretch = 0, Left = 1, Center = 2, Right = 3 }
    VerticalAlignment { Stretch = 0, Top = 1, Center = 2, Bottom = 3 }
    Orientation { Horizontal = 0, Vertical = 1 }
    TextAlignment { Left = 0, Center = 1, Right = 2, Start = 3, End = 4, DetectFromContent = 5, Justify = 6 }
    TextWrapping { NoWrap = 0, Wrap = 1, WrapWithOverflow = 2 }
    TextTrimming { None = 0, CharacterEllipsis = 1, WordEllipsis = 2 }
    FontStyle { Normal = 0, Italic = 1, Oblique = 2 }
    FontStretch { Normal = 5, UltraCondensed = 1, ExtraCondensed = 2, Condensed = 3, SemiCondensed = 4, SemiExpanded = 6, Expanded = 7, ExtraExpanded = 8, UltraExpanded = 9 }
    BackgroundSizing { InnerBorderEdge = 0, OuterBorderEdge = 1, CenterBorder = 2 }
    Stretch { None = 0, Fill = 1, Uniform = 2, UniformToFill = 3 }
    StretchDirection { UpOnly = 0, DownOnly = 1, Both = 2 }
    Dock { Left = 0, Bottom = 1, Right = 2, Top = 3 }
    ScrollBarVisibility { Disabled = 0, Auto = 1, Hidden = 2, Visible = 3 }
    PenLineCap { Flat = 0, Round = 1, Square = 2 }
    PenLineJoin { Bevel = 0, Miter = 1, Round = 2 }
    TickPlacement { None = 0, TopLeft = 1, BottomRight = 2, Outside = 3 }
    TickBarPlacement { Left = 0, Top = 1, Right = 2, Bottom = 3 }
    PlacementMode {
        Pointer = 0, Bottom = 1, Right = 2, Left = 3, Top = 4, Center = 5, AnchorAndGravity = 6, TopEdgeAlignedLeft = 7,
        TopEdgeAlignedRight = 8, BottomEdgeAlignedLeft = 9, BottomEdgeAlignedRight = 10, LeftEdgeAlignedTop = 11,
        LeftEdgeAlignedBottom = 12, RightEdgeAlignedTop = 13, RightEdgeAlignedBottom = 14, Custom = 15,
    }
    SelectionMode { Single = 0, Multiple = 1, Toggle = 2, AlwaysSelected = 4 }
    ExpandDirection { Down = 0, Up = 1, Left = 2, Right = 3 }
    WindowState { Normal = 0, Minimized = 1, Maximized = 2, FullScreen = 3 }
    WindowStartupLocation { Manual = 0, CenterScreen = 1, CenterOwner = 2 }
    WrapItemsAlignment { Start = 0, Center = 1, End = 2 }
}
