//! The host chooses the tab and origin. This example never opens a disk profile.
#![forbid(unsafe_code)]
use waypoint_storage::{Batch, Op, Storage, Web};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut storage = Storage::private()?;
    let mut request = Batch::new(
        "https://tea.example/",
        vec![
            Op::Local {
                action: Web::Set("theme".into(), "night".into()),
            },
            Op::Local {
                action: Web::Get("theme".into()),
            },
        ],
    );
    request.tab = 7;
    let reply = storage.apply(request)?;
    assert_eq!(reply.results[1], "night");
    assert_eq!(reply.changes.len(), 1);
    println!("{}", serde_json::to_string(&reply)?);
    Ok(())
}
