//! Membres statiques du client C# que les vues citent (`{x:Static contracts:TotpGuide.Step1Title}`). Le client les donne a `Ui::set_member` avant de charger
//! ses vues ; un ecran qui arrive ajoute ici les siens.

use radio_contracts::totp_guide as totp;
use radio_ui::{
    model::{Data, ToValue},
    value::Value,
};

use crate::view_models::{ConnectModeOption, PlayoutMode};

pub fn static_members() -> Vec<(&'static str, Value)> {
    let text = |name, text| (name, Value::text(text));
    let modes = ConnectModeOption::all().map(|mode| Value::Data(Data::new(mode)));
    vec![
        ("PlayoutMode.Auto", PlayoutMode::Auto.to_value()),
        ("PlayoutMode.Assist", PlayoutMode::Assist.to_value()),
        ("PlayoutMode.Live", PlayoutMode::Live.to_value()),
        ("ConnectViewModel.Modes", Value::List(modes.into())),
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
