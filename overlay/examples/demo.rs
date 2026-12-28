use std::error::Error;

#[path = "../tests/support/mod.rs"]
mod support;

fn main() -> Result<(), Box<dyn Error>> {
    let db = support::DemoDb::new();
    overlay::replay::run(db.path(), include_bytes!("../../fixtures/match.log"))
}
