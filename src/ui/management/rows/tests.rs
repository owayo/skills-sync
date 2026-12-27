use super::*;
use crate::runtime::Settings;
use crate::{
    model::exclusions::{RuleMatch, Target},
    storage::management::inventory,
};

#[test]
fn sort_and_filter_use_the_latest_copy_and_keep_selections() {
    use chrono::TimeZone;
    use std::fs;

    let home = tempfile::tempdir().unwrap();
    let roots = [home.path().join("work"), home.path().join("home")];
    for (i, name, month, day, hour) in [
        (0, "alpha", 1, 1, 9),
        (1, "alpha", 3, 1, 9),
        (0, "beta", 2, 29, 23),
        (0, "gamma", 2, 29, 23),
        (0, "omega", 2, 29, 9),
    ] {
        let dir = roots[i].join(name);
        fs::create_dir_all(&dir).unwrap();
        let time = Local
            .with_ymd_and_hms(2024, month, day, hour, 0, 0)
            .unwrap();
        fs::File::create(dir.join("SKILL.md"))
            .unwrap()
            .set_modified(time.into())
            .unwrap();
    }
    let settings = Settings {
        excluded_skills: crate::model::Exclusions::from(vec!["beta".into()]),
        ..Settings::default()
    };
    let mut rows = Rows {
        skills: inventory(&roots, None).unwrap().into(),
        today: NaiveDate::from_ymd_opt(2024, 5, 31).unwrap(),
        order: Order::Oldest,
        ..Rows::default()
    };
    rows.update_exclusions(&settings.excluded_skills);
    rows.filter(settings.hide_excluded_skills);
    assert_eq!(rows.visible, [3, 1, 2, 0]);
    rows.order = Order::Newest;
    rows.filter(settings.hide_excluded_skills);
    assert_eq!(rows.visible, [0, 1, 2, 3]);
    rows.inactive_months = 3;
    rows.filter(settings.hide_excluded_skills);
    assert_eq!(rows.cutoff(), NaiveDate::from_ymd_opt(2024, 2, 29));
    assert_eq!(rows.visible, [1, 2, 3]);
    rows.select_matches(true);
    rows.scope = Scope::Excluded;
    rows.query = "be".into();
    rows.filter(settings.hide_excluded_skills);
    assert_eq!(rows.visible, [1]);
    rows.inactive_months = 4;
    rows.filter(settings.hide_excluded_skills);
    assert!(rows.visible.is_empty());
    rows.review = Some(Review::Delete);
    rows.filter(settings.hide_excluded_skills);
    assert_eq!(rows.visible, [1, 2, 3]);
    rows.review = None;
    rows.scope = Scope::All;
    rows.query.clear();
    rows.today = NaiveDate::from_ymd_opt(2024, 6, 1).unwrap();
    rows.inactive_months = 3;
    rows.order = Order::Name;
    rows.filter(settings.hide_excluded_skills);
    assert_eq!(rows.visible, [0, 1, 2, 3]);
    rows.inactive_months = 0;
    rows.filter(settings.hide_excluded_skills);
    assert_eq!(rows.cutoff(), None);
    assert_eq!(rows.selected, BTreeSet::from([1, 2, 3]));
}

