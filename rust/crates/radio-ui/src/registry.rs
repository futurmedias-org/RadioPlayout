//! Catalogue des types et des proprietes. Il vient d'Avalonia lui-meme : `tools/reference-ui --types` ecrit `types/avalonia.txt` et
//! `types/application.txt`, ce qui evite toute liste recopiee a la main (noms, valeurs par defaut, heritage, cles de style).

use std::{collections::HashMap, rc::Rc};

use crate::value::{EnumTable, Kind, Value};

const AVALONIA: &str = include_str!("../types/avalonia.txt");
const APPLICATION: &str = include_str!("../types/application.txt");

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct PropertyId(u16);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct TypeId(u16);

impl TypeId {
    fn index(self) -> usize {
        usize::from(self.0)
    }
}

#[derive(Debug, thiserror::Error)]
#[error("catalogue des types, ligne {line} : {message}")]
pub struct RegistryError {
    line: usize,
    message: String,
}

#[derive(Debug)]
pub struct PropertyInfo {
    pub owner: Rc<str>,
    pub name: Rc<str>,
    pub kind: Kind,
    pub inherits: bool,
    /// Une liaison sans `Mode` y ecrit aussi.
    pub is_two_way: bool,
    /// Vrai si les themes ou l'application en animent les changements.
    pub can_slide: bool,
    pub default: Value,
}

#[derive(Debug)]
pub struct TypeInfo {
    pub namespace: Rc<str>,
    pub name: Rc<str>,
    pub base: Option<TypeId>,
    /// Type dont ce controle prend le theme (`StyleKeyOverride`).
    pub style_key: TypeId,
    /// Propriete qui recoit le contenu de l'element.
    pub content: Option<Rc<str>>,
    members: HashMap<Rc<str>, PropertyId>,
    events: Vec<Rc<str>>,
    defaults: HashMap<PropertyId, Value>,
    /// Proprietes qu'une liaison ecrit aussi pour ce type seulement.
    two_way: Vec<PropertyId>,
}

/// Types et proprietes connus.
#[derive(Debug)]
pub struct Registry {
    properties: Vec<PropertyInfo>,
    types: Vec<TypeInfo>,
    by_name: HashMap<Rc<str>, Vec<TypeId>>,
    enums: HashMap<String, Rc<EnumTable>>,
}

/// Proprietes que citent les `Transitions` des themes et de l'application.
const SLIDING: &[&str] = &["Background", "BorderBrush", "CornerRadius", "Opacity", "RenderTransform"];

/// Declare les constantes du module, avec leur nom dans le catalogue. Le numero est la position dans la liste.
macro_rules! known {
    ($module:ident, $id:ident, $names:ident: $($constant:ident = $name:literal,)*) => {
        pub mod $module {
            use super::$id;

            #[allow(non_camel_case_types, clippy::upper_case_acronyms)]
            #[repr(u16)]
            enum Index { $($constant),* }

            $(pub const $constant: $id = $id(Index::$constant as u16);)*
            pub(super) const $names: &[&str] = &[$($name),*];
        }
    };
}

