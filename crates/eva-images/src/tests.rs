use super::*;
use std::cell::Cell;

#[derive(Default)]
struct Fake {
    used: Cell<u16>,
    off: Cell<bool>,
    refuse: bool,
}

impl Host for Fake {
    fn settings(&self) -> Option<Settings> {
        (!self.off.get()).then_some(Settings {
            project: "demo-project".into(),
            adc_file: None,
            choice: Choice {
                model: Model::Banana,
                daily_limit: 1,
                ..Default::default()
            },
        })
    }
    fn reserve(&self, _: u16) -> Result<(), &'static str> {
        self.used.set(self.used.get() + 1);
        Ok(())
    }
    fn draw(&self, _: &Settings, _: &Request, _: &AtomicBool, _: &dyn Fn() -> bool) -> Result<Vec<u8>, &'static str> {
        if self.refuse {
            return Err(FAILED);
        }
        self.off.set(true);
        Ok(vec![1])
    }
}

#[test]
fn validate_and_check_grants_before_billing_and_recheck_afterwards() {
    let host = Fake::default();
    let cancel = AtomicBool::new(false);
    for args in [
        json!({"prompt":""}),
        json!({"prompt":"a".repeat(2001)}),
        json!({"prompt":"tree","image":"a.png"}),
        json!({"prompt":"tree","url":"other"}),
        json!({"prompt":"tree","recipient":"other"}),
        json!({"prompt":"tree","aspect_ratio":"1:4"}),
        json!({"prompt":"tree","model":"other"}),
        json!({"prompt":"tree","project":"other"}),
    ] {
        assert_eq!(
            run(&host, Audience::Native, &args, &cancel).unwrap_err(),
            INVALID
        );
    }
    let args = json!({"prompt":"Pine tree"});
    for audience in [Audience::Mcp, Audience::WhatsApp] {
        assert_eq!(run(&host, audience, &args, &cancel).unwrap_err(), OFF);
    }
    assert_eq!(
        run(&host, Audience::Native, &args, &AtomicBool::new(true)).unwrap_err(),
        STOPPED
    );
    assert_eq!(host.used.get(), 0);
    assert_eq!(
        run(&host, Audience::Native, &args, &cancel).unwrap_err(),
        OFF
    );
    assert_eq!(host.used.get(), 1);

    let failed = Fake {
        refuse: true,
        ..Default::default()
    };
    assert_eq!(
        run(&failed, Audience::Native, &args, &cancel).unwrap_err(),
        FAILED
    );
    assert_eq!(failed.used.get(), 1);
}

#[test]
fn pending_phone_images_cannot_move_to_a_replacement_grant_or_bill_a_revoked_sender() {
    let home = tempfile::tempdir().unwrap();
    let dir = home.path();
    let choice = Choice { model: Model::Automatic, whatsapp: true, ..Default::default() };
    let mut saved = save(dir, choice, None, None).unwrap();
    let grant = Grant::read(dir, Audience::WhatsApp).unwrap();
    let args = json!({"kind":"image","prompt":"A lighthouse"});
    let cancel = AtomicBool::new(false);
    assert_eq!(grant.reply(dir, &args, &cancel, &|| false).unwrap_err(), OFF);
    saved.whatsapp = false;
    saved = save(dir, saved, None, None).unwrap();
    saved.whatsapp = true;
    save(dir, saved, None, None).unwrap();
    assert!(enabled(dir, Audience::WhatsApp));
    assert_eq!(grant.reply(dir, &args, &cancel, &|| panic!("stale grant")).unwrap_err(), OFF);
    assert!(!dir.join("image-usage").exists());
}

#[test]
fn a_shared_limit_survives_restarts_and_concurrent_callers() {
    let home = tempfile::tempdir().unwrap();
    let dir = home.path();
    assert!(!enabled(dir, Audience::Native));
    let file = dir.join(CONFIG);
    std::fs::write(
        &file,
        r#"{"project":"demo-project","daily_limit":2,"mcp":true,"model":"gemini-nano-banana-3","whatsapp":false,"revision":1}"#,
    )
    .unwrap();
    assert!(enabled(dir, Audience::Mcp));
    assert!(!enabled(dir, Audience::WhatsApp));
    std::thread::scope(|s| {
        let calls: Vec<_> = (0..12)
            .map(|_| s.spawn(|| Computer(dir).reserve(2)))
            .collect();
        assert_eq!(
            calls
                .into_iter()
                .map(|t| t.join().unwrap())
                .filter(Result::is_ok)
                .count(),
            2
        );
    });
    let args = json!({"kind":"image","prompt":"A small penguin."});
    assert_eq!(
        reply(dir, Audience::Mcp, &args, &AtomicBool::new(false)).unwrap_err(),
        LIMIT
    );
    std::fs::write(&file, r#"{"project":"demo-project/other","daily_limit":1}"#).unwrap();
    assert!(!enabled(dir, Audience::Native));
}
