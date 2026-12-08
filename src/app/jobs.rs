//! Trabajos en segundo plano, avisos de estado y pila de deshacer.
//!
//! Cada trabajo corre en su propio hilo del sistema: las operaciones de ficheros hacen I/O
//! bloqueante (una copia de 50 GB puede durar minutos) y no deben ocupar los hilos del
//! executor de GPUI, que también listan directorios.

use std::{ffi::OsStr, future::Future, time::Duration};

use futures::channel::oneshot;
use gpui::{Context, Task};

use super::{Explorer, Modal};
use crate::{
    ops::{self, Op, OpError},
    undo::{MAX_UNDO, Undo, UndoKind},
};

const NOTICE_TTL: Duration = Duration::from_secs(5);

/// Trabajo en background: una operación, un deshacer o una descarga.
#[derive(Clone, Copy)]
pub enum Job {
    Op(Op),
    Undo(UndoKind),
    Redo(UndoKind),
    Download,
    Compress,
    Extract,
    /// Fuera de local, crear carpeta y renombrar también van en background.
    NewFolder,
    Rename,
}

impl Job {
    /// Nombre estable para la telemetría.
    pub fn name(&self) -> String {
        match self {
            Job::Op(op) => format!("{op:?}").to_lowercase(),
            Job::Undo(kind) => format!("undo_{kind:?}").to_lowercase(),
            Job::Redo(kind) => format!("redo_{kind:?}").to_lowercase(),
            Job::Download => "download".into(),
            Job::Compress => "compress".into(),
            Job::Extract => "extract".into(),
            Job::NewFolder => "new_folder".into(),
            Job::Rename => "rename".into(),
        }
    }
}

/// Fin de un trabajo: duración, bytes y el tipo de cada error (sin los nombres, que ya
/// van en `error_notice`).
fn log_job_end(running: &Running, report: &ops::Report) {
    use std::sync::atomic::Ordering;
    let took = running.started.elapsed();
    let bytes = running.progress.bytes.load(Ordering::Relaxed);
    let errors: Vec<String> = report
        .errors
        .iter()
        .take(20)
        .map(|error| match error {
            OpError::IntoItself(_) => "into_itself".into(),
            OpError::Exists(_) => "exists".into(),
            OpError::Io(_, e) => match e.raw_os_error() {
                Some(code) => format!("{:?}/os{code}", e.kind()),
                None => format!("{:?}", e.kind()),
            },
            OpError::Trash(..) => "trash".into(),
        })
        .collect();
    crate::telemetry::event(
        "job_end",
        serde_json::json!({
            "id": running.id,
            "job": running.job.name(),
            "n": running.n,
            "done": report.done,
            "bytes": bytes,
            "ms": crate::telemetry::ms(took),
            "mb_s": (took.as_secs_f64() > 0.0).then(|| ((bytes as f64 / 1e6 / took.as_secs_f64()) * 10.).round() / 10.),
            "cancelled": running.progress.is_cancelled(),
            "errors": report.errors.len(),
            "error_kinds": errors,
        }),
    );
}

pub enum Notice {
    Done(Op, usize),
    Undone(UndoKind),
    Redone(UndoKind),
    Downloaded(usize),
    /// Informativo (gris): "Nada que deshacer".
    Info(&'static str),
    Error(String),
}

/// Un trabajo en marcha. Puede haber varios a la vez, cada uno en su hilo.
pub struct Running {
    pub id: u64,
    pub job: Job,
    /// Elementos que trata.
    pub n: usize,
    /// Bytes y cancelación de este trabajo.
    pub progress: ops::Progress,
    /// Para estimar el tiempo restante.
    pub started: std::time::Instant,
}

#[derive(Default)]
pub struct Jobs {
    /// Trabajos en curso, por orden de inicio.
    pub busy: Vec<Running>,
    pub undo: Vec<Undo>,
    /// Lo deshecho, para rehacer. Cualquier acción nueva lo vacía.
    pub redo: Vec<Undo>,
    next_id: u64,
    /// Progreso del próximo trabajo: quien lo lanza lo clona para el hilo de trabajo y
    /// [`Explorer::run_job`] se lo lleva al trabajo en marcha (y deja uno nuevo aquí).
    pub progress: ops::Progress,
    /// La lista de trabajos en curso está desplegada en el pie.
    pub expanded: bool,
    pub retry_paste: Option<ops::Retry>,
    pub notice: Option<Notice>,
    notice_task: Option<Task<()>>,
}

impl Jobs {
    /// Acción nueva del usuario: se apila para deshacer y ya no se puede rehacer lo anterior.
    pub fn push_undo(&mut self, u: Undo) {
        self.redo.clear();
        self.push_undo_keeping_redo(u);
    }