known! { types, TypeId, NAMES:
    STYLED_ELEMENT = "StyledElement",
    VISUAL = "Visual",
    CONTROL = "Control",
    TEMPLATED_CONTROL = "TemplatedControl",
    CONTENT_CONTROL = "ContentControl",
    HEADERED_CONTENT_CONTROL = "HeaderedContentControl",
    HEADERED_ITEMS_CONTROL = "HeaderedItemsControl",
    USER_CONTROL = "UserControl",
    TOP_LEVEL = "TopLevel",
    WINDOW = "Window",
    BUTTON = "Button",
    TOGGLE_BUTTON = "ToggleButton",
    TOGGLE_SWITCH = "ToggleSwitch",
    RANGE_BASE = "RangeBase",
    SLIDER = "Slider",
    PROGRESS_BAR = "ProgressBar",
    SCROLL_BAR = "ScrollBar",
    THUMB = "Thumb",
    TRACK = "Track",
    TICK_BAR = "TickBar",
    SCROLL_VIEWER = "ScrollViewer",
    TEXT_BOX = "TextBox",
    EXPANDER = "Expander",
    TEXT_PRESENTER = "TextPresenter",
    NUMERIC_UP_DOWN = "NumericUpDown",
    BUTTON_SPINNER = "ButtonSpinner",
    CALENDAR_DATE_PICKER = "CalendarDatePicker",
    ITEMS_CONTROL = "ItemsControl",
    SELECTING_ITEMS_CONTROL = "SelectingItemsControl",
    LIST_BOX = "ListBox",
    LIST_BOX_ITEM = "ListBoxItem",
    COMBO_BOX = "ComboBox",
    COMBO_BOX_ITEM = "ComboBoxItem",
    TAB_CONTROL = "TabControl",
    TAB_ITEM = "TabItem",
    MENU_ITEM = "MenuItem",
    SEPARATOR = "Separator",
    PATH_ICON = "PathIcon",
    DECORATOR = "Decorator",
    BORDER = "Border",
    VIEWBOX = "Viewbox",
    VIEWBOX_CONTAINER = "ViewboxContainer",
    LAYOUT_TRANSFORM_CONTROL = "LayoutTransformControl",
    VISUAL_LAYER_MANAGER = "VisualLayerManager",
    CHROME_OVERLAY_LAYER = "ChromeOverlayLayer",
    TITLE_BAR = "TitleBar",
    CAPTION_BUTTONS = "CaptionButtons",
    THEME_VARIANT_SCOPE = "ThemeVariantScope",
    PANEL = "Panel",
    STACK_PANEL = "StackPanel",
    VIRTUALIZING_STACK_PANEL = "VirtualizingStackPanel",
    GRID = "Grid",
    DOCK_PANEL = "DockPanel",
    WRAP_PANEL = "WrapPanel",
    UNIFORM_GRID = "UniformGrid",
    CANVAS = "Canvas",
    CONTENT_PRESENTER = "ContentPresenter",
    SCROLL_CONTENT_PRESENTER = "ScrollContentPresenter",
    ITEMS_PRESENTER = "ItemsPresenter",
    TEXT_BLOCK = "TextBlock",
    ACCESS_TEXT = "AccessText",
    INLINE = "Inline",
    RUN = "Run",
    SPAN = "Span",
    LINE_BREAK = "LineBreak",
    SHAPE = "Shape",
    RECTANGLE = "Rectangle",
    ELLIPSE = "Ellipse",
    LINE = "Line",
    PATH = "Path",
    POPUP = "Popup",
    DATA_VALIDATION_ERRORS = "DataValidationErrors",
    ICON = "Icon",
    PILL = "Pill",
    BIG_TIME = "BigTime",
    SKELETON = "Skeleton",
    FIT_TEXT_BLOCK = "FitTextBlock",
    LEVEL_METER = "LevelMeter",
    PIGE_TIMELINE = "PigeTimeline",
    CLOCK_WHEEL = "ClockWheel",
    WAVEFORM = "Waveform",
    VOLUME_BARS = "VolumeBars",
    QR_CODE_VIEW = "QrCodeView",
    WAVEFORM_EDITOR = "WaveformEditor",
    WAVEFORM_EDITOR_OVERLAY = "Overlay",
    MIX_TIMELINE = "MixTimeline",
    MIX_TIMELINE_LAYER = "Layer",
    VOICE_TRACK_TIMELINE = "VoiceTrackTimeline",
    VOICE_OVER_TIMELINE = "VoiceOverTimeline",
    VOICE_TIMELINE_LAYER = "LayerControl",
    REPEAT_BUTTON = "RepeatButton",
    RADIO_BUTTON = "RadioButton",
    LABEL = "Label",
    MENU_BASE = "MenuBase",
    CONTEXT_MENU = "ContextMenu",
    MENU_FLYOUT = "MenuFlyout",
    MENU_FLYOUT_PRESENTER = "MenuFlyoutPresenter",
    FLYOUT = "Flyout",
    FLYOUT_BASE = "FlyoutBase",
    FLYOUT_PRESENTER = "FlyoutPresenter",
    POPUP_FLYOUT_BASE = "PopupFlyoutBase",
    POPUP_ROOT = "PopupRoot",
    TOOL_TIP = "ToolTip",
    ADORNER_LAYER = "AdornerLayer",
    LIGHT_DISMISS_OVERLAY_LAYER = "LightDismissOverlayLayer",
    SELECTABLE_TEXT_BLOCK = "SelectableTextBlock",
    CALENDAR = "Calendar",
    DATA_GRID = "DataGrid",
    DATA_GRID_COLUMN = "DataGridColumn",
    DATA_GRID_ROW = "DataGridRow",
    DATA_GRID_CELL = "DataGridCell",
    DATA_GRID_COLUMN_HEADER = "DataGridColumnHeader",
    DATA_GRID_COLUMN_HEADERS_PRESENTER = "DataGridColumnHeadersPresenter",
    DATA_GRID_ROWS_PRESENTER = "DataGridRowsPresenter",
    DATA_GRID_CELLS_PRESENTER = "DataGridCellsPresenter",
    CALENDAR_ITEM = "CalendarItem",
    CALENDAR_DAY_BUTTON = "CalendarDayButton",
    CALENDAR_BUTTON = "CalendarButton",
    HYPERLINK_BUTTON = "HyperlinkButton",
    DROP_DOWN_BUTTON = "DropDownButton",
}

