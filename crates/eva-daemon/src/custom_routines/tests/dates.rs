//! Schedules in the words of people, and the times they start at.
use super::*;

/// Central European time around New Year 2027: summer time from 28 March to 31 October.
fn europe(now: &str) -> FakeClock {
    let (winter, summer) = (FixedOffset::east_opt(3600).unwrap(), FixedOffset::east_opt(7200).unwrap());
    let (spring, fall) = (NaiveDate::from_ymd_opt(2027, 3, 28).unwrap(), NaiveDate::from_ymd_opt(2027, 10, 31).unwrap());
    FakeClock {
        now: RwLock::new(at(now)),
        tz_name: "Europe/Example".into(),
        resolver: Box::new(move |day, hour, minute| {
            let time = day.and_hms_opt(hour, minute, 0).unwrap();
            if day == spring && hour == 2 {
                return LocalResult::None;
            }
            if day == fall && hour == 2 {
                return LocalResult::Ambiguous(summer.from_local_datetime(&time).unwrap(), winter.from_local_datetime(&time).unwrap());
            }
            let is_summer = (day, hour) >= (spring, 3) && (day, hour) < (fall, 2);
            if is_summer { summer } else { winter }.from_local_datetime(&time)
        }),
        utc_offset: Box::new(move |instant| {
            if instant >= at("2027-03-28T01:00:00Z") && instant < at("2027-10-31T01:00:00Z") { summer } else { winter }
        }),
    }
}

fn at(time: &str) -> DateTime<Utc> {
    DateTime::parse_from_rfc3339(time).unwrap().to_utc()
}

fn plan(kind: ScheduleKind, on: &str, time: &str) -> RoutineSchedule {
    RoutineSchedule { kind, time: Some(time.into()), hours: None, when: None, on: Some(on.to_owned()).filter(|on| !on.is_empty()) }
}

fn next(clock: &FakeClock, schedule: &RoutineSchedule) -> Vec<String> {
    days::upcoming(schedule, None, clock).into_iter().map(|at| at[..16].replace('T', " ")).collect()
}

fn save(db: &EvaDb, clock: &FakeClock, schedule: serde_json::Value) -> Result<CustomRoutineView, String> {
    let input: RoutineInput = serde_json::from_value(json!({"name": "Rent", "prompt": "List what is due", "schedule": schedule})).unwrap();
    let mut valid = validate_input(db, &input, None).map_err(|e| e.message)?;
    can_start(db, None, &mut valid.schedule, clock)?;
    create_routine(db, valid, clock)
}

