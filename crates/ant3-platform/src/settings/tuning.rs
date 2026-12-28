//! Single allowlist shared by daemon arguments and the local Debug inspector.
use super::*;
pub struct Field {
    pub key: &'static str,
    pub label: &'static str,
    pub help: &'static str,
}
macro_rules! fields {
    ($( $key:literal, $label:literal, $help:literal; )*) => {
        pub const FIELDS:&[Field]=&[$(Field{key:$key,label:$label,help:$help}),*];
    }
}
fields! {
    "core_enabled","蚁群编排插件","关闭后停止接收新的蚁群工作，在途执行收尾，直接执行保持可用。";
    "collaboration","允许协作","新任务可共享线索和招募同伴。关闭后新任务单独执行。";
    "concurrency.max_concurrent_runs","蚁群并发槽","此设备同时发送的模型请求总数及正在执行的任务上限。范围 1–256，默认 16，调整后从下一次调度生效。";
    "concurrency.max_agents_per_root","单根任务协作宽度","默认随全局并发槽。可设 1–256 作为额外上限，null 恢复跟随。";
    "self_select.enabled","待命蚂蚁自选认领","协作任务由待命蚂蚁竞争认领。关闭时使用默认分派。";
    "self_select.pool_max","待命池上限","1–256 个实例。仅自选模式使用。默认 16。";
    "self_select.poor_failures","淘汰阈值","1–100 次。没有成功记录且失败达到此值的预设退出待命池。";
    "traces.exploration","探索候选任务","分派排序时允许探索较弱的线索。自选认领有独立的响应机制。";
    "traces.half_life_minutes","信息素半衰期","1–1440 分钟。时间越短，旧线索消退越快。";
    "traces.max_strength","信息素浓度上限","1–10000。限制每条线索的累计强度。";
    "traces.perception_threshold","感知阈值","0 至浓度上限。低于阈值的线索不主动提示。";
    "energy.default_budget","新任务默认预算","1–1000000000000。未单独指定预算时使用。";
    "energy.unknown_cost","缺失用量时的扣费","0–1000000。单次执行没有返回用量时使用。";
    "energy.complete_refund","完成返还","0–1000000。贡献完成时返还给任务。";
    "energy.accept_refund","验收返还","0–1000000。验收通过时返还给任务。";
    "context.default_window_tokens","默认上下文窗口","模型未配置 context_window_tokens 时使用的窗口大小，按 Token 计。";
    "context.trigger_percent","上下文压缩触发线","占用达到窗口的百分比时开始摘要压缩。范围 1–99，需高于目标线。";
    "context.target_percent","上下文压缩目标","压缩后尝试降到窗口的百分比，需低于触发线。";
    "context.summary_tokens","摘要上限","单次摘要最多输出的 Token，不超过输出预留。";
    "context.output_reserve_tokens","输出预留","模型未配置 max_output_tokens 时为回复预留的 Token，受触发线约束。";
    "context.keep_recent_exchanges","保留最近交换数","最近保留不摘要的完整交换单元数量。";
    "context.estimate_safety_percent","Token 估算安全系数","对字节/3 估算值应用的百分比系数，范围 100–200，默认 110。";
    "budgets.wall_clock_seconds","单 Run 墙钟上限","从首次执行开始的秒数；0 表示不限制。默认 86400。";
    "budgets.max_rounds","单 Run 模型轮数上限","跨恢复累计的模型请求轮数；0 表示不限制。默认 2048。";
    "budgets.max_tool_calls","单 Run 工具调用上限","跨恢复累计的工具调用次数；0 表示不限制。默认 8192。";
    "budgets.max_tokens","单 Run Token 上限","跨恢复累计的模型输入加输出 Token；0 表示不限制。";
    "budgets.no_progress_seconds","停滞看门狗秒数","运行中的 Run 超过该秒数没有任何执行事件时暂停等待人工恢复；0 关闭。默认 900。";
    "budgets.soft_percent","预算预警百分比","累计用量达到各限制的该百分比时记录一次 run.budget_soft 事件并将运行中 Run 暂停等待操作员恢复。范围 1–99。";
    "global_budget.max_tokens","全局模型 Token 上限","时间窗口内所有模型请求（含执行、摘要、压缩、路由、标题、学习和探测）的输入加输出 Token 上限；0 关闭。";
    "global_budget.max_requests","全局模型请求上限","时间窗口内所有模型请求尝试次数上限（含未回传用量）；0 关闭。";
    "global_budget.window_seconds","全局预算窗口秒数","滑动窗口长度，范围 1–31536000，默认 86400。";
    "retention.stream_event_days","流式片段保留天数","0 表示永久保留；大于 0 时清理已终态 Run 超过该天数的流式文本增量事件。";
    "retention.terminal_session_days","终态会话保留天数","0 表示永久保留；大于 0 时清理已终止实例超过该天数的会话日志。";
    "retention.database_warn_bytes","数据库大小告警阈值","0 表示不告警；数据库文件超过该字节数时诊断统计标记超限。";
    "retention.backup_keep","在线备份保留数量","0 表示全部保留；大于 0 时创建新备份后只保留最近该数量的 ant3-*.db 文件。";
}

fn field<'a>(settings: &'a Value, key: &str) -> &'a Value {
    key.split('.').fold(settings, |value, k| &value[k])
}

pub fn values(settings: &Value) -> BTreeMap<String, Value> {
    FIELDS
        .iter()
        .map(|f| (f.key.into(), field(settings, f.key).clone()))
        .collect()
}

pub fn defaults() -> BTreeMap<String, Value> {
    let mut base = Settings::default();
    base.self_select.enabled = false;
    base.traces.exploration = false;
    values(&base.to_json())
}

pub fn patch(args: &[String]) -> PResult<Value> {
    let mut result = json!({});
    let defaults = defaults();
    let mut seen = std::collections::BTreeSet::new();
    for arg in args {
        let (key, raw) = arg
            .split_once('=')
            .ok_or_else(|| fault(400, "kernel_option_requires_key_value"))?;
        let default = defaults
            .get(key)
            .ok_or_else(|| fault(400, "unknown_kernel_option"))?;
        if !seen.insert(key) {
            return Err(fault(400, "duplicate_kernel_option"));
        }
        let value: Value =
            serde_json::from_str(raw).map_err(|_| fault(400, "invalid_kernel_value"))?;
        let valid = match key {
            "concurrency.max_agents_per_root" => value.is_null() || value.is_i64(),
            _ => value.is_boolean() && default.is_boolean() || value.is_number() && default.is_number(),
        };
        if !valid {
            return Err(fault(400, "invalid_kernel_value"));
        }
        if let Some((group, k)) = key.split_once('.') {
            result[group][k] = value
        } else {
            result[key] = value
        }
    }
    Ok(result)
}

impl Store {
    pub fn apply_kernel_options(&self, args: &[String]) -> PResult<Value> {
        self.update_settings(patch(args)?)
    }
}
