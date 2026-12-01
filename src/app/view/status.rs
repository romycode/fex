use std::sync::atomic::Ordering;

use gpui::{ClickEvent, Context, Div, FontWeight, SharedString, div, prelude::*, px};

use super::{Explorer, human_size};
use crate::{
    app::{
        commands,
        jobs::{Job, Notice, Running},
    },
    icons::Icon,
    theme::Theme,
};

impl Explorer {
    /// "Copiando 3 elementos · 1,2 GB" de un trabajo.
    fn job_text(&self, running: &Running) -> String {
        let s = self.lang.t();
        let n = running.n;
        let mut text = match running.job {
            _ if running.progress.is_cancelled() => s.cancelling.to_string(),
            Job::Op(op) => self.lang.busy(op, n),
            Job::Undo(_) => s.undoing.to_string(),
            Job::Redo(_) => s.redoing.to_string(),
            Job::Compress => s.compressing.to_string(),
            Job::Extract => s.extracting.to_string(),
            Job::Download => format!("{} · {n} {}", s.downloading, s.items),
            Job::NewFolder => format!("{}…", s.new_folder),
            Job::Rename => format!("{}…", s.rename),
        };
        let (copied, total) = (running.progress.bytes.load(Ordering::Relaxed), running.progress.total.load(Ordering::Relaxed));
        if total > 0 {
            text.push_str(&format!(" · {:.0} %", (copied as f64 / total as f64).min(1.) * 100.));
        } else if copied > 0 {
            text.push_str(&format!(" · {}", human_size(copied)));
        }
        text
    }