known! { properties, PropertyId, NAMES:
    NAME = "StyledElement.Name",
    THEME = "StyledElement.Theme",
    DATA_CONTEXT = "StyledElement.DataContext",
    CLASSES = "StyledElement.Classes",
    RESOURCES = "StyledElement.Resources",
    STYLES = "StyledElement.Styles",
    BOUNDS = "Visual.Bounds",
    IS_VISIBLE = "Visual.IsVisible",
    OPACITY = "Visual.Opacity",
    CLIP_TO_BOUNDS = "Visual.ClipToBounds",
    CLIP = "Visual.Clip",
    RENDER_TRANSFORM = "Visual.RenderTransform",
    RENDER_TRANSFORM_ORIGIN = "Visual.RenderTransformOrigin",
    Z_INDEX = "Visual.ZIndex",
    WIDTH = "Layoutable.Width",
    HEIGHT = "Layoutable.Height",
    MIN_WIDTH = "Layoutable.MinWidth",
    MAX_WIDTH = "Layoutable.MaxWidth",
    MIN_HEIGHT = "Layoutable.MinHeight",
    MAX_HEIGHT = "Layoutable.MaxHeight",
    MARGIN = "Layoutable.Margin",
    HORIZONTAL_ALIGNMENT = "Layoutable.HorizontalAlignment",
    VERTICAL_ALIGNMENT = "Layoutable.VerticalAlignment",
    USE_LAYOUT_ROUNDING = "Layoutable.UseLayoutRounding",
    IS_ENABLED = "InputElement.IsEnabled",
    TEMPLATE = "TemplatedControl.Template",
    BACKGROUND = "Border.Background",
    BACKGROUND_SIZING = "Border.BackgroundSizing",
    BORDER_BRUSH = "Border.BorderBrush",
    BORDER_THICKNESS = "Border.BorderThickness",
    CORNER_RADIUS = "Border.CornerRadius",
    BOX_SHADOW = "Border.BoxShadow",
    PADDING = "Decorator.Padding",
    CHILD = "Decorator.Child",
    FONT_FAMILY = "TextElement.FontFamily",
    FONT_SIZE = "TextElement.FontSize",
    FONT_STYLE = "TextElement.FontStyle",
    FONT_WEIGHT = "TextElement.FontWeight",
    FOREGROUND = "TextElement.Foreground",
    TEXT = "TextBlock.Text",
    TEXT_ALIGNMENT = "TextBlock.TextAlignment",
    TEXT_WRAPPING = "TextBlock.TextWrapping",
    TEXT_TRIMMING = "TextBlock.TextTrimming",
    LINE_HEIGHT = "TextBlock.LineHeight",
    LINE_SPACING = "TextBlock.LineSpacing",
    LETTER_SPACING = "TextBlock.LetterSpacing",
    MAX_LINES = "TextBlock.MaxLines",
    INLINES = "TextBlock.Inlines",
    RUN_TEXT = "Run.Text",
    SPAN_INLINES = "Span.Inlines",
    CHILDREN = "Panel.Children",
    ORIENTATION = "StackPanel.Orientation",
    SPACING = "StackPanel.Spacing",
    GRID_ROW = "Grid.Row",
    GRID_COLUMN = "Grid.Column",
    GRID_ROW_SPAN = "Grid.RowSpan",
    GRID_COLUMN_SPAN = "Grid.ColumnSpan",
    GRID_IS_SHARED_SIZE_SCOPE = "Grid.IsSharedSizeScope",
    ROW_DEFINITIONS = "Grid.RowDefinitions",
    COLUMN_DEFINITIONS = "Grid.ColumnDefinitions",
    ROW_SPACING = "Grid.RowSpacing",
    COLUMN_SPACING = "Grid.ColumnSpacing",
    DOCK = "DockPanel.Dock",
    LAST_CHILD_FILL = "DockPanel.LastChildFill",
    DOCK_HORIZONTAL_SPACING = "DockPanel.HorizontalSpacing",
    DOCK_VERTICAL_SPACING = "DockPanel.VerticalSpacing",
    WRAP_ORIENTATION = "WrapPanel.Orientation",
    WRAP_ITEM_SPACING = "WrapPanel.ItemSpacing",
    WRAP_LINE_SPACING = "WrapPanel.LineSpacing",
    WRAP_ITEMS_ALIGNMENT = "WrapPanel.ItemsAlignment",
    WRAP_ITEM_WIDTH = "WrapPanel.ItemWidth",
    WRAP_ITEM_HEIGHT = "WrapPanel.ItemHeight",
    UNIFORM_ROWS = "UniformGrid.Rows",
    UNIFORM_COLUMNS = "UniformGrid.Columns",
    UNIFORM_FIRST_COLUMN = "UniformGrid.FirstColumn",
    UNIFORM_ROW_SPACING = "UniformGrid.RowSpacing",
    UNIFORM_COLUMN_SPACING = "UniformGrid.ColumnSpacing",
    CANVAS_LEFT = "Canvas.Left",
    CANVAS_TOP = "Canvas.Top",
    CANVAS_RIGHT = "Canvas.Right",
    CANVAS_BOTTOM = "Canvas.Bottom",
    CONTENT = "ContentControl.Content",
    CONTENT_TEMPLATE = "ContentControl.ContentTemplate",
    HORIZONTAL_CONTENT_ALIGNMENT = "ContentControl.HorizontalContentAlignment",
    VERTICAL_CONTENT_ALIGNMENT = "ContentControl.VerticalContentAlignment",
    RECOGNIZES_ACCESS_KEY = "ContentPresenter.RecognizesAccessKey",
    HEADER = "HeaderedContentControl.Header",
    HEADER_TEMPLATE = "HeaderedContentControl.HeaderTemplate",
    ITEMS_HEADER_TEMPLATE = "HeaderedItemsControl.HeaderTemplate",
    ITEMS = "ItemsControl.Items",
    ITEMS_SOURCE = "ItemsControl.ItemsSource",
    COMMAND = "Button.Command",
    COMMAND_PARAMETER = "Button.CommandParameter",
    WATERMARK = "TextBox.Watermark",
    USE_FLOATING_WATERMARK = "TextBox.UseFloatingWatermark",
    CALENDAR_FIRST_DAY = "Calendar.FirstDayOfWeek",
    CALENDAR_HIGHLIGHTS_TODAY = "Calendar.IsTodayHighlighted",
    CALENDAR_DISPLAY_MODE = "Calendar.DisplayMode",
    CALENDAR_SELECTED_DATE = "Calendar.SelectedDate",
    CALENDAR_DISPLAY_DATE = "Calendar.DisplayDate",
    DAY_TITLE_TEMPLATE = "CalendarItem.DayTitleTemplate",
    DATE_FIRST_DAY = "CalendarDatePicker.FirstDayOfWeek",
    DATE_DISPLAY_DATE = "CalendarDatePicker.DisplayDate",
    DATE_SELECTED_DATE = "CalendarDatePicker.SelectedDate",
    DATE_IS_OPEN = "CalendarDatePicker.IsDropDownOpen",
    DATE_TEXT = "CalendarDatePicker.Text",
    DATE_FORMAT = "CalendarDatePicker.SelectedDateFormat",
    CUSTOM_DATE_FORMAT = "CalendarDatePicker.CustomDateFormatString",
    TAB_STRIP_PLACEMENT = "TabControl.TabStripPlacement",
    TAB_ITEM_PLACEMENT = "TabItem.TabStripPlacement",
    ITEMS_PANEL = "ItemsControl.ItemsPanel",
    ITEM_TEMPLATE = "ItemsControl.ItemTemplate",
    ITEM_CONTAINER_THEME = "ItemsControl.ItemContainerTheme",
    SELECTED_INDEX = "SelectingItemsControl.SelectedIndex",
    SELECTED_ITEM = "SelectingItemsControl.SelectedItem",
    IS_SELECTED = "ListBoxItem.IsSelected",
    PLACEHOLDER_TEXT = "ComboBox.PlaceholderText",
    IS_DROP_DOWN_OPEN = "ComboBox.IsDropDownOpen",
    SELECTION_BOX_ITEM = "ComboBox.SelectionBoxItem",
    IS_CHECKED = "ToggleButton.IsChecked",
    MINIMUM = "RangeBase.Minimum",
    MAXIMUM = "RangeBase.Maximum",
    RANGE_VALUE = "RangeBase.Value",
    IS_DIRECTION_REVERSED = "Slider.IsDirectionReversed",
    TRACK_THUMB = "Track.Thumb",
    TRACK_INCREASE_BUTTON = "Track.IncreaseButton",
    TRACK_DECREASE_BUTTON = "Track.DecreaseButton",
    IS_INDETERMINATE = "ProgressBar.IsIndeterminate",
    PROGRESS_ORIENTATION = "ProgressBar.Orientation",
    RANGE_ORIENTATION = "ScrollBar.Orientation",
    SCROLL_BAR_VISIBILITY = "ScrollBar.Visibility",
    SCROLL_BAR_IS_EXPANDED = "ScrollBar.IsExpanded",
    VIEWPORT_SIZE = "ScrollBar.ViewportSize",
    HORIZONTAL_SCROLL_BAR_VISIBILITY = "ScrollViewer.HorizontalScrollBarVisibility",
    VERTICAL_SCROLL_BAR_VISIBILITY = "ScrollViewer.VerticalScrollBarVisibility",
    OFFSET = "ScrollViewer.Offset",
    CAN_HORIZONTALLY_SCROLL = "ScrollContentPresenter.CanHorizontallyScroll",
    CAN_VERTICALLY_SCROLL = "ScrollContentPresenter.CanVerticallyScroll",
    NUMBER_VALUE = "NumericUpDown.Value",
    NUMBER_MINIMUM = "NumericUpDown.Minimum",
    NUMBER_MAXIMUM = "NumericUpDown.Maximum",
    NUMBER_INCREMENT = "NumericUpDown.Increment",
    NUMBER_IS_READ_ONLY = "NumericUpDown.IsReadOnly",
    ALLOW_SPIN = "ButtonSpinner.AllowSpin",
    VALID_SPIN_DIRECTION = "Spinner.ValidSpinDirection",
    NUMBER_TEXT = "NumericUpDown.Text",
    NUMBER_FORMAT = "NumericUpDown.FormatString",
    ACCEPTS_RETURN = "TextBox.AcceptsReturn",
    PASSWORD_CHAR = "TextPresenter.PasswordChar",
    REVEAL_PASSWORD = "TextPresenter.RevealPassword",
    PREEDIT_TEXT = "TextPresenter.PreeditText",
    PRESENTER_SELECTION_BRUSH = "TextPresenter.SelectionBrush",
    PRESENTER_SELECTION_FOREGROUND = "TextPresenter.SelectionForegroundBrush",
    PRESENTER_CARET_BRUSH = "TextPresenter.CaretBrush",
    TEXT_BOX_PASSWORD_CHAR = "TextBox.PasswordChar",
    TEXT_BOX_REVEAL_PASSWORD = "TextBox.RevealPassword",
    SELECTION_BRUSH = "TextBox.SelectionBrush",
    SELECTION_FOREGROUND = "TextBox.SelectionForegroundBrush",
    CARET_INDEX = "TextBox.CaretIndex",
    CARET_BLINK_INTERVAL = "TextBox.CaretBlinkInterval",
    SELECTION_START = "TextBox.SelectionStart",
    SELECTION_END = "TextBox.SelectionEnd",
    IS_READ_ONLY = "TextBox.IsReadOnly",
    ACCEPTS_TAB = "TextBox.AcceptsTab",
    MAX_LENGTH = "TextBox.MaxLength",
    IS_UNDO_ENABLED = "TextBox.IsUndoEnabled",
    UNDO_LIMIT = "TextBox.UndoLimit",
    CLEAR_SELECTION_ON_LOST_FOCUS = "TextBox.ClearSelectionOnLostFocus",
    IS_EXPANDED = "Expander.IsExpanded",
    SCROLL_VIEWER_ALLOW_AUTO_HIDE = "ScrollViewer.AllowAutoHide",
    SCROLL_BAR_ALLOW_AUTO_HIDE = "ScrollBar.AllowAutoHide",
    EXPAND_DIRECTION = "Expander.ExpandDirection",
    SHAPE_FILL = "Shape.Fill",
    SHAPE_STRETCH = "Shape.Stretch",
    SHAPE_STROKE = "Shape.Stroke",
    SHAPE_STROKE_THICKNESS = "Shape.StrokeThickness",
    SHAPE_LINE_CAP = "Shape.StrokeLineCap",
    SHAPE_LINE_JOIN = "Shape.StrokeJoin",
    SHAPE_MITER_LIMIT = "Shape.StrokeMiterLimit",
    PATH_DATA = "Path.Data",
    PATH_ICON_DATA = "PathIcon.Data",
    RECTANGLE_RADIUS_X = "Rectangle.RadiusX",
    RECTANGLE_RADIUS_Y = "Rectangle.RadiusY",
    LINE_START = "Line.StartPoint",
    LINE_END = "Line.EndPoint",
    VIEWBOX_STRETCH = "Viewbox.Stretch",
    VIEWBOX_STRETCH_DIRECTION = "Viewbox.StretchDirection",
    LAYOUT_TRANSFORM = "LayoutTransformControl.LayoutTransform",
    TICK_FILL = "TickBar.Fill",
    TICK_FREQUENCY = "TickBar.TickFrequency",
    TICK_PLACEMENT = "TickBar.Placement",
    TICK_ORIENTATION = "TickBar.Orientation",
    TICK_RESERVED_SPACE = "TickBar.ReservedSpace",
    TICK_IS_DIRECTION_REVERSED = "TickBar.IsDirectionReversed",
    TICK_MINIMUM = "TickBar.Minimum",
    TICK_MAXIMUM = "TickBar.Maximum",
    POPUP_CHILD = "Popup.Child",
    IS_OPEN = "Popup.IsOpen",
    SIZE_TO_CONTENT = "Window.SizeToContent",
    ICON_DATA = "Icon.Data",
    PEAKS = "Waveform.Peaks",
    CUE_OUT_MS = "Waveform.CueOutMs",
    SELECTION_BOX_ITEM_TEMPLATE = "ComboBox.SelectionBoxItemTemplate",
    ICON_KEY = "Icon.Key",
    ICON_STROKE_THICKNESS = "Icon.StrokeThickness",
    PILL_TONE = "Pill.Tone",
    PILL_SOLID = "Pill.Solid",
    PILL_SEVERITY = "Pill.Severity",
    BIG_TIME_TONE = "BigTime.Tone",
    SKELETON_CORNER_RADIUS = "Skeleton.CornerRadius",
    FIT_MAX_FONT_SIZE = "FitTextBlock.MaxFontSize",
    FIT_MIN_FONT_SIZE = "FitTextBlock.MinFontSize",
    IS_HIT_TEST_VISIBLE = "InputElement.IsHitTestVisible",
    FOCUSABLE = "InputElement.Focusable",
    IS_TAB_STOP = "InputElement.IsTabStop",
    TAB_INDEX = "InputElement.TabIndex",
    CURSOR = "InputElement.Cursor",
    TAB_NAVIGATION = "KeyboardNavigation.TabNavigation",
    TAB_ONCE_ACTIVE_ELEMENT = "KeyboardNavigation.TabOnceActiveElement",
    FOCUS_ADORNER = "Control.FocusAdorner",
    DEFAULT_FOCUS_ADORNER = "AdornerLayer.DefaultFocusAdorner",
    ADORNED_ELEMENT = "AdornerLayer.AdornedElement",
    CONTEXT_MENU = "Control.ContextMenu",
    CONTEXT_FLYOUT = "Control.ContextFlyout",
    SHOW_ACCESS_KEY = "AccessText.ShowAccessKey",
    CLICK_MODE = "Button.ClickMode",
    IS_DEFAULT = "Button.IsDefault",
    IS_CANCEL = "Button.IsCancel",
    BUTTON_FLYOUT = "Button.Flyout",
    REPEAT_DELAY = "RepeatButton.Delay",
    REPEAT_INTERVAL = "RepeatButton.Interval",
    IS_THREE_STATE = "ToggleButton.IsThreeState",
    GROUP_NAME = "RadioButton.GroupName",
    POPUP_PLACEMENT = "Popup.Placement",
    POPUP_PLACEMENT_TARGET = "Popup.PlacementTarget",
    POPUP_PLACEMENT_RECT = "Popup.PlacementRect",
    POPUP_ANCHOR = "Popup.PlacementAnchor",
    POPUP_GRAVITY = "Popup.PlacementGravity",
    POPUP_ADJUSTMENT = "Popup.PlacementConstraintAdjustment",
    POPUP_HORIZONTAL_OFFSET = "Popup.HorizontalOffset",
    POPUP_VERTICAL_OFFSET = "Popup.VerticalOffset",
    POPUP_LIGHT_DISMISS = "Popup.IsLightDismissEnabled",
    POPUP_PASS_THROUGH = "Popup.OverlayDismissEventPassThrough",
    IS_TEMPLATE_FOCUS_TARGET = "TemplatedControl.IsTemplateFocusTarget",
    IS_CLIP_ENABLED = "AdornerLayer.IsClipEnabled",
    TRANSITIONS = "Animatable.Transitions",
    TOOL_TIP = "ToolTip.Tip",
    TOOL_TIP_PLACEMENT = "ToolTip.Placement",
    TOOL_TIP_HORIZONTAL_OFFSET = "ToolTip.HorizontalOffset",
    TOOL_TIP_VERTICAL_OFFSET = "ToolTip.VerticalOffset",
    TOOL_TIP_SHOW_DELAY = "ToolTip.ShowDelay",
    TAG = "Control.Tag",
    ALLOW_DROP = "DragDrop.AllowDrop",
    TOOL_TIP_SHOW_ON_DISABLED = "ToolTip.ShowOnDisabled",
    IS_SUB_MENU_OPEN = "MenuItem.IsSubMenuOpen",
    MENU_TOGGLE_TYPE = "MenuItem.ToggleType",
    MENU_IS_CHECKED = "MenuItem.IsChecked",
    MENU_ICON = "MenuItem.Icon",
    INPUT_GESTURE = "MenuItem.InputGesture",
    STAYS_OPEN_ON_CLICK = "MenuItem.StaysOpenOnClick",
    FLYOUT_ITEMS = "MenuFlyout.Items",
    SELECTED_ITEMS = "ListBox.SelectedItems",
    SELECTION_MODE = "ListBox.SelectionMode",
    GRID_ITEMS_SOURCE = "DataGrid.ItemsSource",
    GRID_SELECTED_INDEX = "DataGrid.SelectedIndex",
    GRID_SELECTED_ITEM = "DataGrid.SelectedItem",
    GRID_SELECTION_MODE = "DataGrid.SelectionMode",
    GRID_ROW_HEIGHT = "DataGrid.RowHeight",
    GRID_COLUMNS = "DataGrid.Columns",
    GRID_CAN_REORDER_COLUMNS = "DataGrid.CanUserReorderColumns",
    GRID_CAN_RESIZE_COLUMNS = "DataGrid.CanUserResizeColumns",
    GRID_CAN_SORT_COLUMNS = "DataGrid.CanUserSortColumns",
    GRID_MIN_COLUMN_WIDTH = "DataGrid.MinColumnWidth",
    GRID_MAX_COLUMN_WIDTH = "DataGrid.MaxColumnWidth",
    GRID_DROP_INDICATOR_TEMPLATE = "DataGrid.DropLocationIndicatorTemplate",
    GRID_HORIZONTAL_BAR = "DataGrid.HorizontalScrollBarVisibility",
    GRID_VERTICAL_BAR = "DataGrid.VerticalScrollBarVisibility",
    COLUMN_HEADER = "DataGridColumn.Header",
    COLUMN_WIDTH = "DataGridColumn.Width",
    COLUMN_MIN_WIDTH = "DataGridColumn.MinWidth",
    COLUMN_MAX_WIDTH = "DataGridColumn.MaxWidth",
    COLUMN_CAN_RESIZE = "DataGridColumn.CanUserResize",
    COLUMN_CAN_SORT = "DataGridColumn.CanUserSort",
    COLUMN_SORT_MEMBER = "DataGridColumn.SortMemberPath",
    COLUMN_CAN_REORDER = "DataGridColumn.CanUserReorder",
    COLUMN_DISPLAY_INDEX = "DataGridColumn.DisplayIndex",
    COLUMN_TAG = "DataGridColumn.Tag",
    COLUMN_CELL_TEMPLATE = "DataGridTemplateColumn.CellTemplate",
    HEADER_SEPARATORS_VISIBLE = "DataGridColumnHeader.AreSeparatorsVisible",
    WRAP_SELECTION = "SelectingItemsControl.WrapSelection",
    IS_TEXT_SEARCH_ENABLED = "SelectingItemsControl.IsTextSearchEnabled",
    AUTO_SCROLL_TO_SELECTED_ITEM = "SelectingItemsControl.AutoScrollToSelectedItem",
    BRING_INTO_VIEW_ON_FOCUS_CHANGE = "ScrollViewer.BringIntoViewOnFocusChange",
    SMALL_CHANGE = "RangeBase.SmallChange",
    LARGE_CHANGE = "RangeBase.LargeChange",
    SCROLL_BAR_SHOW_DELAY = "ScrollBar.ShowDelay",
    SCROLL_BAR_HIDE_DELAY = "ScrollBar.HideDelay",
    TICKS = "Slider.Ticks",
    IS_SNAP_TO_TICK_ENABLED = "Slider.IsSnapToTickEnabled",
    SLIDER_TICK_FREQUENCY = "Slider.TickFrequency",
    WINDOW_TITLE = "Window.Title",
    WINDOW_STATE = "Window.WindowState",
    WINDOW_STARTUP_LOCATION = "Window.WindowStartupLocation",
    WINDOW_EXTENDS_CLIENT_AREA = "Window.ExtendClientAreaToDecorationsHint",
    WINDOW_TITLE_BAR_HEIGHT = "Window.ExtendClientAreaTitleBarHeightHint",
    WINDOW_IS_EXTENDED = "Window.IsExtendedIntoWindowDecorations",
    WINDOW_DECORATION_MARGIN = "Window.WindowDecorationMargin",
    WINDOW_OFF_SCREEN_MARGIN = "Window.OffScreenMargin",
    WINDOW_CAN_RESIZE = "Window.CanResize",
    WINDOW_CAN_MINIMIZE = "Window.CanMinimize",
    WINDOW_CAN_MAXIMIZE = "Window.CanMaximize",
}

