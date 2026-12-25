//! Un appel par ligne de `golden/_fonctions.txt`.

use chrono::{NaiveDate, TimeDelta};
use indexmap::IndexMap;
use radio_contracts::json::{HTTP, In, Wire};
use radio_contracts::log_bulk_removal::{KeptLine, RemovedHour};
use radio_contracts::*;
use serde::Serialize;
use serde_json::value::RawValue;

use crate::{golden, written};

struct Args(Vec<Box<RawValue>>);

impl Args {
    fn get<T: Wire>(&self, i: usize) -> T {
        HTTP.from_str::<In<T>>(self.0[i].get())
            .unwrap_or_else(|e| panic!("argument {i} : {e} : {}", self.0[i]))
            .0
    }
    fn int(&self, i: usize) -> i32 {
        self.get(i)
    }
    fn index(&self, i: usize) -> usize {
        usize::try_from(self.int(i)).unwrap()
    }
    fn text(&self, i: usize) -> String {
        assert_ne!(self.0[i].get(), "null");
        self.get(i)
    }
    fn maybe(&self, i: usize) -> Option<String> {
        self.get(i)
    }
    fn texts(&self, i: usize) -> Vec<String> {
        self.get(i)
    }
    fn time(&self, i: usize) -> DateTime {
        self.get(i)
    }
    fn zone(&self, i: usize) -> TimeZone {
        self.text(i).parse().unwrap()
    }
    fn color(&self, i: usize) -> ThemeColor {
        ThemeColor::parse(&self.text(i)).unwrap()
    }
    fn access(&self, i: usize) -> AccountAccess {
        let a: AccessChangedDto = self.get(i);
        AccountAccess::new(a.is_enabled, a.is_super_admin, a.rules)
    }
    fn lines(&self, i: usize) -> Vec<LoadedHourLineDto> {
        self.get(i)
    }
    fn screens(&self, i: usize) -> Vec<Option<i32>> {
        self.get(i)
    }
    /// Lignes [départ, durée, écran].
    fn starts(&self, i: usize) -> Vec<(DateTime, i32, Option<i32>)> {
        let list: Vec<Vec<Box<RawValue>>> = serde_json::from_str(self.0[i].get()).unwrap();
        list.into_iter().map(Args).map(|a| (a.time(0), a.int(1), a.get(2))).collect()
    }
    fn removed(&self, i: usize) -> Vec<RemovedHour> {
        let list: Vec<IndexMap<String, Box<RawValue>>> = serde_json::from_str(self.0[i].get()).unwrap();
        list.into_iter()
            .map(|m| Args(m.into_values().collect()))
            .map(|a| RemovedHour {
                hour: a.text(0),
                lines: a.texts(1),
            })
            .collect()
    }
    fn kept(&self, i: usize) -> Vec<KeptLine> {
        let list: Vec<IndexMap<String, String>> = serde_json::from_str(self.0[i].get()).unwrap();
        list.into_iter()
            .map(|m| KeptLine {
                hour: m["hour"].clone(),
                line: m["line"].clone(),
                reason: m["reason"].clone(),
            })
            .collect()
    }
}

/// Comme une réponse REST.
fn js<T: Serialize + ?Sized>(value: &T) -> String {
    HTTP.to_string(value).unwrap()
}

fn object(fields: &[(&str, String)]) -> String {
    format!(
        "{{{}}}",
        fields
            .iter()
            .map(|(name, value)| format!("\"{name}\":{value}"))
            .collect::<Vec<_>>()
            .join(",")
    )
}

fn access_json(a: &AccountAccess) -> String {
    object(&[
        ("isEnabled", js(&a.is_enabled)),
        ("isSuperAdmin", js(&a.is_super_admin)),
        ("rules", js(&a.rules)),
    ])
}

fn or_error<T: Serialize>(result: Result<T, ArgumentError>) -> String {
    match result {
        Ok(v) => js(&v),
        Err(e) => object(&[("erreur", js(&e.to_string()))]),
    }
}

fn pair(p: Option<(i32, i32)>) -> Option<[i32; 2]> {
    p.map(|(a, b)| [a, b])
}

