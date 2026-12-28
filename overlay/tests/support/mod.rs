use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use rusqlite::Connection;

static NEXT_DB: AtomicU64 = AtomicU64::new(0);

pub struct DemoDb {
    path: PathBuf,
}

impl DemoDb {
    pub fn new() -> Self {
        let id = NEXT_DB.fetch_add(1, Ordering::Relaxed);
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let path = std::env::temp_dir().join(format!(
            "mtga-overlay-demo-{}-{}-{}.db",
            std::process::id(),
            id,
            nanos
        ));
        let conn = Connection::open(&path).unwrap();
        conn.execute_batch(include_str!("../../../catalog/schema.sql"))
            .unwrap();
        conn.execute_batch(include_str!("../../../fixtures/demo.sql"))
            .unwrap();
        Self { path }
    }

    pub fn path(&self) -> &Path {
        &self.path
    }
}

impl Drop for DemoDb {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.path);
    }
}