    /// Lista de trabajos en curso, encima del pie, con un botón para parar cada uno.
    pub(super) fn render_jobs_list(&self, t: &Theme, cx: &mut Context<Self>) -> Option<Div> {
        if !self.jobs.expanded || self.jobs.busy.len() < 2 {
            return None;
        }
        let s = self.lang.t();
        Some(
            div()
                .mx_3()
                .mt_2()
                .p_1()
                .flex()
                .flex_col()
                .rounded_lg()
                .border_1()
                .border_color(t.border)
                .bg(t.popover)
                .text_xs()
                .children(self.jobs.busy.iter().map(|running| {
                    let id = running.id;
                    div()
                        .h(px(26.))
                        .px_2()
                        .flex()
                        .items_center()
                        .gap_2()
                        .child(Icon::Refresh.el(11.).text_color(t.accent))
                        .child(div().flex_1().min_w_0().truncate().child(SharedString::from(self.job_text(running))))
                        .when(!running.progress.is_cancelled(), |d| {
                            d.child(
                                div()
                                    .id(SharedString::from(format!("cancel-job-{id}")))
                                    .px_1p5()
                                    .rounded_sm()
                                    .cursor_pointer()
                                    .text_color(t.muted)
                                    .bg(t.control)
                                    .hover(|d| d.bg(t.hover).text_color(t.text))
                                    .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| this.cancel_job_id(id, cx)))
                                    .child(s.cancel),
                            )
                        })
                })),
        )
    }

    fn render_status(&self, t: &Theme, cx: &mut Context<Self>) -> Div {
        let s = self.lang.t();
        let base = div().flex().items_center().gap_1p5().min_w_0().overflow_hidden();
        if !self.jobs.busy.is_empty() {
            // Con varios trabajos: el resumen suma todos; la lista se despliega con un clic.
            let several = self.jobs.busy.len() > 1;
            let mut text = if several {
                let cancelling = self.jobs.busy.iter().all(|running| running.progress.is_cancelled());
                if cancelling { s.cancelling.to_string() } else { self.lang.running_jobs(self.jobs.busy.len()) }
            } else {
                self.job_text(&self.jobs.busy[0])
            };
            let copied: u64 = self.jobs.busy.iter().map(|r| r.progress.bytes.load(Ordering::Relaxed)).sum();
            let total: u64 = self.jobs.busy.iter().map(|r| r.progress.total.load(Ordering::Relaxed)).sum();
            let started = self.jobs.busy.iter().map(|r| r.started).min();
            let fraction = (total > 0).then(|| (copied as f64 / total as f64).min(1.));
            if let Some(fraction) = fraction {
                text.push_str(&format!(" · {} / {} · {:.0} %", human_size(copied), human_size(total), fraction * 100.));
                let elapsed = started.map(|start| start.elapsed().as_secs_f64()).unwrap_or(0.);
                // Antes de 2 s la velocidad no es fiable.
                if elapsed > 2. && copied > 0 && fraction < 1. {
                    let left = elapsed * (total - copied.min(total)) as f64 / copied as f64;
                    text.push_str(&format!(" · {}", self.lang.remaining(left.round() as u64)));
                }
            } else if copied > 0 {
                text.push_str(&format!(" · {}", human_size(copied)));
            }
            let bar = fraction.map(|fraction| {
                div()
                    .flex_none()
                    .w(px(64.))
                    .h(px(4.))
                    .rounded_full()
                    .bg(t.control)
                    .overflow_hidden()
                    .child(div().h_full().w(px(64. * fraction as f32)).rounded_full().bg(t.accent))
            });
            let cancel = commands::find("job.cancel");
            return base
                .text_color(t.accent)
                .child(Icon::Refresh.el(12.).text_color(t.accent))
                .children(bar)
                .child(
                    div()
                        .id("jobs-summary")
                        .truncate()
                        .when(several, |d| {
                            d.cursor_pointer().on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                                this.jobs.expanded = !this.jobs.expanded;
                                cx.notify();
                            }))
                        })
                        .child(SharedString::from(text)),
                )
                .when((cancel.when)(self), |d| {
                    d.child(
                        div()
                            .id("cancel-job")
                            .flex_none()
                            .px_1p5()
                            .rounded_sm()
                            .cursor_pointer()
                            .text_color(t.muted)
                            .bg(t.control)
                            .hover(|d| d.bg(t.hover).text_color(t.text))
                            .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| commands::run(this, cancel, cx)))
                            .child(s.cancel),
                    )
                });
        }
        match &self.jobs.notice {
            Some(Notice::Done(op, n)) => base
                .text_color(t.muted)
                .child(Icon::Check.el(12.).text_color(t.image))
                .child(SharedString::from(self.lang.done(*op, *n))),
            Some(Notice::Undone(k)) => base
                .text_color(t.muted)
                .child(Icon::Undo.el(12.).text_color(t.accent))
                .child(SharedString::from(self.lang.undone(*k))),
            Some(Notice::Redone(k)) => base
                .text_color(t.muted)
                .child(Icon::Redo.el(12.).text_color(t.accent))
                .child(SharedString::from(self.lang.redone(*k))),
            Some(Notice::Downloaded(n)) => base
                .text_color(t.muted)
                .child(Icon::Check.el(12.).text_color(t.image))
                .child(format!("{n} {}", s.downloaded)),
            Some(Notice::Info(msg)) => base.text_color(t.muted).child(*msg),
            Some(Notice::Error(msg)) => base
                .text_color(t.error)
                .child(Icon::Alert.el(12.).text_color(t.error))
                .child(div().truncate().child(SharedString::from(msg.clone()))),
            None => {
                let free = self
                    .free_space
                    .filter(|_| self.source.is_local())
                    .map(|(free, _)| format!(" · {}", self.lang.free(&human_size(free))))
                    .unwrap_or_default();
                base.child(SharedString::from(match (self.loading, self.status_count) {
                    (true, _) => s.loading.to_string(),
                    (false, Some((n, ms))) if self.selection.marked_len() > 1 => format!(
                        "{n} {} · {} {}{free} · {ms:.1} ms",
                        self.lang.items(n),
                        self.selection.marked_len(),
                        s.selected
                    ),
                    (false, Some((n, ms))) => format!("{n} {}{free} · {ms:.1} ms", self.lang.items(n)),
                    (false, None) => String::new(),
                }))
            }
        }
    }

    pub(super) fn render_footer(&self, t: &Theme, cx: &mut Context<Self>) -> Div {
        let s = self.lang.t();
        let lang = commands::find("view.lang");
        div()
            .flex_none()
            .h(px(34.))
            .px_4()
            .flex()
            .items_center()
            .justify_between()
            .gap_4()
            .text_xs()
            .text_color(t.faint)
            .child(self.render_status(t, cx))
            .child(
                div()
                    .min_w_0()
                    .flex()
                    .items_center()
                    .gap_3()
                    .when(self.caps().trash, |d| d.child(div().min_w_0().truncate().child(s.hints)))
                    .child(
                        div()
                            .id("lang")
                            .flex_none()
                            .px_1p5()
                            .flex()
                            .items_center()
                            .gap_1()
                            .rounded_sm()
                            .cursor_pointer()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(t.muted)
                            .bg(t.control)
                            .hover(|d| d.bg(t.hover))
                            .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| commands::run(this, lang, cx)))
                            .child(Icon::Globe.el(11.).text_color(t.muted))
                            .child(self.lang.code()),
                    ),
            )
    }
}