impl Registry {
    /// Les types d'Avalonia et ceux de l'application.
    pub fn new() -> Result<Self, RegistryError> {
        let mut loader = Loader::default();
        loader.reserve();
        loader.read(AVALONIA)?;
        loader.read(APPLICATION)?;
        loader.finish()
    }

    pub fn property(&self, id: PropertyId) -> &PropertyInfo {
        &self.properties[usize::from(id.0)]
    }

    pub fn type_info(&self, id: TypeId) -> &TypeInfo {
        &self.types[id.index()]
    }

    /// Type d'un espace de noms .NET precis.
    pub fn find_exact_type(&self, namespace: &str, name: &str) -> Option<TypeId> {
        let found = self.by_name.get(name)?.iter().copied();
        found.into_iter().find(|id| &*self.type_info(*id).namespace == namespace)
    }

    /// Type d'un nom XAML. L'espace de noms ne sert qu'a departager deux homonymes.
    pub fn find_type(&self, namespace: &str, name: &str) -> Option<TypeId> {
        let found = self.by_name.get(name)?;
        let namespace = namespace
            .strip_prefix("using:")
            .or_else(|| namespace.strip_prefix("clr-namespace:"))
            .map(|n| n.split(';').next().unwrap_or(n));
        found
            .iter()
            .copied()
            .find(|id| Some(&*self.type_info(*id).namespace) == namespace)
            .or_else(|| found.first().copied())
    }

