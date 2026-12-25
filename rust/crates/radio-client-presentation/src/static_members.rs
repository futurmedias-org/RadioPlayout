//! Membres statiques du client C# que les vues citent (`{x:Static contracts:TotpGuide.Step1Title}`). Le client les donne a `Ui::set_member` avant de charger
//! ses vues ; un ecran qui arrive ajoute ici les siens.

use radio_contracts::totp_guide as totp;
use radio_ui::{
    instruments::VoiceTrackHandle,
    model::{Data, ToValue},
    value::Value,
};

use crate::{
    help::licenses,
    view_models::{
        ClockBranchViewModel, ClockEditorViewModel, ConnectModeOption, FadeChoice, LogEntryViewModel, LogHourViewModel, MediaDetailSection,
        PlayoutMode,
        console_settings_view_model::{
            ConsoleActionOption, ConsoleDriverOption, ConsoleFramingOption, ConsoleModeOption, ConsoleReleaseOption, ConsoleTriggerOption,
        },
        settings_view_model::AudioApiOption,
    },
};

pub fn static_members() -> Vec<(&'static str, Value)> {
    let text = |name, text| (name, Value::text(text));
    let modes = ConnectModeOption::all().map(|mode| Value::Data(Data::new(mode)));
    vec![
        ("PlayoutMode.Auto", PlayoutMode::Auto.to_value()),
        ("PlayoutMode.Assist", PlayoutMode::Assist.to_value()),
        ("PlayoutMode.Live", PlayoutMode::Live.to_value()),
        ("ConnectViewModel.Modes", Value::List(modes.into())),
        ("MediaDetailSection.General", MediaDetailSection::General.to_value()),
        ("MediaDetailSection.Playback", MediaDetailSection::Playback.to_value()),
        ("MediaDetailSection.Scheduling", MediaDetailSection::Scheduling.to_value()),
        ("MediaDetailSection.File", MediaDetailSection::File.to_value()),
        ("MediaDetailSection.History", MediaDetailSection::History.to_value()),
        ("ClockEditorViewModel.PreviewDays", ClockEditorViewModel::preview_days().to_value()),
        (
            "ClockEditorViewModel.PreviewHours",
            ClockEditorViewModel::preview_hours().to_value(),
        ),
        text("ClockBranchViewModel.NoDayText", ClockBranchViewModel::NO_DAY_TEXT),
        text("ClockBranchViewModel.EmptyRangeText", ClockBranchViewModel::EMPTY_RANGE_TEXT),
        ("LogHourViewModel.FreeLabel", LogHourViewModel::free_label().to_value()),
        text("LogHourViewModel.LogChangedLabel", LogHourViewModel::LOG_CHANGED_LABEL),
        text("LogEntryViewModel.EmptySlotChip", LogEntryViewModel::EMPTY_SLOT_CHIP),
        ("VoiceTrackHandle.Voice", VoiceTrackHandle::Voice.to_value()),
        ("VoiceTrackHandle.Next", VoiceTrackHandle::Next.to_value()),
        ("HelpScreenViewModel.Licenses", licenses().to_value()),
        ("BusSettingsViewModel.ApiOptions", AudioApiOption::all().to_value()),
        ("ConsoleSettingsViewModel.Drivers", ConsoleDriverOption::all().to_value()),
        ("ConsoleSettingsViewModel.Framings", ConsoleFramingOption::all().to_value()),
        ("ConsoleSettingsViewModel.Triggers", ConsoleTriggerOption::all().to_value()),
        ("ConsoleSettingsViewModel.Actions", ConsoleActionOption::all().to_value()),
        ("ConsoleSettingsViewModel.Modes", ConsoleModeOption::all().to_value()),
        ("ConsoleSettingsViewModel.Releases", ConsoleReleaseOption::all().to_value()),
        ("CueSteps.GainUp", Value::Double(0.5)),
        ("CueSteps.GainDown", Value::Double(-0.5)),
        ("MixSteps.MinusSecond", Value::Int(-1000)),
        ("MixSteps.MinusTenth", Value::Int(-100)),
        ("MixSteps.MinusHundredth", Value::Int(-10)),
        ("MixSteps.PlusHundredth", Value::Int(10)),
        ("MixSteps.PlusTenth", Value::Int(100)),
        ("MixSteps.PlusSecond", Value::Int(1000)),
        ("CueSteps.FadeChoices", FadeChoice::all().to_value()),
        text("TotpGuide.Step1Title", totp::STEP1_TITLE),
        text("TotpGuide.Step1Text", totp::STEP1_TEXT),
        text("TotpGuide.Step2Title", totp::STEP2_TITLE),
        text("TotpGuide.Step2Text", totp::STEP2_TEXT),
        text("TotpGuide.Step2ManualLabel", totp::STEP2_MANUAL_LABEL),
        text("TotpGuide.Step2ManualHint", totp::STEP2_MANUAL_HINT),
        text("TotpGuide.Step2Duplicate", totp::STEP2_DUPLICATE),
        text("TotpGuide.Step3Title", totp::STEP3_TITLE),
        text("TotpGuide.Step3Text", totp::STEP3_TEXT),
        text("TotpGuide.RecoveryOnce", totp::RECOVERY_ONCE),
        text("TotpGuide.RecoveryKeep", totp::RECOVERY_KEEP),
        text("TotpGuide.RecoveryContinue", totp::RECOVERY_CONTINUE),
        text("TotpGuide.CodeRecoveryHint", totp::CODE_RECOVERY_HINT),
    ]
}
