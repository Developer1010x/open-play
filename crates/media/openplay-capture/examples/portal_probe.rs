//! Runs the real XDG Desktop Portal twice, to check that the screen choice is
//! remembered between sessions.
//!
//! The first session shows the desktop's screen-selection dialog (unless a
//! choice is already saved). The second one must not show it, because it passes
//! back the token saved by the first. A unit test cannot check this, as it
//! depends on the portal backend which the desktop is running.
//!
//! ```console
//! cargo run -p openplay-capture --example portal_probe            # two sessions
//! cargo run -p openplay-capture --example portal_probe -- --forget  # picker again first
//! cargo run -p openplay-capture --example portal_probe -- --second-screen  # virtual monitor
//! ```
//!
//! Works on Linux only. On other platforms it just prints that.

#[cfg(target_os = "linux")]
#[tokio::main]
async fn main() {
    use openplay_capture::{forget_screen_choice, CaptureSession};

    if std::env::args().any(|a| a == "--forget") {
        match forget_screen_choice() {
            Ok(true) => println!("── forgot the remembered screen"),
            Ok(false) => println!("── nothing was remembered"),
            Err(e) => println!("── could not forget: {e}"),
        }
    }

    if std::env::args().any(|a| a == "--second-screen") {
        println!("── asking the desktop for a second screen");
        match CaptureSession::start_second_screen(None).await {
            Ok(session) => {
                let src = session.primary_source().expect("portal returned a stream");
                println!(
                    "   ✅ node {} {}x{}",
                    src.node_id,
                    src.width.unwrap_or(0),
                    src.height.unwrap_or(0)
                );
                tokio::time::sleep(std::time::Duration::from_secs(5)).await;
            }
            Err(e) => {
                println!("   ❌ {e}");
                std::process::exit(1);
            }
        }
        return;
    }

    for attempt in 1..=2 {
        println!("── session {attempt} (the picker should appear at most once)");
        match CaptureSession::start().await {
            Ok(session) => {
                let src = session.primary_source().expect("portal returned a stream");
                println!(
                    "   ✅ node {} {}x{}",
                    src.node_id,
                    src.width.unwrap_or(0),
                    src.height.unwrap_or(0)
                );
            }
            Err(e) => {
                println!("   ❌ {e}");
                std::process::exit(1);
            }
        }
    }
    println!("── done: two sessions, one dialog at most");
}

#[cfg(not(target_os = "linux"))]
fn main() {
    println!("portal_probe is Linux-only: there is no portal to drive here.");
}