#[test]
fn a_sentence_becomes_the_schedule_that_it_says() {
    // A Tuesday, 11:00 at home.
    let clock = europe("2026-12-22T10:00:00Z");
    use ScheduleKind::*;
    for (text, kind, on, time, words, request) in [
        ("On the first Monday of each month at 9, list open invoices", Monthly, "first mon", "09:00", "On the first Monday of each month at 09:00", "List open invoices"),
        ("At 9 on the first Monday of every month list open invoices", Monthly, "first mon", "09:00", "On the first Monday of each month at 09:00", "List open invoices"),
        ("every second Monday of the month at 9 list open invoices", Monthly, "second mon", "09:00", "On the second Monday of each month at 09:00", "List open invoices"),
        ("on the first and third Thursday of each month write a summary", Monthly, "first thu,third thu", "08:00", "On the first Thursday and third Thursday of each month at 08:00", "Write a summary"),
        ("On the 1st and the 15th at 7:30, check the rent", Monthly, "1,15", "07:30", "On the 1st and 15th of each month at 07:30", "Check the rent"),
        ("Every month on the 31st check the rent", Monthly, "31", "08:00", "On the 31st of each month, or the last day of a shorter month, at 08:00", "Check the rent"),
        ("check the backup on the last day of the month at 18:00", Monthly, "last day", "18:00", "On the last day of each month at 18:00", "Check the backup"),
        ("At the end of each month, write a report", Monthly, "last day", "08:00", "On the last day of each month at 08:00", "Write a report"),
        ("every last Friday at 16:00 write a report", Monthly, "last fri", "16:00", "On the last Friday of each month at 16:00", "Write a report"),
        ("check the domain list each month", Monthly, "1", "08:00", "On the 1st of each month at 08:00", "Check the domain list"),
        ("check the domain list monthly", Monthly, "1", "08:00", "On the 1st of each month at 08:00", "Check the domain list"),
        ("Every second week on Friday at 9 check the news", Weekly, "fri every 2 weeks from 2026-12-25", "09:00", "Every 2 weeks on Friday at 09:00", "Check the news"),
        ("every other Tuesday at 9 check the news", Weekly, "tue every 2 weeks from 2026-12-29", "09:00", "Every 2 weeks on Tuesday at 09:00", "Check the news"),
        ("on Mondays and Thursdays every three weeks check the news", Weekly, "mon,thu every 3 weeks from 2026-12-24", "08:00", "Every 3 weeks on Monday and Thursday at 08:00", "Check the news"),
        ("every three hours between 9 and 18, read my mail", Daily, "", "09:00,12:00,15:00,18:00", "Every day, every 3 hours from 09:00 to 18:00", "Read my mail"),
        ("every hour from 9 to 17 on weekdays read my mail", Weekdays, "", "09:00,10:00,11:00,12:00,13:00,14:00,15:00,16:00,17:00", "Weekdays, every hour from 09:00 to 17:00", "Read my mail"),
        ("every weekday at 9, 13 and 16:30 read my mail", Weekdays, "", "09:00,13:00,16:30", "Weekdays at 09:00, 13:00 and 16:30", "Read my mail"),
        ("twice a day at 9 and 17, read my mail", Daily, "", "09:00,17:00", "Every day at 09:00 and 17:00", "Read my mail"),
        ("tomorrow at 9, once, remind me of the call", Once, "2026-12-23", "09:00", "Once on 2026-12-23 at 09:00", "Remind me of the call"),
        // What stands later in the sentence belongs to the request.
        ("every day at 8, list invoices due on the 1st and the 15th", Daily, "", "08:00", "Every day at 08:00", "List invoices due on the 1st and the 15th"),
        ("every day at 8, 3 lines about the news", Daily, "", "08:00", "Every day at 08:00", "3 lines about the news"),
        ("Summarize the month every Friday at 9", Weekly, "fri", "09:00", "Every Friday at 09:00", "Summarize the month"),
        ("every Friday at 9 send the monthly report", Weekly, "fri", "09:00", "Every Friday at 09:00", "Send the monthly report"),
    ] {
        let draft = parse_draft(text, &clock);
        let got = &draft.routine.schedule;
        assert_eq!((got.kind, got.on.as_deref().unwrap_or(""), got.time.as_deref().unwrap_or("")), (kind, on, time), "{text}");
        assert_eq!((draft.understood.as_str(), draft.routine.prompt.as_str()), (words, request), "{text}");
        assert!(!draft.unsure && draft.cannot.is_none(), "{text}");
        assert_eq!(draft.next.len(), if kind == Once { 1 } else { 3 }, "{text}");
    }
}

#[test]
fn a_rule_that_no_schedule_keeps_is_named_and_nothing_else_is_drafted() {
    let clock = europe("2026-12-22T10:00:00Z");
    for (text, rule) in [
        ("Every 90 minutes, check the build", "Every 90 minutes"),
        ("every second month on the 1st pay the rent", "every second month"),
        ("every other day at 9 water the plants", "every other day"),
        ("Every Monday except holidays at 9 check the news", "Every Monday except holidays"),
        ("every weekday at 9 until March, check the news", "every weekday at 9 until March"),
        ("every Monday at 9 and Thursday at 17:00, check the news", "every Monday at 9 and Thursday"),
        ("on the fifth Monday of each month check the news", "on the fifth Monday of each month"),
        ("on the first working day of each month check the news", "on the first working day of each month"),
        ("quarterly on Monday, check the numbers", "quarterly"),
        ("three times a day check the news", "three times a day"),
        ("every year, check the domain", "every year"),
    ] {
        let draft = parse_draft(text, &clock);
        assert_eq!(draft.cannot.as_deref(), Some(rule), "{text}");
        assert_eq!((draft.routine.schedule.kind, draft.unsure, draft.routine.prompt.as_str()), (ScheduleKind::Manual, true, text));
        assert!(draft.next.is_empty(), "{text}");
    }
    for text in ["summarize the weekly report", "list what each month cost", "read the first page of the last report"] {
        let draft = parse_draft(text, &clock);
        assert!(draft.unsure && draft.cannot.is_none(), "{text}");
    }
}