fn call(name: &str, a: &Args) -> String {
    match name {
        "ScheduleConflictText.Catalogue" => js(schedule_conflict_text::catalogue()),
        "PermissionCatalog.Categories" => js(permission_catalog::categories()),
        "PermissionCatalog.All" => js(permission_catalog::all()),
        "PermissionCatalog.StationCodes" => js(permission_catalog::station_codes()),
        "ThemeManifest.DesignTokens" => js(theme_manifest::design_tokens()),
        "ThemeManifest.FluentTokens" => js(theme_manifest::fluent_tokens()),
        "ThemeManifest.FluentAccents" => js(theme_manifest::fluent_accents()),
        "ThemeManifest.Brushes" => js(theme_manifest::brushes()),
        "ThemeManifest.All" => js(theme_manifest::all()),
        "ThemeManifest.Proposed" => js(theme_manifest::proposed()),
        "ThemeManifest.ContrastRules" => js(theme_manifest::contrast_rules()),
        "ThemeGuard.OriginPalette" => js(&theme_guard::origin_palette()),
        "GridRotation.All" => js(grid_rotation::all()),
        "WeekMasks.Full" => js(&week_masks::full()),
        "ContractVersion.Full" => js(&contract_version::full()),
        "FreeHourOnAirRules.ImminentGuard" => written(&free_hour_on_air_rules::IMMINENT_GUARD),
        "LoadedHourRegeneration.ImminentGuard" => written(&loaded_hour_regeneration::IMMINENT_GUARD),

        "TotpGuide.ReverifyIntro" => js(&totp_guide::reverify_intro(a.get(0))),
        "TotpGuide.Every" => js(&totp_guide::every(a.int(0))),
        "TotpGuide.RecoveryLeft" => js(&totp_guide::recovery_left(a.int(0))),
        "SyncDomains.IsKnown" => js(&sync_domains::is_known(&a.text(0))),
        "LevelsDto.Clamp" => js(&LevelsDto::clamp(a.get(0))),
        "AircheckConventions.FileName" => js(&aircheck_conventions::file_name(&a.text(0), a.get(1), a.int(2), &a.text(3))),
        "AircheckConventions.IsValidRetention" => js(&aircheck_conventions::is_valid_retention(a.int(0))),
        "AircheckConventions.IsValidBitrate" => js(&aircheck_conventions::is_valid_bitrate(a.int(0))),
        "AirLockDto.IsHeldAt" => js(&a.get::<AirLockDto>(0).is_held_at(a.time(1))),
        "AirLockDto.Free" => js(&AirLockDto::free(a.int(0))),
        "ManualCuesDto.Empty" => js(&ManualCuesDto::empty()),

        "CueNoneRules.Resolve" => js(&cue_none_rules::resolve(a.get(0), a.get(1), a.get(2))),
        "CueNoneRules.Merge" => js(&cue_none_rules::merge(a.get(0), a.get(1), a.get(2))),
        "CueRules.Validate" => js(&cue_rules::validate(&a.get(0), a.int(1))),
        "CueRules.IntroPointsFromCueIn" => js(&cue_rules::intro_points_from_cue_in(&a.get(0))),
        "CueRules.AnchorOffsetMs" => js(&cue_rules::anchor_offset_ms(&a.get(0))),
        "CueRules.Effective" => js(&cue_rules::effective(&a.get(0), &a.get(1), a.int(2))),

        "VirtualFolderMoveRules.IntoItself" => js(&virtual_folder_move_rules::into_itself(&a.text(0))),
        "VirtualFolderMoveRules.IsInsideItself" => {
            let parents: Vec<Option<i32>> = a.get(2);
            js(&virtual_folder_move_rules::is_inside_itself(a.int(0), a.get(1), |id| {
                parents[id as usize]
            }))
        }
        "MediaMoveRules.KindAfterMove" => js(&media_move_rules::kind_after_move(a.get(0), a.get(1))),
        "MediaCategoryRules.CanAlsoBelong" => js(&media_category_rules::can_also_belong(a.get(0), a.get(1))),
        "MediaCategoryRules.Summary" => js(&media_category_rules::summary(
            &a.get(0),
            &a.text(1),
            a.get(2),
            a.maybe(3).as_deref(),
        )),
        "MediaDeleteRules.Label" => js(&media_delete_rules::label(a.maybe(0).as_deref(), a.maybe(1).as_deref())),
        "MediaDeleteRules.Question" => js(&media_delete_rules::question(a.int(0), a.maybe(1).as_deref())),
        "MediaDeleteRules.Detail" => js(&media_delete_rules::detail(a.int(0), a.int(1), &a.get::<Vec<_>>(2), a.int(3))),
        "MediaDeleteRules.Summary" => js(&media_delete_rules::summary(&a.get(0))),
        "WeekMasks.IsValid" => js(&week_masks::is_valid(a.maybe(0).as_deref())),
        "WeekMasks.Normalize" => js(&week_masks::normalize(a.maybe(0).as_deref())),
        "WeekMasks.Count" => js(&week_masks::count(a.maybe(0).as_deref())),
        "WeekMasks.IsAllowed" => js(&week_masks::is_allowed(a.maybe(0).as_deref(), a.int(1), a.int(2))),
        "WeekMasks.Set" => js(&week_masks::set(a.maybe(0).as_deref(), a.int(1), a.int(2), a.get(3))),
        "WeekMasks.FromLegacy" => js(&week_masks::from_legacy(a.int(0), a.int(1))),

        "VoiceTrackConventions.Comment" => js(&voice_track_conventions::comment(&a.text(0))),
        "VoiceTrackConventions.RecordedByFromComment" => js(voice_track_conventions::recorded_by_from_comment(a.maybe(0).as_deref())),
        "VoiceSlotRules.Nominal" => js(&voice_slot_rules::nominal(a.get(0))),
        "VoiceSlotRules.Title" => js(voice_slot_rules::title(a.maybe(0).as_deref())),
        "VoiceOverlayRules.Validate" => js(&voice_overlay_rules::validate(
            a.get::<Option<VoiceOverlayDto>>(0).as_ref(),
            a.int(1),
        )),
        "VoiceOverlayRules.Normalize" => js(&voice_overlay_rules::normalize(&a.get(0))),
        "VoiceOverlayRules.NormalizeDuck" => js(&voice_overlay_rules::normalize_duck(&a.get(0))),
        "VoiceOverlayRules.ClampGain" => written(&voice_overlay_rules::clamp_gain(a.get(0))),
        "VoiceOverlayRules.CanHost" => js(&voice_overlay_rules::can_host(a.get(0), a.maybe(1).as_deref())),

        "LogBulkRemoval.Refusal" => js(&log_bulk_removal::refusal(a.get(0), a.get(1), a.get(2), a.time(3), a.time(4))),
        "LogBulkRemoval.HasRecordedVoice" => js(&log_bulk_removal::has_recorded_voice(a.get(0), a.get(1), a.get(2))),
        "LogBulkRemoval.LineRefusal" => js(&log_bulk_removal::line_refusal(&a.get(0), a.int(1), a.time(2))),
        "LogBulkRemoval.Hours" => js(&log_bulk_removal::hours(&a.texts(0))),
        "LogBulkRemoval.Names" => js(&log_bulk_removal::names(&a.texts(0))),
        "LogBulkRemoval.Question" => js(&log_bulk_removal::question(a.int(0), &a.texts(1))),
        "LogBulkRemoval.Detail" => js(&log_bulk_removal::detail(&a.removed(0), &a.kept(1))),
        "LogBulkRemoval.KeptSentence" => js(&log_bulk_removal::kept_sentence(&a.kept(0), a.get(1))),

        "ScheduleConflictText.RepresentativeSeverity" => js(&schedule_conflict_text::representative_severity(a.get(0))),
        "ScheduleConflictText.Explanation" => js(&schedule_conflict_text::explanation(a.get(0), a.get(1))),
        "ScheduleConflictText.DefaultAdvice" => js(&schedule_conflict_text::default_advice(a.get(0), a.get(1))),
        "ScheduleConflictText.Label" => js(&schedule_conflict_text::label(a.get(0), a.get(1))),
        "ScheduleConflictText.Entry" => js(&schedule_conflict_text::entry(a.get(0), a.get(1))),
        "ScheduleConflictText.SeverityLabel" => js(schedule_conflict_text::severity_label(a.get(0))),
        "ScheduleConflictText.Counts" => js(&schedule_conflict_text::counts(a.int(0), a.int(1))),
        "ScheduleConflictText.Summary" => js(&schedule_conflict_text::summary(a.int(0), a.int(1))),
        "ScheduleConflictText.Describe" => js(&schedule_conflict_text::describe(&a.get(0))),
        "ScreenGroupText.Header" => js(&screen_group_text::header(&a.text(0), a.get(1))),

        "ClockConditions.Understands" => js(&clock_conditions::understands(a.maybe(0).as_deref())),
        "ClockConditions.Days" => js(&clock_conditions::days(a.int(0))),
        "ClockConditions.Time" => js(&clock_conditions::time(a.int(0))),
        "ClockConditions.Offset" => js(&clock_conditions::offset(a.int(0))),
        "ClockConditions.IsEmpty" => js(&clock_conditions::is_empty(a.get::<Option<PickSourceDto>>(0).as_ref())),
        "ClockConditions.DescribeBranch" => js(&clock_conditions::describe_branch(&a.get(0))),
        "ClockConditions.Covers" => js(&clock_conditions::covers(&a.get(0), a.time(1))),
        "ClockConditions.Otherwise" => js(&clock_conditions::otherwise(a.get(0), a.get(1), a.get(2), a.get(3))),
        "ClockConditions.LocalAt" => js(&clock_conditions::local_at(a.time(0), a.int(1), a.zone(2))),
        "ClockConditions" => {
            let (slots, start, zone, target, at) = (a.get::<Vec<ClockSlotDto>>(0), a.time(1), a.zone(2), a.int(3), a.index(5));
            let resolved: Vec<String> = clock_conditions::resolve(&slots, start, zone, target)
                .iter()
                .map(|r| {
                    r.map_or("null".to_owned(), |r| {
                        object(&[("branch", js(&r.branch)), ("offsetMs", js(&r.offset_ms)), ("local", js(&r.local))])
                    })
                })
                .collect();
            object(&[
                ("judged", js(&clock_conditions::judged_offsets_ms(&slots, target))),
                ("resolved", format!("[{}]", resolved.join(","))),
                ("listProblem", js(&clock_conditions::list_problem(a.int(4), &slots))),
                ("problem", js(&clock_conditions::problem(&slots[at]))),
                ("normalized", js(&clock_conditions::normalize(slots[at].branches.as_deref()))),
                ("effective", js(&clock_conditions::effective(&slots[at], a.int(6)))),
                ("hits", js(&clock_conditions::hits(&slots, at, target))),
            ])
        }

        "SequenceDeletion.Blockers" => js(&sequence_deletion::blockers(&a.text(0), &a.texts(1), a.int(2), a.int(3))),
        "GridRotation.IsValid" => js(&grid_rotation::is_valid(a.maybe(0).as_deref())),
        "GridRotation.WeekCycle" => js(&pair(grid_rotation::week_cycle(&a.text(0)))),
        "GridRotation.Specificity" => js(&grid_rotation::specificity(&a.text(0))),
        "GridRotation.Label" => js(&grid_rotation::label(&a.text(0))),
        "GridRotation.Matches" => js(&grid_rotation::matches(&a.text(0), a.get::<NaiveDate>(1))),
        "GridRotation.WeekIndex" => js(&grid_rotation::week_index(a.get(0))),

        "FreeHourRules.ResumeIndex" => js(&free_hour_rules::resume_index(&a.starts(0), a.time(1))),
        "FreeHourRules.ExpiredCount" => {
            let lines: Vec<(DateTime, i32)> = a.starts(0).iter().map(|l| (l.0, l.1)).collect();
            js(&free_hour_rules::expired_count(&lines, a.time(1)))
        }
        "ScreenBlocks.Range" => js(&screen_blocks::range(&a.screens(0), a.index(1), |s| *s)),
        "ScreenBlocks.Snap" => js(&screen_blocks::snap(&a.screens(0), a.index(1), |s| *s, a.get(2))),
        "ScreenBlocks.Lines" => js(&screen_blocks::lines(&a.screens(0), a.int(1), |s| *s)),
        "ScreenBlocks.IsContiguous" => js(&screen_blocks::is_contiguous(&a.screens(0), a.int(1), |s| *s)),
        "FreeHourRules.Length" => js(&free_hour_rules::length(a.get::<TimeDelta>(0))),
        "FreeHourRules.Overrun" => js(&free_hour_rules::overrun(a.get(0), &a.text(1))),
        "FreeHourRules.Banner" => js(&free_hour_rules::banner(
            a.get(0),
            &a.text(1),
            a.maybe(2).as_deref(),
            a.maybe(3).as_deref(),
            &a.texts(4),
            a.int(5),
            a.get(6),
        )),
        "FreeHourOnAirRules.BeforeItsStart" => js(&free_hour_on_air_rules::before_its_start(a.time(0), a.time(1))),
        "LogListDto.Main" => js(&LogListDto::main(a.int(0))),
        "LoadedHourRegenerationDto.Refused" => js(&LoadedHourRegenerationDto::refused(a.time(0), &a.text(1))),
        "LoadedHourReloadDto.Refused" => js(&LoadedHourReloadDto::refused(a.time(0), &a.text(1))),
        "LoadedHourRegeneration.Question" => js(&loaded_hour_regeneration::question(&a.text(0))),
        "LoadedHourReload.Question" => js(&loaded_hour_reload::question(&a.text(0))),
        "LoadedHourRegeneration.Detail" => js(&loaded_hour_regeneration::detail(
            &a.text(0),
            a.int(1),
            a.maybe(2).as_deref(),
            a.int(3),
            &a.lines(4),
            a.maybe(5).as_deref(),
            a.get::<Option<LoadedHourLineDto>>(6).as_ref(),
            a.int(7),
        )),
        "LoadedHourReload.Detail" => {
            let from = a.maybe(0);
            js(&loaded_hour_reload::detail(
                from.as_deref(),
                a.int(1),
                &a.lines(2),
                &a.lines(3),
                &a.lines(4),
                &a.lines(5),
                &a.lines(6),
                &a.lines(7),
            ))
        }
        "LoadedHourReload.ChangedSinceLoad" => js(&loaded_hour_reload::changed_since_load(&a.get(0))),

        "TrackedGeneration.Window" => or_error(tracked_generation::window(&a.get(0)).map(pair)),
        "TrackedGeneration.Fraction" => written(&tracked_generation::fraction(&a.get(0))),
        "TrackedGeneration.Who" => js(&tracked_generation::who(&a.get(0))),
        "TrackedGeneration.Progress" => js(&tracked_generation::progress(&a.get(0), a.zone(1))),
        "TrackedGeneration.Busy" => js(&tracked_generation::busy(&a.get(0), a.zone(1), a.time(2))),
        "TrackedGeneration.Hour" => js(&tracked_generation::hour(a.time(0), a.zone(1))),
        "TrackedGeneration.When" => js(&tracked_generation::when(a.time(0), a.zone(1), a.time(2))),
        "TrackedGeneration.InWindow" => js(&tracked_generation::in_window(
            a.time(0),
            a.zone(1),
            a.get::<Option<Vec<i32>>>(2).map(|w| (w[0], w[1])),
        )),

        "Perm.ForAirCommand" => js(perm::for_air_command(&a.text(0))),
        "Perm.Application" => js(&perm::application(&a.text(0))),
        "PermissionCatalog.IsValidPattern" => js(&permission_catalog::is_valid_pattern(&a.text(0))),
        "PermissionCatalog.AppliesToStations" => js(&permission_catalog::applies_to_stations(&a.text(0))),
        "PermissionCatalog.LabelOf" => js(&permission_catalog::label_of(&a.text(0))),
        "PermissionCatalog.Find" => js(&permission_catalog::find(&a.text(0))),
        "PermissionCatalog.Expand" => js(&permission_catalog::expand(&a.text(0), &a.texts(1))),
        "PermissionCatalog.Matches" => js(&permission_catalog::matches(&a.text(0), &a.text(1))),
        "PermissionCatalog.WithApplications" => {
            let apps: Vec<(String, String)> = a
                .get::<Vec<Vec<String>>>(0)
                .into_iter()
                .map(|p| (p[0].clone(), p[1].clone()))
                .collect();
            js(&permission_catalog::with_applications(&apps))
        }
        "PermissionCatalog.Parse" => js(&permission_catalog::parse(&a.text(0), a.get(1))),
        "PermissionCatalog.Normalize" => or_error(permission_catalog::normalize(&a.get::<Vec<_>>(0))),
        "PermissionCatalog.Text" => js(&permission_catalog::rule_text(&a.get(0))),
        "AccountAccess" => {
            let (access, codes, at, names) = (a.access(0), a.texts(1), a.get::<Vec<Option<String>>>(2), a.texts(3));
            let grid = |f: &dyn Fn(&str, Option<&str>) -> bool| {
                js(&codes
                    .iter()
                    .map(|c| at.iter().map(|s| f(c, s.as_deref())).collect::<Vec<_>>())
                    .collect::<Vec<_>>())
            };
            let (role, stations) = legacy_roles::deduce(&access, &names);
            let lines = access_summary::lines(&access, &names, None);
            object(&[
                ("can", grid(&|c, s| access.can(c, s))),
                ("grant", grid(&|c, s| access.holds_for_grant(c, s))),
                ("anywhere", js(&codes.iter().map(|c| access.can_anywhere(c)).collect::<Vec<_>>())),
                (
                    "everywhere",
                    js(&codes.iter().map(|c| access.can_everywhere(c)).collect::<Vec<_>>()),
                ),
                ("see", js(&access.can_see_station("sud"))),
                ("fingerprint", js(&access.fingerprint())),
                ("within", access_json(&access.within(perm::KEPT_WHILE_CODE_DUE))),
                ("administration", js(&perm::opens_administration(&access))),
                ("role", js(&role)),
                ("stations", js(&stations)),
                ("lines", js(&lines)),
                ("sentence", js(&access_summary::sentence(&access, &lines))),
                ("text", js(&access_summary::stations_text(&access, &names))),
            ])
        }
        "LegacyRoles.Access" => access_json(&legacy_roles::access(
            a.get(0),
            a.get::<Option<Vec<String>>>(1).as_deref(),
            a.get(2),
        )),
        "LegacyRoles.IsSuperAdmin" => js(&legacy_roles::is_super_admin(a.get(0), a.get::<Option<Vec<String>>>(1).as_deref())),
        "LegacyRoles.Deduce" => js(&legacy_roles::deduce(&a.access(0), &a.texts(1))),
        "UserDto.Access" => access_json(&a.get::<UserDto>(0).access()),

        "ThemeColor.TryParse" => js(&ThemeColor::parse(&a.text(0)).map(|c| c.to_string())),
        "ThemeColor.ToHsl" => js(&a.color(0).to_hsl()),
        "ThemeColor.Luminance" => js(&a.color(0).luminance()),
        "ThemeColor.Contrast" => js(&ThemeColor::contrast(a.color(0), a.color(1))),
        "ThemeColor.Mix" => js(&a.color(0).mix(a.color(1), a.get(2)).to_string()),
        "ThemeColor.Scaled" => js(&a.color(0).scaled(a.get(1)).to_string()),
        "ThemeColor.FromHsl" => js(&ThemeColor::from_hsl(a.get(0), a.get(1), a.get(2), a.get(3)).to_string()),
        "ThemeGuard.CleanDescription" => js(&theme_guard::clean_description(a.maybe(0).as_deref())),
        "ThemeGuard.CleanText" => js(&theme_guard::clean_text(a.maybe(0).as_deref(), a.index(1))),
        "ThemeGuard" => {
            let palette: Option<IndexMap<String, String>> = a.get(0);
            let repaired = theme_guard::repair(palette.as_ref());
            let accepted = repaired.is_accepted().then_some(&repaired.colors);
            // Le C# n'a déplié que les premières palettes, pour borner la taille du fichier.
            let expanded = EXPANDED.with(|n| n.replace(n.get() + 1) < 20);
            object(&[
                ("repaired", js(&repaired)),
                ("problems", js(&theme_guard::validate(palette.as_ref()))),
                ("again", js(&accepted.map(|c| theme_guard::validate(Some(c))))),
                ("palette", js(&accepted.filter(|_| expanded).map(theme_guard::expand))),
            ])
        }
        _ => panic!("fonction inconnue : {name}"),
    }
}

thread_local! {
    static EXPANDED: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

#[test]
fn every_function_returns_the_same_result() {
    let mut wrong = Vec::new();
    let text = golden("_fonctions");
    for (i, line) in text.lines().enumerate() {
        let [name, args, expected] = line.split('\t').collect::<Vec<_>>()[..] else {
            panic!("ligne {i} : {line}")
        };
        let got = call(name, &Args(serde_json::from_str(args).unwrap()));
        if got != expected {
            wrong.push(format!("ligne {} {name} {args}\n  C#   {expected}\n  Rust {got}", i + 1));
        }
    }
    assert!(
        wrong.is_empty(),
        "{} écarts :\n{}",
        wrong.len(),
        wrong.iter().take(12).cloned().collect::<Vec<_>>().join("\n")
    );
}