#[test]
fn hiding_exclusions_removes_only_excluded_selections_and_keeps_the_excluded_view() {
    let mut settings = Settings {
        excluded_skills: Exclusions::from(vec!["Build".into()]),
        ..Settings::default()
    };
    let mut rows = Rows::default();
    let names = ["build", "build-log", "review"].map(str::to_string);
    include_known(Arc::make_mut(&mut rows.skills), names.iter());
    rows.update_exclusions(&settings.excluded_skills);
    rows.filter(settings.hide_excluded_skills);
    rows.select_matches(true);
    assert_eq!(rows.visible, [0, 1, 2]);

    rows.query = "build".into();
    settings.hide_excluded_skills = true;
    rows.filter(settings.hide_excluded_skills);
    assert_eq!(rows.visible, [1]);
    assert_eq!(rows.selected, BTreeSet::from([1, 2]));
    rows.scope = Scope::Selected;
    rows.filter(settings.hide_excluded_skills);
    assert_eq!(rows.visible, [1]);
    rows.review = Some(Review::Delete);
    rows.filter(settings.hide_excluded_skills);
    assert_eq!(rows.visible, [1, 2]);

    rows.review = None;
    rows.scope = Scope::Excluded;
    rows.filter(settings.hide_excluded_skills);
    assert_eq!(rows.visible, [0]);
    rows.select_matches(true);
    rows.scope = Scope::All;
    rows.filter(settings.hide_excluded_skills);
    assert_eq!(rows.visible, [1]);
    settings.hide_excluded_skills = false;
    rows.filter(settings.hide_excluded_skills);
    assert_eq!(rows.visible, [0, 1]);
    assert_eq!(rows.selected, BTreeSet::from([1, 2]));
    assert!(settings.excluded_skills.matches("build"));
}

#[test]
fn newly_excluded_rows_leave_the_filtered_list_until_included_again() {
    let mut settings = Settings {
        hide_excluded_skills: true,
        ..Settings::default()
    };
    let mut rows = Rows::default();
    include_known(
        Arc::make_mut(&mut rows.skills),
        ["docs".to_owned(), "review".to_owned()].iter(),
    );
    rows.update_exclusions(&settings.excluded_skills);
    rows.filter(settings.hide_excluded_skills);
    rows.select_matches(true);
    settings.excluded_skills = rows
        .exclusions_after(&settings.excluded_skills, Some(0), true)
        .0;
    rows.update_exclusions(&settings.excluded_skills);
    rows.filter(settings.hide_excluded_skills);
    assert_eq!(rows.visible, [1]);
    assert_eq!(rows.selected, BTreeSet::from([1]));
    settings.excluded_skills = rows
        .exclusions_after(&settings.excluded_skills, None, true)
        .0;
    rows.update_exclusions(&settings.excluded_skills);
    rows.filter(settings.hide_excluded_skills);
    assert!(rows.visible.is_empty());
    assert!(rows.selected.is_empty());
    settings.excluded_skills.set("docs", false);
    rows.update_exclusions(&settings.excluded_skills);
    rows.filter(settings.hide_excluded_skills);
    assert_eq!(rows.visible, [0]);
}

#[test]
fn inactivity_uses_calendar_months_across_years() {
    let rows = Rows {
        today: NaiveDate::from_ymd_opt(2024, 2, 29).unwrap(),
        inactive_months: 12,
        ..Rows::default()
    };
    assert_eq!(rows.cutoff(), NaiveDate::from_ymd_opt(2023, 2, 28));
}

#[test]
fn exclusion_actions_preserve_unrelated_rules_and_checked_rows_across_searches() {
    let mut settings = Settings {
        excluded_skills: Exclusions::from(vec!["missing".into(), "BUILD".into()]),
        ..Settings::default()
    };
    let mut rows = Rows::default();
    let names = ["Build", "build-log", "設計", "build"].map(str::to_string);
    include_known(
        Arc::make_mut(&mut rows.skills),
        names.iter().chain(settings.excluded_skills.names()),
    );
    assert_eq!(rows.skills.len(), 4);
    rows.query = skill_key("BUILD");
    rows.update_exclusions(&settings.excluded_skills);
    rows.filter(settings.hide_excluded_skills);
    rows.select_matches(true);
    assert_eq!(rows.selected, BTreeSet::from([0, 1]));

    rows.query = "設".into();
    rows.filter(settings.hide_excluded_skills);
    assert_eq!(rows.visible, [3]);
    let (next, changed) = rows.exclusions_after(&settings.excluded_skills, Some(3), true);
    assert_eq!(changed, 1);
    assert!(next.matches("設計"));
    assert!(!next.matches("build-log"));
    assert!(!settings.excluded_skills.matches("設計"));
    assert_eq!(rows.selected, BTreeSet::from([0, 1]));
    let (next, changed) = rows.exclusions_after(&next, None, true);
    assert_eq!(changed, 1);
    assert_eq!(next.names().len(), 4);
    assert_eq!(rows.exclusions_after(&next, None, true).1, 0);
    let (next, changed) = rows.exclusions_after(&next, None, false);
    assert_eq!(changed, 2);
    settings.excluded_skills = next;
    rows.update_exclusions(&settings.excluded_skills);
    rows.query.clear();
    rows.scope = Scope::Excluded;
    rows.filter(settings.hide_excluded_skills);
    assert_eq!(rows.visible, [2, 3]);
}

