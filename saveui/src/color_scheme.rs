//! Whether the Linux desktop asks for light or dark windows, from its settings
//! portal. winit reports this on Windows but not on Linux.

use crate::Shared;
use ashpd::desktop::settings::{ColorScheme, Settings};
use futures_util::StreamExt;
use std::sync::atomic::Ordering;

/// Keeps [`Shared::prefers_light`] up to date for as long as the app runs.
/// Without a portal, or a preference, it stays false: windows are dark.
pub fn watch(shared: Shared) {
    let _ = std::thread::Builder::new()
        .name("color-scheme".into())
        .spawn(move || {
            if let Ok(runtime) = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
            {
                let _ = runtime.block_on(run(&shared));
            }
        });
}

async fn run(shared: &Shared) -> ashpd::Result<()> {
    let set = |scheme| {
        let light = matches!(scheme, ColorScheme::PreferLight);
        if shared.prefers_light.swap(light, Ordering::SeqCst) != light {
            shared.wake();
        }
    };
    let settings = Settings::new().await?;
    // Listen first, so a change while reading isn't missed.
    let mut changes = settings.receive_color_scheme_changed().await?;
    if let Ok(scheme) = settings.color_scheme().await {
        set(scheme);
    }
    while let Some(scheme) = changes.next().await {
        set(scheme);
    }
    Ok(())
}
