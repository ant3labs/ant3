//! The settings editor and worker share one vocabulary. Persist stable ids only.
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

/// Default to the existing independent review, with a worker fallback.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum ReviewLevel {
    L1,
    L2,
    #[default]
    L3,
    L4,
}

pub struct Group {
    pub title: &'static str,
    pub dimensions: &'static [Dimension],
}
pub struct Dimension {
    pub id: &'static str,
    pub title: &'static str,
    pub options: &'static [(&'static str, &'static str)],
}

macro_rules! group {
    ($title:literal, $($key:literal, $name:literal, [$($id:literal => $label:literal),+]);+ $(;)?) => {
        Group { title: $title, dimensions: &[$(Dimension {
            id: $key, title: $name, options: &[$(($id, $label)),+],
        }),+] }
    };
}

pub const GROUPS: &[Group] = &[
    group!("目标与认知",
        "goals", "目标组织", ["shared"=>"共同目标","subgoals"=>"子目标","local"=>"局部目标","tradeoffs"=>"多目标权衡"];
        "decomposition", "目标分解", ["top_down"=>"自顶向下","bottom_up"=>"自底向上","recursive"=>"递归分解","dynamic"=>"动态发现"];
        "perception", "环境感知", ["explore"=>"主动探索","observe"=>"被动感知","events"=>"事件触发","traces"=>"痕迹感知"];
        "understanding", "认知协调", ["independent"=>"独立认知","facts"=>"共享事实","align"=>"假设对齐","dissent"=>"分歧保留"];
    ),
    group!("组织与角色",
        "size", "群体规模", ["solo"=>"单兵","pair"=>"双人","team"=>"小组","swarm"=>"大规模集群","elastic"=>"动态伸缩"];
        "structure", "组织结构", ["star"=>"星型","tree"=>"树型","mesh"=>"网状","groups"=>"分组","alliance"=>"临时联盟"];
        "authority", "权力分布", ["central"=>"集中式","distributed"=>"分布式","autonomous"=>"自治式","hybrid"=>"混合式"];
        "roles", "角色形成", ["fixed"=>"固定角色","match"=>"能力匹配","dynamic"=>"动态角色","rotate"=>"角色轮换","emergent"=>"自发形成"];
    ),
    group!("分工与执行",
        "allocation", "任务分配", ["assign"=>"指派","claim"=>"认领","bid"=>"竞标","recommend"=>"推荐","steal"=>"工作窃取"];
        "staffing", "成员调度", ["fixed"=>"固定编制","recruit"=>"动态招募","elastic"=>"弹性扩缩","rally"=>"临时集结","exit"=>"退出"];
        "dependencies", "执行依赖", ["independent"=>"独立","serial"=>"串行","parallel"=>"并行","pipeline"=>"流水线","graph"=>"依赖图","iterate"=>"循环迭代"];
        "coordination", "行动协调", ["async"=>"异步自主","barrier"=>"同步屏障","exclusive"=>"互斥","lease"=>"租约","handoff"=>"交接","joint"=>"协同操作"];
    ),
    group!("信息与知识",
        "communication", "通信方式", ["direct"=>"点对点","broadcast"=>"广播","pubsub"=>"发布订阅","indirect"=>"间接通信"];
        "environment", "共享环境", ["private"=>"私有上下文","blackboard"=>"共享黑板","document"=>"共享文档","graph"=>"知识图谱","workshop"=>"工作坊"];
        "knowledge", "知识组织", ["facts"=>"事实","evidence"=>"证据","hypotheses"=>"假设","conclusions"=>"结论","conflicts"=>"冲突","sources"=>"来源","confidence"=>"置信度"];
        "memory", "记忆管理", ["individual"=>"个体记忆","task"=>"任务记忆","group"=>"群体记忆","long_term"=>"长期记忆","decay"=>"遗忘与衰减"];
    ),
    group!("决策与治理",
        "decisions", "决策机制", ["independent"=>"独立决策","lead"=>"领导决策","negotiate"=>"协商","vote"=>"投票","consensus"=>"共识","arbitrate"=>"仲裁"];
        "exploration", "探索策略", ["breadth"=>"广度优先","depth"=>"深度优先","parallel"=>"并行探索","balance"=>"探索与利用","counterexamples"=>"主动寻找反例"];
        "quality", "质量控制", ["self"=>"自检","pair"=>"结对","peer"=>"互审","verify"=>"独立验证","debate"=>"辩论","adversarial"=>"对抗测试"];
        "resources", "资源分配", ["fixed"=>"固定预算","dynamic"=>"动态预算","priority"=>"优先级","marginal"=>"边际收益","compete"=>"资源竞争","reserve"=>"预留资源"];
    ),
    group!("适应与演化",
        "feedback", "反馈与适应", ["positive"=>"正反馈","negative"=>"负反馈","reinforce"=>"信息素强化","decay"=>"衰减","replan"=>"动态重规划"];
        "recovery", "容错与恢复", ["retry"=>"重试","takeover"=>"接管","replace"=>"替补","degrade"=>"降级","rollback"=>"回滚","reassign"=>"重新分配"];
        "termination", "收敛与终止", ["goal"=>"目标达成","coverage"=>"覆盖充分","marginal"=>"边际收益降低","budget"=>"预算耗尽","external"=>"外部中止"];
        "learning", "群体学习", ["experience"=>"经验沉淀","evaluate"=>"能力评估","optimize"=>"策略优化","reputation"=>"信誉更新","transfer"=>"跨任务迁移"];
    ),
];

#[derive(Default, Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Preferences(pub BTreeMap<String, BTreeSet<String>>);

impl Preferences {
    pub fn validate(&self) -> ant3_plugin_api::error::PResult<()> {
        for (key, values) in &self.0 {
            let row = GROUPS
                .iter()
                .flat_map(|g| g.dimensions)
                .find(|d| d.id == key);
            if !row.is_some_and(|row| {
                values
                    .iter()
                    .all(|value| row.options.iter().any(|(id, _)| value == id))
            }) {
                return Err(ant3_plugin_api::error::fault(
                    400,
                    "invalid_collaboration_preferences",
                ));
            }
        }
        Ok(())
    }

    pub fn guidance(&self) -> String {
        let mut lines = Vec::new();
        for dimension in GROUPS.iter().flat_map(|g| g.dimensions) {
            if let Some(selected) = self.0.get(dimension.id) {
                let selected_ids: Vec<_> = dimension
                    .options
                    .iter()
                    .filter(|(id, _)| selected.contains(*id))
                    .map(|(id, _)| *id)
                    .collect();
                if !selected_ids.is_empty() {
                    lines.push(format!("{}: {}", dimension.id, selected_ids.join(", ")));
                }
            }
        }
        if lines.is_empty() {
            return String::new();
        }
        format!(
            "\nOperator collaboration preferences. Choose applicable options for this task. Unspecified dimensions are automatic. Respect the user request, permissions, available tools, budget and mandatory checks.\n{}",
            lines.join("; ")
        )
    }
}