#[test]
fn a_rule_about_the_day_does_not_hide_in_the_request() {
    let monday = plan(ScheduleKind::Weekly, "mon", "09:00");
    for (request, rule) in [
        ("List open invoices. If today is not the first Monday of the month, do nothing.", "If today is not the first Monday"),
        ("Only on the first Monday of each month, list open invoices", "Only on the first Monday"),
        ("Every second week, list open invoices", "Every second week"),
        ("Check whether it is a public holiday; when it is a holiday, stop", "whether it is a public holiday"),
        ("On the 1st and the 15th, list open invoices", "On the 1st and the 15th"),
    ] {
        assert_eq!(spoken::hidden_rule(request, &monday).as_deref(), Some(rule), "{request}");
    }
    for request in [
        "List invoices that are due on the 1st and the 15th",
        "Say when it changed last week, and if it is new",
        "Read only the last report on the first page",
        "Every Monday, list open invoices",
    ] {
        assert_eq!(spoken::hidden_rule(request, &monday), None, "{request}");
    }
    let monthly = plan(ScheduleKind::Monthly, "first mon", "09:00");
    assert_eq!(spoken::hidden_rule("On the first Monday of each month, list open invoices", &monthly), None);
    let fortnight = plan(ScheduleKind::Weekly, "mon every 2 weeks from 2026-12-28", "09:00");
    assert_eq!(spoken::hidden_rule("Every second Monday, list open invoices", &fortnight), None);
}

#[test]
fn the_saved_form_reads_the_same_again() {
    for (said, saved) in [
        ("1st, 15th", "1,15"), ("15,1,1", "1,15"), ("the first and third Monday", "first mon,third mon"), ("last", "last day"),
        ("last friday, 31", "31,last fri"), ("1,first mon,last day", "1,first mon,last day"),
    ] {
        assert_eq!(days::monthly(said).as_deref(), Some(saved), "{said}");
        assert_eq!(days::monthly(saved).as_deref(), Some(saved));
    }
    for (said, saved) in [
        ("thu, monday", "mon,thu"), ("every second friday", "fri every 2 weeks"), ("mon,thu every week", "mon,thu"),
        ("mon every 3 weeks from 2026-12-28", "mon every 3 weeks from 2026-12-28"),
    ] {
        assert_eq!(days::weekly(said).as_deref(), Some(saved), "{said}");
        assert_eq!(days::weekly(saved).as_deref(), Some(saved));
    }
    assert_eq!(days::times("17:00, 9:00,09:00").as_deref(), Some("09:00,17:00"));
    for bad in ["", "0", "32", "fifth mon", "5th mon", "someday"] {
        assert_eq!(days::monthly(bad), None, "{bad}");
    }
    for bad in ["", "mon every 13 weeks", "every 2 weeks", "mon every 0 weeks", "mon from soon"] {
        assert_eq!(days::weekly(bad), None, "{bad}");
    }
    assert!(days::times("9").is_none() && days::times("09:00,").is_none() && days::times("24:00").is_none());
}

