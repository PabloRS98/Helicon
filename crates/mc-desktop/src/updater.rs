pub use mc_core::updater::*;

#[cfg(feature = "gui")]
mod gui_impl {
    use mc_core::config::BootstrapConfig;
    use mc_core::updater::{
        create_pre_update_backup, latest_pre_update_backup, restore_pre_update_backup,
        self_update_blocked_reason, UpdateInfo, GITHUB_RELEASES_PAGE_URL,
    };
    use mc_server::{DesktopUpdaterBridge, UpdateFuture};
    use std::sync::{Arc, RwLock};
    use tauri::AppHandle;
    use tauri_plugin_dialog::{DialogExt, MessageDialogButtons, MessageDialogKind};
    use tauri_plugin_updater::UpdaterExt;

    /// Puente único que conecta el botón «Buscar actualizaciones» de Ajustes
    /// con el actualizador oficial firmado de Tauri v2 (`tauri-plugin-updater`).
    #[derive(Clone)]
    pub struct TauriUpdaterBridge {
        handle: Arc<RwLock<Option<AppHandle>>>,
        bootstrap: Arc<RwLock<BootstrapConfig>>,
    }

    impl TauriUpdaterBridge {
        pub fn new(bootstrap: Arc<RwLock<BootstrapConfig>>) -> Self {
            Self {
                handle: Arc::new(RwLock::new(None)),
                bootstrap,
            }
        }

        pub fn attach_handle(&self, app: AppHandle) {
            if let Ok(mut g) = self.handle.write() {
                *g = Some(app);
            }
        }

        fn get_handle(&self) -> Result<AppHandle, String> {
            self.handle
                .read()
                .ok()
                .and_then(|g| g.clone())
                .ok_or_else(|| "La ventana de escritorio aún no está lista.".to_string())
        }
    }

    impl DesktopUpdaterBridge for TauriUpdaterBridge {
        fn check_for_updates(&self) -> UpdateFuture<Result<UpdateInfo, String>> {
            let handle_res = self.get_handle();
            Box::pin(async move {
                let app = handle_res?;
                check_signed_update(&app).await
            })
        }

        fn prompt_and_install(
            &self,
            _target_version: String,
        ) -> UpdateFuture<Result<bool, String>> {
            let handle_res = self.get_handle();
            let bs = self.bootstrap.read().map(|g| g.clone()).unwrap_or_default();
            Box::pin(async move {
                let app = handle_res?;
                prompt_backup_and_install(&app, &bs).await
            })
        }
    }

    pub async fn check_signed_update(app: &AppHandle) -> Result<UpdateInfo, String> {
        let current = app.package_info().version.to_string();
        let updater = app
            .updater()
            .map_err(|e| format!("No se pudo inicializar el actualizador firmado: {e}"))?;
        match updater.check().await {
            Ok(Some(update)) => Ok(UpdateInfo {
                current_version: current,
                latest_version: update.version,
                has_update: true,
                release_url: GITHUB_RELEASES_PAGE_URL.to_string(),
                release_notes: update.body,
            }),
            Ok(None) => Ok(UpdateInfo {
                current_version: current.clone(),
                latest_version: current,
                has_update: false,
                release_url: GITHUB_RELEASES_PAGE_URL.to_string(),
                release_notes: None,
            }),
            Err(e) => Err(format!(
                "No se pudo comprobar actualizaciones firmadas: {e}"
            )),
        }
    }