#[test]
fn missing_exclusions_can_be_cleared_but_never_sent_for_deletion() {
    let home = tempfile::tempdir().unwrap();
    let root = home.path().join("skills");
    std::fs::create_dir_all(root.join("Review")).unwrap();
    std::fs::write(root.join("Review/SKILL.md"), "test").unwrap();
    let settings = Settings {
        excluded_skills: Exclusions::from(vec!["Missing".into(), "review".into()]),
        ..Settings::default()
    };
    let mut rows = Rows {
        skills: inventory(&[root], None).unwrap().into(),
        scope: Scope::Excluded,
        ..Rows::default()
    };
    let active = ["REVIEW".to_string(), "missing".to_string()];
    include_known(
        Arc::make_mut(&mut rows.skills),
        settings.excluded_skills.names().chain(active.iter()),
    );
    assert_eq!(rows.skills.len(), 2);
    assert_eq!(rows.skills[1].name, "Review");
    assert_eq!(rows.skills[1].locations.len(), 1);
    rows.update_exclusions(&settings.excluded_skills);
    for order in [Order::Newest, Order::Oldest] {
        rows.order = order;
        rows.filter(settings.hide_excluded_skills);
        assert_eq!(rows.visible, [1, 0]);
    }
    rows.select_matches(true);
    assert!(!rows.selection().can_delete());
    rows.deselect(Some(1));
    assert!(!rows.selection().can_delete());
    let (next, changed) = rows.exclusions_after(&settings.excluded_skills, None, false);
    assert_eq!(changed, 1);
    assert!(next.matches("Review"));
    assert!(!next.matches("missing"));
    rows.deselect(None);
    rows.toggle(1);
    assert!(rows.selection().can_delete());
}

#[test]
fn review_includes_selections_hidden_by_the_current_filter() {
    let home = tempfile::tempdir().unwrap();
    for name in ["alpha", "beta", "gamma"] {
        let dir = home.path().join(name);
        std::fs::create_dir(&dir).unwrap();
        std::fs::write(dir.join("SKILL.md"), name).unwrap();
    }
    let settings = Settings {
        excluded_skills: Exclusions::from(vec!["Beta".into()]),
        ..Settings::default()
    };
    let mut rows = Rows {
        skills: inventory(&[home.path().to_owned()], None).unwrap().into(),
        query: "al".into(),
        ..Rows::default()
    };
    rows.update_exclusions(&settings.excluded_skills);
    rows.filter(settings.hide_excluded_skills);
    rows.select_matches(true);
    rows.query.clear();
    rows.scope = Scope::Excluded;
    rows.filter(settings.hide_excluded_skills);
    assert_eq!(rows.visible, [1]);
    rows.select_matches(true);
    rows.query = "nothing".into();
    rows.filter(settings.hide_excluded_skills);
    assert!(rows.visible.is_empty());
    assert!(rows.selection().can_delete());
    assert_eq!(rows.selection().copies, 2);
    assert_eq!(rows.selection().visible, 0);
    rows.review = Some(Review::Delete);
    rows.filter(settings.hide_excluded_skills);
    assert_eq!(rows.visible, [0, 1]);
    rows.review = None;
    rows.query.clear();
    rows.scope = Scope::Selected;
    rows.filter(settings.hide_excluded_skills);
    rows.select_matches(false);
    assert!(rows.selected.is_empty());
}

