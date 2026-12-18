fn main() -> tauri_build::Result<()> {
    tauri_build::try_build(tauri_build::Attributes::new().app_manifest(
        tauri_build::AppManifest::new().commands(&[
            "overlay_ready",
            "snapshot",
            "set_locked",
            "set_visible",
            "recover_topmost",
            "simulate_style_loss",
        ]),
    ))
}
