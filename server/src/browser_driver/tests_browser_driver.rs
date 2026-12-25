use super::*;
use serde_json::json;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

struct MockBrowserDriver {
    kind: BrowserDriverKind,
    calls: AtomicUsize,
    handed_off: AtomicBool,
}

impl MockBrowserDriver {
    fn new(kind: BrowserDriverKind) -> Self {
        Self {
            kind,
            calls: AtomicUsize::new(0),
            handed_off: AtomicBool::new(false),
        }
    }

    fn record(&self) {
        self.calls.fetch_add(1, Ordering::SeqCst);
    }
}

#[async_trait]
impl BrowserDriver for MockBrowserDriver {
    fn kind(&self) -> BrowserDriverKind {
        self.kind
    }

    async fn open(&self, url: &str, _cookie: &str) -> Result<Value> {
        self.record();
        Ok(json!({ "ok": true, "url": url }))
    }

    async fn evaluate(&self, script: &str) -> Result<Value> {
        self.record();
        Ok(json!({ "evaluated": script.len() }))
    }

    async fn collect_once(&self) -> Result<Value> {
        self.record();
        Ok(json!({ "items": [] }))
    }

    async fn scroll_once(&self) -> Result<Value> {
        self.record();
        Ok(json!({ "scrolled": true }))
    }

    async fn scroll_wheel(&self, _delta_y: f64) -> Result<Value> {
        self.record();
        Ok(json!({ "scrolled": true }))
    }

    async fn enrich_maozi_panel(&self) -> Result<Value> {
        self.record();
        Ok(json!({ "enriched": true }))
    }

    async fn get_cookies(&self) -> Result<Value> {
        self.record();
        Ok(json!([]))
    }

    async fn close_window(&self) -> Result<Value> {
        self.record();
        Ok(json!({ "closed": true }))
    }

    async fn maozi_login(&self, _phone: &str, _password: &str, _max_wait: u64) -> Result<Value> {
        self.record();
        Ok(json!({ "ok": true }))
    }

    async fn source_open(&self, _cookie: &str) -> Result<Value> {
        self.record();
        Ok(json!({ "ok": true }))
    }

    async fn source_navigate(&self, url: &str) -> Result<Value> {
        self.record();
        Ok(json!({ "url": url }))
    }

    async fn source_evaluate(&self, _script: &str) -> Result<Value> {
        self.record();
        Ok(json!({ "ok": true }))
    }

    async fn source_extract_detail(&self) -> Result<Value> {
        self.record();
        Ok(json!({ "detail": {} }))
    }

    async fn source_close(&self) -> Result<Value> {
        self.record();
        Ok(json!({ "closed": true }))
    }

    async fn pdd_source_open(&self, _cookie: &str) -> Result<Value> {
        self.record();
        Ok(json!({ "ok": true }))
    }

    async fn pdd_source_navigate(&self, url: &str) -> Result<Value> {
        self.record();
        Ok(json!({ "url": url }))
    }

    async fn pdd_source_navigate_force(&self, url: &str) -> Result<Value> {
        self.record();
        Ok(json!({ "url": url, "forced": true }))
    }

    async fn pdd_source_evaluate(&self, _script: &str) -> Result<Value> {
        self.record();
        Ok(json!({ "ok": true }))
    }

    async fn pdd_source_extract_detail(&self) -> Result<Value> {
        self.record();
        Ok(json!({ "detail": {} }))
    }

    async fn pdd_source_image_search(&self, image_url: &str) -> Result<Value> {
        self.record();
        Ok(json!({ "image_url": image_url }))
    }

    async fn pdd_check_login(&self) -> Result<Value> {
        self.record();
        Ok(json!({ "logged_in": true }))
    }

    async fn pdd_source_close(&self) -> Result<Value> {
        self.record();
        Ok(json!({ "closed": true }))
    }

    async fn pdd_source_reset(&self) -> Result<Value> {
        self.record();
        Ok(json!({ "reset": true }))
    }

    async fn restart_session(&self) -> Result<()> {
        self.record();
        Ok(())
    }

    async fn ping(&self) -> Result<Value> {
        self.record();
        Ok(json!({ "pong": true }))
    }

    async fn health_check(&self) -> Result<DriverHealthStatus> {
        self.record();
        Ok(DriverHealthStatus {
            kind: self.kind,
            available: true,
            version: Some("mock-1.0".to_string()),
            detail: None,
        })
    }

    async fn kill(&self) -> Result<()> {
        self.record();
        Ok(())
    }

    async fn close(&self) -> Result<()> {
        self.record();
        Ok(())
    }

    async fn hand_off(&self, _reason: &str) -> Result<()> {
        self.record();
        self.handed_off.store(true, Ordering::SeqCst);
        Ok(())
    }

    async fn wait_for_control(&self, _timeout_secs: u64) -> Result<()> {
        self.record();
        self.handed_off.store(false, Ordering::SeqCst);
        Ok(())
    }
}

#[test]
fn kind_from_str_lossy_and_serde() {
    assert_eq!(
        BrowserDriverKind::from_str_lossy("electron"),
        Some(BrowserDriverKind::Electron)
    );
    assert_eq!(
        BrowserDriverKind::from_str_lossy("EGOLITE"),
        Some(BrowserDriverKind::EgoLite)
    );
    assert_eq!(
        BrowserDriverKind::from_str_lossy("ego-lite"),
        Some(BrowserDriverKind::EgoLite)
    );
    assert_eq!(BrowserDriverKind::from_str_lossy("unknown"), None);

    let json = serde_json::to_string(&BrowserDriverKind::EgoLite).expect("serialize");
    assert_eq!(json, "\"egolite\"");
    let parsed: BrowserDriverKind = serde_json::from_str("\"electron\"").expect("deserialize");
    assert_eq!(parsed, BrowserDriverKind::Electron);
}

#[tokio::test]
async fn factory_launch_dispatches_by_kind() {
    let mut cfg = BrowserDriverConfig::default();
    cfg.electron_app_path = "/nonexistent/electron-app-path".to_string();

    let err_electron = match BrowserDriverFactory::launch(BrowserDriverKind::Electron, &cfg).await {
        Ok(_) => panic!("expected Err for nonexistent electron_app_path"),
        Err(e) => e,
    };
    assert!(!err_electron.to_string().is_empty());

    match BrowserDriverFactory::launch(BrowserDriverKind::EgoLite, &cfg).await {
        Ok(driver) => assert_eq!(driver.kind(), BrowserDriverKind::EgoLite),
        Err(e) => assert!(e.to_string().contains("EgoLite")),
    }
}

#[tokio::test]
async fn mock_driver_trait_object_works() {
    let driver: Arc<dyn BrowserDriver> =
        Arc::new(MockBrowserDriver::new(BrowserDriverKind::EgoLite));
    assert_eq!(driver.kind(), BrowserDriverKind::EgoLite);

    let open_res = driver.open("https://www.ozon.ru", "").await.expect("open");
    assert_eq!(open_res["ok"], true);

    let ping_res = driver.ping().await.expect("ping");
    assert_eq!(ping_res["pong"], true);

    let health = driver.health_check().await.expect("health");
    assert!(health.available);

    driver.hand_off("captcha").await.expect("hand_off");
    driver.wait_for_control(30).await.expect("wait_for_control");
    driver.close().await.expect("close");
}
