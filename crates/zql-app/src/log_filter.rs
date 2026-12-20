//! gpui-component 1.0 用虚构字体探测等宽字体是否安装。保留 GPUI 真正的字体回退诊断。
use tracing::{
    Event, Level, Subscriber,
    field::{Field, Visit},
};
use tracing_subscriber::{Layer, layer::Context};

pub(crate) struct DesktopLogFilter;

const TARGET: &str = "gpui::text_system";
const PROBE: &str = r#"failed to load font Font { family: "gpui-kit-font-that-is-not-installed","#;

#[derive(Default)]
struct Probe {
    text_system: bool,
    sentinel: bool,
}

impl Visit for Probe {
    fn record_str(&mut self, field: &Field, value: &str) {
        match field.name() {
            "log.target" => self.text_system = value == TARGET,
            "message" => self.sentinel = value.starts_with(PROBE),
            _ => {}
        }
    }

    fn record_debug(&mut self, field: &Field, value: &dyn std::fmt::Debug) {
        if field.name() == "message" {
            self.sentinel = format!("{value:?}").starts_with(PROBE);
        }
    }
}

impl<S: Subscriber> Layer<S> for DesktopLogFilter {
    // smb2 原始日志可能包含服务地址、共享名与文件路径。业务错误由存储适配器脱敏。
    fn enabled(&self, meta: &tracing::Metadata<'_>, _: Context<'_, S>) -> bool {
        meta.target() != "smb2" && !meta.target().starts_with("smb2::")
    }

    fn event_enabled(&self, event: &Event<'_>, _: Context<'_, S>) -> bool {
        let meta = event.metadata();
        if *meta.level() != Level::WARN || !matches!(meta.target(), TARGET | "log") {
            return true;
        }
        // log::warn! 经 tracing-log 转发时，原始 target 位于事件字段。
        let mut probe = Probe {
            text_system: meta.target() == TARGET,
            ..Default::default()
        };
        event.record(&mut probe);
        !(probe.text_system && probe.sentinel)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    };
    use tracing_subscriber::layer::SubscriberExt;

    struct Count(Arc<AtomicUsize>);
    impl<S: Subscriber> Layer<S> for Count {
        fn on_event(&self, _: &Event<'_>, _: Context<'_, S>) {
            self.0.fetch_add(1, Ordering::Relaxed);
        }
    }

    #[test]
    fn keeps_real_font_warnings_and_excludes_raw_smb_logs() {
        let count = Arc::new(AtomicUsize::new(0));
        let sub = tracing_subscriber::registry()
            .with(DesktopLogFilter)
            .with(Count(count.clone()));
        tracing::subscriber::with_default(sub, || {
            tracing::warn!(target: "log", { log.target = TARGET }, "{PROBE} weight");
            tracing::warn!(target: TARGET, "{PROBE} weight");
            tracing::info!(target: "smb2::client::connection", "connection details");
            assert_eq!(count.load(Ordering::Relaxed), 0);
            tracing::warn!(target: "log", { log.target = TARGET }, "failed to load font Font {{ family: \"Menlo\",");
            tracing::warn!(target: "another", "{PROBE} weight");
            tracing::error!(target: TARGET, "{PROBE} weight");
            assert_eq!(count.load(Ordering::Relaxed), 3);
        });
    }
}
