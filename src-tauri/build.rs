fn main() -> tauri_build::Result<()> {
    tauri_build::try_build(tauri_build::Attributes::new().app_manifest(
        tauri_build::AppManifest::new().commands(&[
            "overlay_ready",
            "overlay_status",
            "get_config",
            "update_config",
            "save_voice_overlay_position",
            "get_voice_snapshot",
            "get_source_status",
        ]),
    ))
}