#[test]
fn the_next_dates_are_right_at_the_end_of_a_month_and_of_a_year() {
    let clock = europe("2027-01-31T08:00:00Z");
    let monthly = |on: &str| next(&clock, &plan(ScheduleKind::Monthly, on, "09:00"));
    // It is 09:00 now, so the time of today has come.
    assert_eq!(monthly("31"), ["2027-02-28 09:00", "2027-03-31 09:00", "2027-04-30 09:00"]);
    assert_eq!(monthly("30,31"), ["2027-02-28 09:00", "2027-03-30 09:00", "2027-03-31 09:00"]);
    assert_eq!(monthly("last day"), ["2027-02-28 09:00", "2027-03-31 09:00", "2027-04-30 09:00"]);
    assert_eq!(monthly("1,15"), ["2027-02-01 09:00", "2027-02-15 09:00", "2027-03-01 09:00"]);
    assert_eq!(monthly("first mon"), ["2027-02-01 09:00", "2027-03-01 09:00", "2027-04-05 09:00"]);
    assert_eq!(monthly("fourth sun,last sun"), ["2027-02-28 09:00", "2027-03-28 09:00", "2027-04-25 09:00"]);
    clock.set_utc(at("2028-02-01T08:00:00Z"));
    assert_eq!(next(&clock, &plan(ScheduleKind::Monthly, "30", "09:00"))[0], "2028-02-29 09:00");

    // Two weeks stay two weeks over a year with 53 weeks.
    clock.set_utc(at("2026-12-22T10:00:00Z"));
    let mut fortnight = plan(ScheduleKind::Weekly, "mon every 2 weeks", "09:00");
    days::settle(&mut fortnight, None, &clock);
    assert_eq!(next(&clock, &fortnight), ["2026-12-28 09:00", "2027-01-11 09:00", "2027-01-25 09:00"]);
    // Another day or time stays in the same weeks. A date that is named moves them.
    let mut changed = plan(ScheduleKind::Weekly, "mon,thu every 2 weeks", "10:00");
    days::settle(&mut changed, Some(&fortnight), &clock);
    assert_eq!(next(&clock, &changed), ["2026-12-28 10:00", "2026-12-31 10:00", "2027-01-11 10:00"]);
    let mut moved = plan(ScheduleKind::Weekly, "mon every 2 weeks from 2027-01-01", "09:00");
    days::settle(&mut moved, Some(&fortnight), &clock);
    assert_eq!(moved.on.as_deref(), Some("mon every 2 weeks from 2027-01-04"));
    let mut twelve = plan(ScheduleKind::Weekly, "tue every 12 weeks", "09:00");
    days::settle(&mut twelve, None, &clock);
    assert_eq!(next(&clock, &twelve), ["2026-12-29 09:00", "2027-03-23 09:00", "2027-06-15 09:00"]);
}

#[test]
fn a_change_to_summer_time_keeps_the_time_of_day_and_starts_nothing_twice() {
    let clock = europe("2027-03-27T12:00:00Z");
    let full = |schedule: &RoutineSchedule| days::upcoming(schedule, None, &clock);
    assert_eq!(
        full(&plan(ScheduleKind::Daily, "", "09:00")),
        ["2027-03-28T09:00:00+02:00", "2027-03-29T09:00:00+02:00", "2027-03-30T09:00:00+02:00"]
    );
    assert_eq!(full(&plan(ScheduleKind::Monthly, "last sun", "02:30"))[0], "2027-03-28T03:00:00+02:00");
    // 02:00 does not exist on that day, so it and 03:00 are one start.
    let hourly = plan(ScheduleKind::Daily, "", "01:00,02:00,03:00,04:00");
    assert_eq!(full(&hourly), ["2027-03-28T01:00:00+01:00", "2027-03-28T03:00:00+02:00", "2027-03-28T04:00:00+02:00"]);
    clock.set_utc(at("2027-03-28T01:00:00Z"));
    assert_eq!(days::latest(&clock, &hourly).unwrap().1, "2027-03-28-03:00");
    // Every 12 hours counts hours, so the clock shows another time afterwards.
    clock.set_utc(at("2027-03-27T20:00:00Z"));
    let hours = RoutineSchedule { kind: ScheduleKind::EveryHours, time: None, hours: Some(12), when: None, on: None };
    assert_eq!(full(&hours), ["2027-03-28T10:00:00+02:00", "2027-03-28T22:00:00+02:00", "2027-03-29T10:00:00+02:00"]);
    // An hour that comes twice in autumn is one start.
    clock.set_utc(at("2027-10-30T22:30:00Z"));
    assert_eq!(full(&plan(ScheduleKind::Daily, "", "02:30"))[..2], ["2027-10-31T02:30:00+02:00", "2027-11-01T02:30:00+01:00"]);
}