    /// Enumeration, par son nom : une ressource `<HorizontalAlignment>` en est une valeur.
    pub fn enumeration(&self, name: &str) -> Option<Rc<EnumTable>> {
        self.enums.get(name).cloned()
    }

    /// Le type et ses parents, du plus precis au plus general.
    pub fn ancestry(&self, id: TypeId) -> impl Iterator<Item = TypeId> + '_ {
        std::iter::successors(Some(id), |id| self.type_info(*id).base)
    }

    pub fn is_a(&self, id: TypeId, base: TypeId) -> bool {
        self.ancestry(id).any(|t| t == base)
    }

    /// Propriete d'un type ou d'un de ses parents, par son nom.
    pub fn find_property(&self, id: TypeId, name: &str) -> Option<PropertyId> {
        self.ancestry(id).find_map(|t| self.type_info(t).members.get(name).copied())
    }

    /// Vrai si le nom est celui d'un evenement (`Click`, `Tapped`) du type.
    pub fn is_event(&self, id: TypeId, name: &str) -> bool {
        self.ancestry(id).any(|t| self.type_info(t).events.iter().any(|e| &**e == name))
    }

    /// Vrai si une liaison sans `Mode` ecrit aussi dans sa source.
    pub fn is_two_way(&self, id: TypeId, property: PropertyId) -> bool {
        self.property(property).is_two_way || self.ancestry(id).any(|t| self.type_info(t).two_way.contains(&property))
    }

    /// Valeur par defaut d'une propriete pour un type.
    pub fn default_value(&self, id: TypeId, property: PropertyId) -> &Value {
        self.ancestry(id)
            .find_map(|t| self.type_info(t).defaults.get(&property))
            .unwrap_or(&self.property(property).default)
    }
}

