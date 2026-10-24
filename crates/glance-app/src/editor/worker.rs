//! The background thread that renders the preview (always the newest request only).
use super::*;

pub(super) enum WorkerMsg {
    Render(u64, EditDoc),
    AutoLevels(EditDoc),
}

pub(super) enum WorkerOut {
    Rendered(u64, Arc<Rgba>),
    Levels([u8; 3], [u8; 3]),
}

/// Renders previews on a background thread, always the latest request only.
pub(super) struct Worker {
    pub(super) tx: Sender<WorkerMsg>,
    pub(super) rx: Receiver<WorkerOut>,
}

impl Worker {
    pub(super) fn start(src: Arc<Rgba>, wake: impl Fn() + Send + 'static) -> Self {
        let (tx, in_rx) = crossbeam_channel::unbounded::<WorkerMsg>();
        let (out_tx, rx) = crossbeam_channel::unbounded();
        let _ = std::thread::Builder::new()
            .name("editor-preview".into())
            .spawn(move || {
                let mut base_cache: Option<(Vec<RasterOp>, Arc<Rgba>)> = None;
                while let Ok(first) = in_rx.recv() {
                    // Skip to the newest render request; keep other messages in order.
                    let mut msgs = vec![first];
                    msgs.extend(in_rx.try_iter());
                    let last_render = msgs.iter().rposition(|m| matches!(m, WorkerMsg::Render(..)));
                    for (i, m) in msgs.into_iter().enumerate() {
                        let doc = match &m {
                            WorkerMsg::Render(_, d) | WorkerMsg::AutoLevels(d) => d,
                        };
                        let base = match &base_cache {
                            Some((ops, img)) if *ops == doc.ops => Arc::clone(img),
                            _ => {
                                let img = Arc::new(doc.render_base(&src));
                                base_cache = Some((doc.ops.clone(), Arc::clone(&img)));
                                img
                            }
                        };
                        match m {
                            WorkerMsg::Render(generation, doc) if Some(i) == last_render => {
                                let out = Arc::new(doc.render_adjusted(&base));
                                let _ = out_tx.send(WorkerOut::Rendered(generation, out));
                            }
                            WorkerMsg::Render(..) => {}
                            WorkerMsg::AutoLevels(_) => {
                                let (b, w) = auto_levels(&base, 0.005);
                                let _ = out_tx.send(WorkerOut::Levels(b, w));
                            }
                        }
                        wake();
                    }
                }
            });
        Self { tx, rx }
    }
}