    fn push_undo_keeping_redo(&mut self, u: Undo) {
        self.undo.push(u);
        if self.undo.len() > MAX_UNDO {
            self.undo.remove(0);
        }
    }
}

impl Explorer {
    pub fn set_notice(&mut self, notice: Notice, cx: &mut Context<Self>) {
        let is_error = matches!(notice, Notice::Error(_));
        if let Notice::Error(message) = &notice {
            crate::telemetry::event(
                "error_notice",
                serde_json::json!({
                    "msg": crate::telemetry::scrub(message),
                    "last_command": crate::telemetry::last_command(),
                }),
            );
        }
        self.jobs.notice = Some(notice);
        if is_error {
            self.jobs.notice_task = None;
            cx.notify();
            return;
        }
        self.jobs.notice_task = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(NOTICE_TTL).await;
            this.update(cx, |this, cx| {
                this.jobs.notice = None;
                cx.notify();
            })
            .ok();
        }));
        cx.notify();
    }

    pub fn describe_errors(&self, errors: &[OpError]) -> String {
        let s = self.lang.t();
        let first = match &errors[0] {
            OpError::IntoItself(n) => format!("{n}: {}", s.into_itself),
            OpError::Exists(n) => self.lang.exists(n),
            OpError::Io(n, e) => format!("{n}: {e}"),
            OpError::Trash(n, e) => format!("{n}: {e}"),
        };
        if errors.len() > 1 { first + &self.lang.more_errors(errors.len() - 1) } else { first }
    }

    /// Varios trabajos pueden ir a la vez; ninguno mientras se elige el destino de una descarga.
    pub fn can_start_job(&self) -> bool {
        self.download_prompt.is_none()
            && !matches!(self.modal, Modal::Location(super::LocationInput::DownloadDestination(..)))
    }

    /// Lanza un trabajo en un hilo propio; al terminar avisa, apila su deshacer (si lo tiene)
    /// y refresca seleccionando el resultado.
    pub fn run_job(
        &mut self,
        job: Job,
        n: usize,
        work: impl Future<Output = ops::Report> + Send + 'static,
        make_undo: impl FnOnce(&ops::Report) -> Option<Undo> + Send + 'static,
        cx: &mut Context<Self>,
    ) {
        if !self.can_start_job() {
            return;
        }
        let origin = self.source.clone();
        let id = self.jobs.next_id;
        self.jobs.next_id += 1;
        // El progreso que ya clonó quien lanza el trabajo pasa a ser de este trabajo.
        let progress = std::mem::take(&mut self.jobs.progress);
        crate::telemetry::event(
            "job_start",
            serde_json::json!({ "id": id, "job": job.name(), "n": n, "backend": self.source.kind_name() }),
        );
        self.jobs.busy.push(Running { id, job, n, progress, started: std::time::Instant::now() });
        self.menu = None;
        cx.notify();

        // Repinta el progreso mientras dure.
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(Duration::from_millis(150)).await;
                let active = this
                    .update(cx, |this, cx| {
                        cx.notify();
                        this.jobs.busy.iter().any(|running| running.id == id)
                    })
                    .unwrap_or(false);
                if !active {
                    break;
                }
            }
        })
        .detach();

        let (tx, rx) = oneshot::channel();
        let spawned = std::thread::Builder::new().name("fex-job".into()).spawn(move || {
            let mut report = futures::executor::block_on(work);
            let undo = match make_undo(&report).map(Undo::guard) {
                Some(Ok(undo)) => Some(undo),
                Some(Err(error)) => {
                    report.errors.push(OpError::Io("Undo".into(), error));
                    None
                }
                None => None,
            };
            let _ = tx.send((report, undo));
        });
        if let Err(error) = spawned {
            self.jobs.busy.retain(|running| running.id != id);
            self.set_notice(Notice::Error(error.to_string()), cx);
            return;
        }

        cx.spawn(async move |this, cx| {
            let Ok((report, undo)) = rx.await else { return };
            this.update(cx, |this, cx| this.finish_job(id, job, origin, report, undo, cx)).ok();
        })
        .detach();
    }

    fn finish_job(
        &mut self,
        id: u64,
        job: Job,
        origin: crate::backend::Location,
        report: ops::Report,
        undo: Option<Undo>,
        cx: &mut Context<Self>,
    ) {
        if let Some(running) = self.jobs.busy.iter().find(|running| running.id == id) {
            log_job_end(running, &report);
        }
        self.jobs.busy.retain(|running| running.id != id);
        if let Some(u) = undo {
            // Deshacer y rehacer se pasan la inversa entre pilas; si fallan, vuelve a la suya
            // para reintentar.
            let ok = report.errors.is_empty();
            match job {
                Job::Undo(_) if ok => self.jobs.redo.push(u),
                Job::Undo(_) => self.jobs.push_undo_keeping_redo(u),
                Job::Redo(_) if ok => self.jobs.push_undo_keeping_redo(u),
                Job::Redo(_) => self.jobs.redo.push(u),
                _ => self.jobs.push_undo(u),
            }
        }
        self.jobs.retry_paste = report.retry.clone();
        if !report.errors.is_empty() {
            let mut details = vec![match job {
                Job::Op(op) => self.lang.done(op, report.done),
                Job::Undo(_) => self.lang.t().undo.into(),
                Job::Redo(_) => self.lang.t().redo.into(),
                Job::Compress => self.lang.t().compress.into(),
                Job::Extract => self.lang.t().extract.into(),
                Job::Download => format!("{} {}", report.done, self.lang.t().downloaded),
                Job::NewFolder => self.lang.t().new_folder.into(),
                Job::Rename => self.lang.t().rename.into(),
            }];
            details.extend(report.errors.iter().map(|error| self.describe_errors(std::slice::from_ref(error))));
            self.modal = Modal::Errors(details);
        }
        let notice = match (report.errors.is_empty(), job) {
            (false, _) => Some(Notice::Error(self.describe_errors(&report.errors))),
            (true, Job::Op(op)) => Some(Notice::Done(op, report.done)),
            (true, Job::Undo(k)) => Some(Notice::Undone(k)),
            (true, Job::Redo(k)) => Some(Notice::Redone(k)),
            (true, Job::Compress) => Some(Notice::Info(self.lang.t().compressed)),
            (true, Job::Extract) => Some(Notice::Info(self.lang.t().extracted)),
            (true, Job::Download) => Some(Notice::Downloaded(report.done)),
            (true, Job::NewFolder | Job::Rename) => None,
        };
        if let Some(notice) = notice {
            self.set_notice(notice, cx);
        }
        // Lo creado queda seleccionado. En local se filtra por directorio (el trabajo pudo
        // escribir en otro sitio); en S3, `created` ya son claves del listado.
        let selected = if self.source.is_local() {
            report
                .created_paths
                .iter()
                .filter(|path| path.parent() == Some(self.cwd.as_path()))
                .filter_map(|path| path.file_name().map(OsStr::to_os_string))
                .collect::<Vec<_>>()
        } else {
            report.created.clone()
        };
        let here = self.source == origin;
        if matches!(job, Job::NewFolder) && here {
            self.pending_rename = report.created.first().cloned();
        }
        let affects_view = match job {
            Job::Download => !selected.is_empty() && self.source.is_local(),
            _ => here || (self.source.is_local() && !selected.is_empty()),
        };
        if affects_view {
            self.reload(selected, cx);
        }
        // El otro panel puede mostrar el origen o el destino: se refresca también.
        self.refresh_other(cx);
        if self.jobs.busy.len() < 2 {
            self.jobs.expanded = false;
        }
    }

    pub fn undo_last(&mut self, cx: &mut Context<Self>) {
        self.menu = None;
        if !self.can_start_job() {
            return;
        }
        let Some(u) = self.jobs.undo.pop() else {
            self.set_notice(Notice::Info(self.lang.t().nothing_to_undo), cx);
            return;
        };
        self.clip = None; // las rutas del portapapeles pueden dejar de ser válidas
        let kind = u.kind();
        let retry = u.clone();
        self.run_job(
            Job::Undo(kind),
            1,
            async move { u.revert() },
            move |report| match retry.inverse(report) {
                Some(redo) => Some(redo),
                None => (report.done == 0 && !report.errors.is_empty()).then_some(retry),
            },
            cx,
        );
    }

    pub fn redo_last(&mut self, cx: &mut Context<Self>) {
        self.menu = None;
        if !self.can_start_job() {
            return;
        }
        let Some(u) = self.jobs.redo.pop() else {
            self.set_notice(Notice::Info(self.lang.t().nothing_to_redo), cx);
            return;
        };
        self.clip = None;
        let kind = u.kind();
        let retry = u.clone();
        self.run_job(
            Job::Redo(kind),
            1,
            async move { u.revert() },
            move |report| match retry.inverse(report) {
                Some(undo) => Some(undo),
                None => (report.done == 0 && !report.errors.is_empty()).then_some(retry),
            },
            cx,
        );
    }

    /// Pide a todos los trabajos en curso que paren. Las copias a medias se descartan (nunca se
    /// publican) y lo que no se llegó a copiar queda para "Reintentar pendientes".
    pub fn cancel_job(&mut self, cx: &mut Context<Self>) {
        for running in &self.jobs.busy {
            running.progress.cancel();
        }
        cx.notify();
    }

    /// Para un trabajo concreto (desde la lista desplegada del pie).
    pub fn cancel_job_id(&mut self, id: u64, cx: &mut Context<Self>) {
        if let Some(running) = self.jobs.busy.iter().find(|running| running.id == id) {
            running.progress.cancel();
            cx.notify();
        }
    }

    pub fn retry_failed_paste(&mut self, cx: &mut Context<Self>) {
        self.modal = Modal::None;
        if let Some(retry) = self.jobs.retry_paste.take() {
            self.paste_paths(retry.sources, retry.destination, retry.operation, cx);
        }
    }
}