#[test]
fn selection_counts_follow_visible_and_hidden_rule_matches() {
    let mut settings = Settings::default();
    settings
        .excluded_skills
        .save_rule(None, Target::Name, "draft")
        .unwrap();
    let mut rows = Rows::default();
    let names = ["alpha", "draft", "other"].map(str::to_string);
    let mut skills = Vec::new();
    include_known(&mut skills, names.iter());
    rows.replace_skills(skills, &settings.excluded_skills);
    rows.filter(settings.hide_excluded_skills);
    assert_eq!((rows.totals().excluded, rows.totals().by_rule), (1, 1));
    rows.toggle(1);
    assert_eq!(rows.selection().excluded, 1);
    assert_eq!(rows.selection().by_rule, 1);
    rows.query = "alpha".into();
    rows.filter(settings.hide_excluded_skills);
    assert_eq!(rows.selection().visible, 0);
    rows.select_matches(true);
    assert_eq!(rows.selection().visible, 1);
    assert_eq!(rows.selection().missing, 2);
    rows.toggle(0);
    assert_eq!(rows.selection().visible, 0);
    assert_eq!(rows.selection().missing, 1);
    settings.excluded_skills.set("draft", false);
    rows.update_exclusions(&settings.excluded_skills);
    rows.filter(settings.hide_excluded_skills);
    assert_eq!((rows.totals().excluded, rows.totals().by_rule), (0, 0));
    assert_eq!(rows.selection().excluded, 0);
    assert_eq!(rows.selection().by_rule, 0);
    rows.deselect(None);
    assert_eq!(rows.selection().missing, 0);
}

#[test]
fn keyword_rules_filter_selections() {
    let mut settings = Settings {
        excluded_skills: Exclusions::from(vec!["home".into()]),
        ..Default::default()
    };
    let rules = &mut settings.excluded_skills;
    rules.save_rule(None, Target::Name, "draft").unwrap();
    rules.save_rule(None, Target::Body, "private").unwrap();
    rules.body_hits = std::sync::Arc::new([("review".to_owned(), RuleMatch::Keyword(1))].into());
    let mut rows = Rows::default();
    let names = ["build", "home", "my-draft", "review"].map(str::to_string);
    include_known(Arc::make_mut(&mut rows.skills), names.iter());
    rows.update_exclusions(&settings.excluded_skills);
    rows.filter(settings.hide_excluded_skills);
    rows.select_matches(true);
    rows.query = "home".into();
    rows.review = Some(Review::Include);
    rows.filter(settings.hide_excluded_skills);
    assert_eq!(rows.visible, [1, 2, 3]);
    let (included, changed) = rows.exclusions_after(&settings.excluded_skills, None, false);
    rows.review = None;
    rows.query.clear();
    assert_eq!(changed, 3);
    assert!(!included.matches("my-draft") && !included.matches("review"));
    assert!(!included.matches("home"));
    assert_eq!(included.exceptions().len(), 2);
    assert_eq!(rows.exclusions_after(&included, None, false).1, 0);
    settings.hide_excluded_skills = true;
    rows.filter(settings.hide_excluded_skills);
    assert_eq!(rows.visible, [0]);
    assert_eq!(rows.selected, BTreeSet::from([0]));
    rows.scope = Scope::Excluded;
    rows.filter(settings.hide_excluded_skills);
    assert_eq!(rows.visible, [1, 2, 3]);
    settings.excluded_skills = included;
    rows.update_exclusions(&settings.excluded_skills);
    rows.filter(settings.hide_excluded_skills);
    assert!(rows.visible.is_empty());
    rows.scope = Scope::All;
    rows.filter(settings.hide_excluded_skills);
    assert_eq!(rows.visible, [0, 1, 2, 3]);
    rows.scope = Scope::Exceptions;
    rows.filter(settings.hide_excluded_skills);
    assert_eq!(rows.visible, [2, 3]);
    rows.query = "review".into();
    rows.filter(settings.hide_excluded_skills);
    assert_eq!(rows.visible, [3]);
    let (restored, changed) = rows.exclusions_after(&settings.excluded_skills, Some(3), true);
    assert_eq!(changed, 1);
    assert!(restored.matches("review"));
    assert!(!restored.matches("my-draft"));
    assert_eq!(restored.names().len(), 0);
}