#[test]
fn a_monthly_routine_starts_on_its_day_once_and_records_one_missed_time() {
    let (dir, db) = temp_db();
    let clock = europe("2027-01-20T08:00:00Z");
    let cfg = Arc::new(EvaConfig::default());
    let runs = |id: &str| list_runs(&db, id, 10).into_iter().map(|r| (r.outcome, r.scheduled_for.unwrap_or_default())).collect::<Vec<_>>();
    let rent = save(&db, &clock, json!({"kind": "monthly", "on": "1st, 15th", "time": "9:00"})).unwrap();
    assert_eq!(rent.schedule.on.as_deref(), Some("1,15"));
    assert_eq!(rent.words.as_deref(), Some("On the 1st and 15th of each month at 09:00"));
    assert_eq!(rent.next_run_at.as_deref(), Some("2027-02-01T09:00:00+01:00"));
    // The 15th was before it was saved, so it was never due.
    assert!(tick_custom(&cfg, &db, &clock, None).is_empty());
    assert!(runs(&rent.id).is_empty());
    // Eva was off on the first of the month and comes back two days later.
    clock.set_utc(at("2027-02-03T08:00:00Z"));
    for _ in 0..2 {
        assert!(tick_custom(&cfg, &db, &clock, None).is_empty());
    }
    assert_eq!(runs(&rent.id), [("missed".to_owned(), "2027-02-01T09:00:00+01:00".to_owned())]);
    assert!(list_runs(&db, &rent.id, 1)[0].summary.contains("at 09:00"));

    let mail = save(&db, &clock, json!({"kind": "daily", "time": "09:00,12:00"})).unwrap();
    assert_eq!(mail.next_run_at.as_deref(), Some("2027-02-03T12:00:00+01:00"));
    let fortnight = save(&db, &clock, json!({"kind": "weekly", "on": "wed every 2 weeks", "time": "09:00"})).unwrap();
    assert_eq!(fortnight.schedule.on.as_deref(), Some("wed every 2 weeks from 2027-02-10"));
    // A change that says nothing about the first week keeps it.
    let body: RoutineInput = serde_json::from_value(json!({"name": "Rent", "prompt": "List", "schedule": {"kind": "weekly", "on": "wed every 2 weeks", "time": "10:00"}})).unwrap();
    clock.set_utc(at("2027-02-12T08:00:00Z"));
    let changed = change(None, &db, &fortnight.id, body, &clock, None, "owner").unwrap();
    assert_eq!(changed.schedule.on.as_deref(), Some("wed every 2 weeks from 2027-02-10"));
    assert_eq!(changed.next_run_at.as_deref(), Some("2027-02-24T10:00:00+01:00"));
    for (wrong, why) in [
        (json!({"kind": "monthly", "time": "09:00"}), "Choose days of the month"),
        (json!({"kind": "monthly", "on": "40", "time": "09:00"}), "Choose days of the month"),
        (json!({"kind": "monthly", "on": "1"}), "needs a time"),
        (json!({"kind": "daily", "time": "09:00,noon"}), "HH:MM"),
        (json!({"kind": "daily", "on": "1", "time": "09:00"}), "Only weekly, monthly"),
    ] {
        assert!(save(&db, &clock, wrong.clone()).unwrap_err().contains(why), "{wrong}");
    }
    let _ = std::fs::remove_dir_all(dir);
}
