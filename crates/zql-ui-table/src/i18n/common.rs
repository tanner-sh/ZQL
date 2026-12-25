//! Shared UI strings used across multiple views in `zql-ui-table`.

zql_core::define_messages! {
    pub enum CommonMsg {
        Cancel => ("取消", "取消", "Cancel"),
        Close => ("关闭", "關閉", "Close"),
        Copy => ("复制", "複製", "Copy"),
        Refresh => ("刷新", "重新整理", "Refresh"),
        DefaultSchema => ("默认 Schema", "預設 Schema", "Default Schema"),
        ProdActionCancelled => (
            "已取消生产环境操作。",
            "已取消正式環境操作。",
            "Production operation cancelled."
        ),
        ErrBackgroundTaskFailed => (
            "后台引擎任务异常终止，请重试。",
            "背景引擎任務異常終止，請重試。",
            "Background engine task terminated unexpectedly. Please retry."
        ),
    }
}
