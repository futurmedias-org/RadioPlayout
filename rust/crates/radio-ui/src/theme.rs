//! Le theme Fluent d'Avalonia, inclus tel quel dans le programme (`theme/fluent`, licence MIT).

const PREFIX: &str = "avares://Avalonia.Themes.Fluent/";

macro_rules! files {
    ($($name:literal,)*) => {
        &[$(($name, include_bytes!(concat!("../theme/fluent/", $name)))),*]
    };
}

const FILES: &[(&str, &[u8])] = files! {
    "Accents/BaseColorsPalette.xaml",
    "Accents/BaseResources.xaml",
    "Accents/FluentControlResources.xaml",
    "Controls/AdornerLayer.xaml",
    "Controls/AutoCompleteBox.xaml",
    "Controls/Button.xaml",
    "Controls/ButtonSpinner.xaml",
    "Controls/Calendar.xaml",
    "Controls/CalendarButton.xaml",
    "Controls/CalendarDatePicker.xaml",
    "Controls/CalendarDayButton.xaml",
    "Controls/CalendarItem.xaml",
    "Controls/CaptionButtons.xaml",
    "Controls/Carousel.xaml",
    "Controls/CheckBox.xaml",
    "Controls/ComboBox.xaml",
    "Controls/ComboBoxItem.xaml",
    "Controls/ContextMenu.xaml",
    "Controls/DataValidationErrors.xaml",
    "Controls/DatePicker.xaml",
    "Controls/DateTimePickerShared.xaml",
    "Controls/DropDownButton.xaml",
    "Controls/EmbeddableControlRoot.xaml",
    "Controls/Expander.xaml",
    "Controls/FluentControls.xaml",
    "Controls/FlyoutPresenter.xaml",
    "Controls/GridSplitter.xaml",
    "Controls/HeaderedContentControl.xaml",
    "Controls/HyperlinkButton.xaml",
    "Controls/ItemsControl.xaml",
    "Controls/Label.xaml",
    "Controls/ListBox.xaml",
    "Controls/ListBoxItem.xaml",
    "Controls/ManagedFileChooser.xaml",
    "Controls/Menu.xaml",
    "Controls/MenuFlyoutPresenter.xaml",
    "Controls/MenuItem.xaml",
    "Controls/MenuScrollViewer.xaml",
    "Controls/NotificationCard.xaml",
    "Controls/NumericUpDown.xaml",
    "Controls/OverlayPopupHost.xaml",
    "Controls/PathIcon.xaml",
    "Controls/PopupRoot.xaml",
    "Controls/ProgressBar.xaml",
    "Controls/RadioButton.xaml",
    "Controls/RefreshContainer.xaml",
    "Controls/RefreshVisualizer.xaml",
    "Controls/RepeatButton.xaml",
    "Controls/ScrollBar.xaml",
    "Controls/ScrollViewer.xaml",
    "Controls/SelectableTextBlock.xaml",
    "Controls/Separator.xaml",
    "Controls/Slider.xaml",
    "Controls/SplitButton.xaml",
    "Controls/SplitView.xaml",
    "Controls/TabControl.xaml",
    "Controls/TabItem.xaml",
    "Controls/TabStrip.xaml",
    "Controls/TabStripItem.xaml",
    "Controls/TextBox.xaml",
    "Controls/TextSelectionHandle.xaml",
    "Controls/ThemeVariantScope.xaml",
    "Controls/TimePicker.xaml",
    "Controls/TitleBar.xaml",
    "Controls/ToggleButton.xaml",
    "Controls/ToggleSwitch.xaml",
    "Controls/ToolTip.xaml",
    "Controls/TransitioningContentControl.xaml",
    "Controls/TreeView.xaml",
    "Controls/TreeViewItem.xaml",
    "Controls/Window.xaml",
    "Controls/WindowNotificationManager.xaml",
    "DensityStyles/Compact.xaml",
    "FluentTheme.xaml",
    "Strings/InvariantResources.xaml",
};

/// Gabarit par defaut des `ContentControl`, que le code d'Avalonia construit sans fichier.
pub const CONTENT_CONTROL: &str = "avares://Avalonia.Controls/ContentControl.xaml";

/// Theme de la grille de donnees, un paquet a part d'Avalonia (`theme/datagrid`, licence MIT).
const DATA_GRID: &str = "avares://Avalonia.Controls.DataGrid/Themes/Fluent.xaml";

/// Contenu d'un fichier du theme, par son adresse `avares://`.
pub fn load(uri: &str) -> Option<&'static [u8]> {
    if uri == CONTENT_CONTROL {
        return Some(include_bytes!("../theme/ContentControl.xaml"));
    }
    if uri == DATA_GRID {
        return Some(include_bytes!("../theme/datagrid/Fluent.xaml"));
    }
    let path = uri.strip_prefix(PREFIX)?;
    FILES.iter().find(|(name, _)| *name == path).map(|(_, bytes)| *bytes)
}
