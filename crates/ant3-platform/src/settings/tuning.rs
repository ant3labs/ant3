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
    "collaboration","允许协作","新任务可共享线索和招募同伴。关闭后新任务单独执行。";
    "self_select.enabled","待命蚂蚁自选认领","协作任务由待命蚂蚁竞争认领。关闭时使用默认分派。";
    "self_select.pool_max","待命池上限","1–64 个实例。仅自选模式使用。";
    "self_select.poor_failures","淘汰阈值","1–100 次。没有成功记录且失败达到此值的预设退出待命池。";
    "traces.exploration","探索候选任务","分派排序时允许探索较弱的线索。自选认领有独立的响应机制。";
    "traces.half_life_minutes","信息素半衰期","1–1440 分钟。时间越短，旧线索消退越快。";
    "traces.max_strength","信息素浓度上限","1–10000。限制每条线索的累计强度。";
    "traces.perception_threshold","感知阈值","0 至浓度上限。低于阈值的线索不主动提示。";
    "energy.default_budget","新任务默认预算","1–1000000000000。未单独指定预算时使用。";
    "energy.unknown_cost","缺失用量时的扣费","0–1000000。单次执行没有返回用量时使用。";
    "energy.complete_refund","完成返还","0–1000000。贡献完成时返还给任务。";
    "energy.accept_refund","验收返还","0–1000000。验收通过时返还给任务。";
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
    for arg in args {
        let (key, raw) = arg
            .split_once('=')
            .ok_or_else(|| fault(400, "kernel_option_requires_key_value"))?;
        let default = defaults
            .get(key)
            .ok_or_else(|| fault(400, "unknown_kernel_option"))?;
        if !field(&result, key).is_null() {
            return Err(fault(400, "duplicate_kernel_option"));
        }
        let value: Value =
            serde_json::from_str(raw).map_err(|_| fault(400, "invalid_kernel_value"))?;
        if !(value.is_boolean() && default.is_boolean() || value.is_number() && default.is_number())
        {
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

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn every_mechanics_field_has_a_control_and_invalid_batches_are_atomic() {
        let store = Store::memory().unwrap();
        let all = store.settings().unwrap();
        let mut keys = vec!["collaboration".to_owned()];
        for section in ["traces", "self_select", "energy"] {
            for k in all[section].as_object().unwrap().keys() {
                keys.push(format!("{section}.{k}"))
            }
        }
        keys.sort();
        assert_eq!(keys, defaults().into_keys().collect::<Vec<_>>());
        let next = store
            .apply_kernel_options(&[
                "self_select.pool_max=4".into(),
                "traces.exploration=true".into(),
            ])
            .unwrap();
        assert_eq!(next["self_select"]["pool_max"], 4);
        assert_eq!(next["traces"]["exploration"], true);
        for bad in [
            "unknown=true",
            "traces.perception_threshold=200",
            "self_select.pool_max=0",
            "collaboration=1",
            "traces.exploration=false",
            "ant_permissions.worker.shell=true",
        ] {
            assert!(
                store
                    .apply_kernel_options(&["traces.exploration=true".into(), bad.into()])
                    .is_err()
            );
            assert_eq!(store.settings().unwrap(), next);
        }
    }
}