    /// Pregunta «¿Actualizar?», hace copia de seguridad obligatoria **fuera** de la carpeta del programa,
    /// y solo si la copia sale bien descarga, verifica firma Ed25519, instala y reinicia.
    pub async fn prompt_backup_and_install(
        app: &AppHandle,
        bootstrap: &BootstrapConfig,
    ) -> Result<bool, String> {
        let exe = std::env::current_exe()
            .map_err(|e| format!("No se pudo localizar el ejecutable actual: {e}"))?;
        if let Some(reason) = self_update_blocked_reason(&exe) {
            return Err(reason);
        }

        let updater = app
            .updater()
            .map_err(|e| format!("No se pudo inicializar el actualizador firmado: {e}"))?;
        let Some(update) = updater
            .check()
            .await
            .map_err(|e| format!("Error consultando la actualización firmada: {e}"))?
        else {
            return Ok(false);
        };

        let target_ver = update.version.clone();
        let current_ver = app.package_info().version.to_string();
        let msg = format!(
            "Hay una nueva versión de Helicon (v{target_ver}; actual: v{current_ver}).\n\nSe guardará una copia de seguridad de tus datos fuera de la carpeta del programa antes de instalar.\n\n¿Actualizar ahora?"
        );

        let app_for_dialog = app.clone();
        let confirmed = tokio::task::spawn_blocking(move || {
            app_for_dialog
                .dialog()
                .message(msg)
                .title("¿Actualizar?")
                .kind(MessageDialogKind::Info)
                .buttons(MessageDialogButtons::OkCancelCustom(
                    "Actualizar".to_string(),
                    "Cancelar".to_string(),
                ))
                .blocking_show()
        })
        .await
        .map_err(|e| format!("Error mostrando diálogo de confirmación: {e}"))?;

        if !confirmed {
            return Ok(false);
        }

        // Copia de seguridad obligatoria ANTES de actualizar; si falla, se aborta.
        let data_dir = bootstrap.data_dir.clone();
        let backups_dir = bootstrap.backups_dir.clone();
        let bs_path = BootstrapConfig::default_path();
        let exe_dir = exe.parent().map(|p| p.to_path_buf());
        let target_for_bk = target_ver.clone();
        let backup_res = tokio::task::spawn_blocking(move || {
            create_pre_update_backup(
                &data_dir,
                &backups_dir,
                Some(&bs_path),
                &current_ver,
                Some(&target_for_bk),
                exe_dir.as_deref(),
            )
        })
        .await
        .map_err(|e| format!("Error en hilo de copia de seguridad: {e}"))?;

        if let Err(err) = backup_res {
            let app_err = app.clone();
            let err_msg = format!(
                "No se pudo crear la copia de seguridad de tus datos, así que NO se ha actualizado:\n\n{err}"
            );
            let _ = tokio::task::spawn_blocking(move || {
                app_err
                    .dialog()
                    .message(err_msg)
                    .title("Actualización cancelada")
                    .kind(MessageDialogKind::Error)
                    .blocking_show();
            })
            .await;
            return Err(err);
        }

        update
            .download_and_install(|_, _| {}, || {})
            .await
            .map_err(|e| {
                format!("No se pudo descargar o verificar la actualización firmada: {e}")
            })?;

        app.restart();
    }

    /// Permite restaurar la última copia previa desde la bandeja del sistema.
    pub fn prompt_and_restore_backup(app: &AppHandle, bootstrap: &BootstrapConfig) {
        let Some(info) = latest_pre_update_backup(&bootstrap.backups_dir) else {
            app.dialog()
                .message("No hay ninguna copia previa a una actualización en la carpeta de copias.")
                .title("Sin copia previa")
                .kind(MessageDialogKind::Info)
                .blocking_show();
            return;
        };

        let msg = format!(
            "Se va a restaurar la base de datos y las portadas de la copia previa (v{}, fecha: {}).\n\nAntes se guardará una copia de seguridad de tus datos actuales.\n\n¿Restaurar y reiniciar Helicon?",
            info.previous_version, info.created_at
        );
        let confirmed = app
            .dialog()
            .message(msg)
            .title("Restaurar datos previos")
            .kind(MessageDialogKind::Warning)
            .buttons(MessageDialogButtons::OkCancelCustom(
                "Restaurar".to_string(),
                "Cancelar".to_string(),
            ))
            .blocking_show();
        if !confirmed {
            return;
        }

        let bs_path = BootstrapConfig::default_path();
        match restore_pre_update_backup(&bootstrap.data_dir, &bootstrap.backups_dir, Some(&bs_path))
        {
            Ok(_) => {
                app.dialog()
                    .message("Datos restaurados correctamente. Helicon se va a reiniciar.")
                    .title("Restauración completada")
                    .kind(MessageDialogKind::Info)
                    .blocking_show();
                app.restart();
            }
            Err(e) => {
                app.dialog()
                    .message(format!("No se pudo restaurar la copia:\n\n{e}"))
                    .title("Error restaurando copia")
                    .kind(MessageDialogKind::Error)
                    .blocking_show();
            }
        }
    }
}

#[cfg(feature = "gui")]
pub use gui_impl::{
    check_signed_update, prompt_and_restore_backup, prompt_backup_and_install, TauriUpdaterBridge,
};
