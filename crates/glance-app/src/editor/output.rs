//! Saving the result and copying it to the clipboard.
use super::*;

impl Editor {
    /// Renders at full resolution on a background thread and writes the file.
    pub(super) fn save(&mut self, env: &mut Env<'_>, overwrite: bool) {
        if self.saving.is_some() || self.loaded.is_none() {
            return;
        }
        let doc = self.doc.clone();
        let source = self.path.clone();
        let target = if overwrite {
            source.clone()
        } else {
            glance_core::edits::copy_path(&source, &env.settings.editor.copy_template)
        };
        let quality = env.settings.editor.jpeg_quality;
        let backup_dir = env.backup_dir.clone();
        let (tx, rx) = crossbeam_channel::bounded(1);
        let ctx = env.ctx_cell.get().cloned();
        let _ = std::thread::Builder::new().name("editor-save".into()).spawn(move || {
            let res = (|| -> Result<PathBuf, String> {
                let full = glance_imaging::decode::decode_still(&source, None).map_err(|e| e.short_reason())?;
                let out = doc.render(&full.image);
                let exif = glance_imaging::edit::save::exif_for_copy(&source);
                let bytes =
                    glance_imaging::edit::save::encode_for(&out, &target, quality, exif).map_err(|e| e.to_string())?;
                if overwrite {
                    glance_core::edits::backup_original(&source, &backup_dir)
                        .map_err(|e| format!("резервная копия: {e}"))?;
                }
                glance_core::edits::write_atomic(&target, &bytes).map_err(|e| e.to_string())?;
                Ok(target)
            })();
            let _ = tx.send(res);
            if let Some(c) = ctx {
                c.request_repaint();
            }
        });
        self.saving = Some(rx);
    }

    pub(super) fn copy_result(&self, env: &mut Env<'_>) {
        if self.loaded.is_none() {
            return;
        }
        let doc = self.doc.clone();
        let source = self.path.clone();
        let tx = env.msgs.clone();
        let ctx = env.ctx_cell.get().cloned();
        let _ = std::thread::Builder::new().name("editor-copy".into()).spawn(move || {
            let msg = match glance_imaging::decode::decode_still(&source, None) {
                Ok(full) => AppMsg::ClipboardImage(doc.render(&full.image)),
                Err(e) => AppMsg::Toast(format!("Не удалось скопировать: {}", e.short_reason())),
            };
            let _ = tx.send(msg);
            if let Some(c) = ctx {
                c.request_repaint();
            }
        });
    }
}