/// Lecture du catalogue.
#[derive(Default)]
struct Loader {
    properties: Vec<Option<PropertyInfo>>,
    types: Vec<Option<TypeInfo>>,
    type_ids: HashMap<String, Vec<TypeId>>,
    enums: HashMap<String, Rc<EnumTable>>,
    /// Numero d'une propriete deja connue, par proprietaire et nom.
    known: HashMap<(String, String), PropertyId>,
}

impl Loader {
    /// Donne aux types et proprietes nommes dans le code les premiers numeros.
    fn reserve(&mut self) {
        for (i, name) in types::NAMES.iter().enumerate() {
            self.types.push(None);
            self.type_ids.entry((*name).to_owned()).or_default().push(TypeId(i as u16));
        }
        for _ in properties::NAMES {
            self.properties.push(None);
        }
    }

    fn read(&mut self, catalogue: &str) -> Result<(), RegistryError> {
        // Le catalogue numerote ses proprietes a partir de zero ; les membres des types les citent par ce numero.
        let mut raw: Vec<PropertyInfo> = Vec::new();
        let mut members: Vec<(usize, &str, &str)> = Vec::new();
        for (index, line) in catalogue.lines().enumerate() {
            let error = |message: &str| RegistryError {
                line: index + 1,
                message: format!("{message} : {line}"),
            };
            let fields: Vec<&str> = line.split(' ').collect();
            match fields[..] {
                ["enum", name, values] => {
                    let values = values
                        .split(',')
                        .map(|v| {
                            v.split_once('=')
                                .and_then(|(n, v)| Some((n.to_owned(), v.parse::<i64>().ok()? as i32)))
                        })
                        .collect::<Option<_>>()
                        .ok_or_else(|| error("énumération illisible"))?;
                    let name = name.to_owned();
                    self.enums.insert(name.clone(), Rc::new(EnumTable { name, values }));
                }
                ["property", _, owner, name, kind, flags, default] => {
                    let flags: u8 = flags.parse().map_err(|_| error("drapeaux illisibles"))?;
                    let kind = self.kind(kind);
                    let default = default_value(&kind, default).ok_or_else(|| error("valeur par défaut illisible"))?;
                    raw.push(PropertyInfo {
                        owner: owner.into(),
                        name: name.into(),
                        kind,
                        inherits: flags & 1 != 0,
                        is_two_way: flags & 2 != 0,
                        can_slide: SLIDING.contains(&name),
                        default,
                    });
                }
                ["type", namespace, name, _, _, content, list] => {
                    let id = self.type_id(name);
                    self.types[id.index()] = Some(TypeInfo {
                        namespace: namespace.into(),
                        name: name.into(),
                        base: None,
                        style_key: id,
                        content: (content != "-").then(|| content.into()),
                        members: HashMap::new(),
                        events: Vec::new(),
                        defaults: HashMap::new(),
                        two_way: Vec::new(),
                    });
                    if list != "-" {
                        members.push((index, name, list));
                    }
                }
                ["events" | "default" | "twoway", ..] => {}
                _ => return Err(error("ligne inconnue")),
            }
        }
        let numbers = self.assign(raw, &members);
        self.link(catalogue, &numbers)
    }