#[test]
fn refresh_tracks_selected_skills_by_key_and_requires_every_copy_to_match() {
    use std::fs;

    let home = tempfile::tempdir().unwrap();
    let roots = [home.path().join("work"), home.path().join("home")];
    for root in &roots {
        for name in ["beta", "gamma", "gone"] {
            let dir = root.join(name);
            fs::create_dir_all(&dir).unwrap();
            fs::write(dir.join("SKILL.md"), name).unwrap();
        }
    }
    let rules = Exclusions::from(vec!["Beta".into()]);
    let mut rows = Rows::default();
    let mut skills = inventory(&roots, None).unwrap();
    rows.replace_skills(skills.clone(), &rules);
    rows.filter(false);
    rows.select_matches(true);
    assert_eq!(rows.selection().copies, 6);

    // beta の行番号が変わり、gamma は片方のコピーだけが変わる。
    skills.retain(|s| s.key != "gone");
    skills[1].locations.pop();
    include_known(&mut skills, ["alpha".to_owned()].iter());
    rows.replace_skills(skills, &rules);
    rows.filter(false);
    assert!(rows.is_selected(1));
    assert_eq!(rows.selected_skills().next().unwrap().key, "beta");
    assert_eq!(
        rows.selection(),
        &Selection {
            total: 1,
            visible: 1,
            copies: 2,
            excluded: 1,
            ..Selection::default()
        }
    );
    assert!(rows.selection().can_delete());
}

#[test]
fn selection_counts_follow_filters_rule_exceptions_and_body_updates() {
    let mut rules = Exclusions::from(vec!["manual".into()]);
    rules.save_rule(None, Target::Name, "draft").unwrap();
    rules.save_rule(None, Target::Body, "private").unwrap();
    rules.allow_exception("draft-ok");
    let mut skills = Vec::new();
    let names = ["draft", "draft-ok", "manual", "review"].map(str::to_owned);
    include_known(&mut skills, names.iter());
    let mut rows = Rows::default();
    rows.replace_skills(skills, &rules);
    rows.filter(false);
    rows.select_matches(true);
    assert_eq!(rows.totals().excluded, 2);
    assert_eq!(rows.totals().by_rule, 1);
    assert_eq!(
        rows.selection(),
        &Selection {
            total: 4,
            visible: 4,
            missing: 4,
            excluded: 2,
            by_rule: 1,
            copies: 0
        }
    );
    assert!(!rows.selection().can_delete());

    rows.query = "draft".into();
    rows.filter(false);
    rows.select_matches(false);
    assert_eq!(rows.selection().visible, 0);
    assert_eq!(rows.selection().total, 2);
    assert_eq!(rows.selection().by_rule, 0);

    // 同じ個別除外が本文にも一致した場合、除外数とルール一致数を区別する。
    rules.body_hits = Arc::new([("manual".to_owned(), RuleMatch::Keyword(1))].into());
    rows.update_exclusions(&rules);
    assert_eq!(rows.totals().excluded, 2);
    assert_eq!(rows.totals().by_rule, 2);
    assert_eq!(rows.selection().excluded, 1);
    assert_eq!(rows.selection().by_rule, 1);
    assert_eq!(rows.state(2).matched, Some(RuleMatch::Keyword(1)));

    rows.review = Some(Review::Include);
    rows.filter(false);
    assert_eq!(rows.visible(), [2]);
    assert_eq!(rows.selection().visible, 1);
    let (included, changed) = rows.exclusions_after(&rules, None, false);
    assert_eq!(changed, 1);
    assert!(included.is_exception("manual"));
    rows.update_exclusions(&included);
    assert_eq!(rows.totals().by_rule, 1);
    assert_eq!(rows.selection().excluded, 0);
    assert_eq!(rows.selection().by_rule, 0);
    rows.deselect(None);
    assert_eq!(rows.selection(), &Selection::default());
}