    /// Donne un numero definitif a chaque propriete du catalogue, et remplit les membres des types.
    fn assign(&mut self, raw: Vec<PropertyInfo>, members: &[(usize, &str, &str)]) -> Vec<PropertyId> {
        let mut wanted: HashMap<usize, usize> = HashMap::new();
        for (_, owner, list) in members {
            for (name, number) in list.split(',').filter_map(|m| m.split_once('=')) {
                let full = format!("{owner}.{name}");
                if let (Some(position), Ok(number)) = (properties::NAMES.iter().position(|n| *n == full), number.parse()) {
                    wanted.insert(number, position);
                }
            }
        }
        let mut numbers = Vec::with_capacity(raw.len());
        for (number, info) in raw.into_iter().enumerate() {
            let key = (info.owner.to_string(), info.name.to_string());
            let id = self.known.get(&key).copied().unwrap_or_else(|| {
                let position = wanted.get(&number).copied().unwrap_or(self.properties.len());
                if position == self.properties.len() {
                    self.properties.push(None);
                }
                PropertyId(position as u16)
            });
            self.known.insert(key, id);
            if self.properties[usize::from(id.0)].is_none() {
                self.properties[usize::from(id.0)] = Some(info);
            }
            numbers.push(id);
        }
        for (_, owner, list) in members {
            let id = self.type_id(owner);
            let Some(info) = self.types[id.index()].as_mut() else { continue };
            for (name, number) in list.split(',').filter_map(|m| m.split_once('=')) {
                if let Some(property) = number.parse().ok().and_then(|n: usize| numbers.get(n)) {
                    info.members.insert(name.into(), *property);
                }
            }
        }
        numbers
    }

    /// Relie les types a leur parent et a leur cle de style ; range evenements et valeurs par defaut propres a un type.
    fn link(&mut self, catalogue: &str, numbers: &[PropertyId]) -> Result<(), RegistryError> {
        for (index, line) in catalogue.lines().enumerate() {
            let error = |message: &str| RegistryError {
                line: index + 1,
                message: format!("{message} : {line}"),
            };
            let fields: Vec<&str> = line.split(' ').collect();
            match fields[..] {
                ["type", _, name, base, style_key, ..] => {
                    let base = self.type_ids.get(base).and_then(|ids| ids.first().copied());
                    let id = self.type_id(name);
                    let style_key = self.type_id(style_key);
                    if let Some(info) = self.types[id.index()].as_mut() {
                        info.base = base.filter(|b| *b != id);
                        info.style_key = style_key;
                    }
                }
                ["events", name, events] => {
                    let id = self.type_id(name);
                    if let Some(info) = self.types[id.index()].as_mut() {
                        info.events = events.split(',').map(Into::into).collect();
                    }
                }
                ["twoway", name, number] => {
                    let id = self.type_id(name);
                    let property = number.parse().ok().and_then(|n: usize| numbers.get(n).copied());
                    let property = property.ok_or_else(|| error("propriété inconnue"))?;
                    if let Some(info) = self.types[id.index()].as_mut() {
                        info.two_way.push(property);
                    }
                }
                ["default", name, number, value] => {
                    let id = self.type_id(name);
                    let property = match number.split_once('.') {
                        // Une propriete attachee que rien ne range dans ce catalogue (accessibilite, tabulation) ne sert pas ici.
                        Some((owner, name)) => match self.known.get(&(owner.to_owned(), name.to_owned())) {
                            Some(property) => Some(*property),
                            None => continue,
                        },
                        None => number.parse().ok().and_then(|n: usize| numbers.get(n).copied()),
                    };
                    let property = property.ok_or_else(|| error("propriété inconnue"))?;
                    let kind = self.properties[usize::from(property.0)].as_ref().map(|p| p.kind.clone());
                    let value = kind
                        .and_then(|kind| default_value(&kind, value))
                        .ok_or_else(|| error("valeur par défaut illisible"))?;
                    if let Some(info) = self.types[id.index()].as_mut() {
                        info.defaults.insert(property, value);
                    }
                }
                _ => {}
            }
        }
        Ok(())
    }

    fn type_id(&mut self, name: &str) -> TypeId {
        if let Some(id) = self.type_ids.get(name).and_then(|ids| ids.first()) {
            return *id;
        }
        let id = TypeId(self.types.len() as u16);
        self.types.push(None);
        self.type_ids.entry(name.to_owned()).or_default().push(id);
        id
    }

    fn kind(&self, name: &str) -> Kind {
        match name {
            "Boolean" => Kind::Bool,
            "Int32" | "Int64" | "UInt32" => Kind::Int,
            "Double" | "Decimal" | "Single" => Kind::Double,
            "String" | "FontFamily" | "Char" => Kind::Text,
            "Thickness" => Kind::Thickness,
            "CornerRadius" => Kind::CornerRadius,
            "Color" => Kind::Color,
            "IBrush" | "SolidColorBrush" => Kind::Brush,
            "BoxShadows" => Kind::BoxShadows,
            "Geometry" => Kind::Geometry,
            "GridLength" | "DataGridLength" => Kind::GridLength,
            "ColumnDefinitions" | "RowDefinitions" => Kind::GridDefinitions,
            "Point" | "Vector" => Kind::Point,
            "RelativePoint" => Kind::RelativePoint,
            "ITransform" | "Transform" => Kind::Transform,
            "TimeSpan" => Kind::Time,
            "Control" | "Thumb" | "Button" => Kind::Element,
            "Controls" | "InlineCollection" | "ItemCollection" => Kind::Elements,
            "IControlTemplate" | "IDataTemplate" | "ITemplate<Panel>" | "ITemplate<Control>" => Kind::Template,
            "ControlTheme" => Kind::Theme,
            "TextTrimming" => Kind::Enum(Rc::new((&crate::value::enums::TextTrimming::INFO).into())),
            name => name
                .strip_prefix("enum:")
                .and_then(|name| self.enums.get(name))
                .map_or(Kind::Any, |table| Kind::Enum(table.clone())),
        }
    }

    fn finish(self) -> Result<Registry, RegistryError> {
        let missing = |name: &str| RegistryError {
            line: 0,
            message: format!("{name} est absent du catalogue"),
        };
        let mut types = Vec::with_capacity(self.types.len());
        for (i, info) in self.types.into_iter().enumerate() {
            let name = types::NAMES.get(i).copied().unwrap_or("un type cité");
            types.push(info.ok_or_else(|| missing(name))?);
        }
        let mut properties = Vec::with_capacity(self.properties.len());
        for (i, info) in self.properties.into_iter().enumerate() {
            let name = properties::NAMES.get(i).copied().unwrap_or("une propriété citée");
            properties.push(info.ok_or_else(|| missing(name))?);
        }
        Ok(Registry {
            properties,
            types,
            by_name: self.type_ids.into_iter().map(|(name, ids)| (name.into(), ids)).collect(),
            enums: self.enums,
        })
    }
}

fn default_value(kind: &Kind, text: &str) -> Option<Value> {
    match text {
        "null" | "?" => Some(Value::Null),
        "\"\"" => Some(Value::text("")),
        text => kind.parse(text).ok(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_catalogue_describes_avalonia_and_the_application() {
        let registry = Registry::new().unwrap();
        let button = registry.find_type("https://github.com/avaloniaui", "Button").unwrap();
        assert_eq!(button, types::BUTTON);
        assert!(registry.is_a(button, types::CONTENT_CONTROL));
        assert_eq!(registry.find_property(button, "FontSize"), Some(properties::FONT_SIZE));
        assert_eq!(registry.find_property(types::GRID, "Row"), Some(properties::GRID_ROW));
        assert_eq!(
            registry.default_value(types::TEXT_BLOCK, properties::CLIP_TO_BOUNDS),
            &Value::Bool(true)
        );
        assert_eq!(
            registry.default_value(types::BORDER, properties::CLIP_TO_BOUNDS),
            &Value::Bool(false)
        );
        assert!(registry.is_event(button, "Click") && registry.is_event(button, "Tapped"));
        assert_eq!(registry.type_info(types::FIT_TEXT_BLOCK).style_key, types::TEXT_BLOCK);
        assert_eq!(registry.find_property(types::ICON, "Foreground"), Some(properties::FOREGROUND));
        assert!(registry.find_type("", "Bouton").is_none());
    }
}
