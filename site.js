"use strict";

/* Interactive swarm board walkthrough */
const demo = document.querySelector("[data-demo]");
if (demo) {
  const controls = demo.querySelector(".demo-controls");
  const buttons = [...controls.querySelectorAll("button")];
  const workers = [...demo.querySelectorAll("[data-worker]")];
  const evidence = demo.querySelector("[data-evidence]");
  const rootStatus = demo.querySelector("[data-root-status]");
  const traceNote = demo.querySelector("[data-trace-note]");
  const stageBadge = demo.querySelector("[data-stage-badge]");

  const stages = [
    {
      badge: "01 · 已发布",
      root: "等待控制面选型与实例认领",
      workers: ["待认领", "待认领", "待命等待"],
      evidence: "等待 Agent 写入带证据的结构化发现",
      trace: "信息素痕迹：初始浓度 0 · 半衰期 30 分钟",
    },
    {
      badge: "02 · 分工执行",
      root: "控制面已供应实例并完成原子认领",
      workers: ["收集发布资料", "起草发布方案", "待命等待"],
      evidence: "资料 Agent 与方案 Agent 并行执行中（已预留能量槽位）",
      trace: "信息素痕迹：认领触发刺激更新 · 拥挤规避已生效",
    },
    {
      badge: "03 · 黑板汇合",
      root: "子任务已完成，父任务重新认领并整合",
      workers: ["提交证据与出处", "整合方案快照", "准备独立审计"],
      evidence: "黑板已写入 4 条带出处发现（CAS 修订校验通过）",
      trace: "信息素痕迹：成果复用强化当前路径浓度 +1.8",
    },
    {
      badge: "04 · 冻结验收",
      root: "产物快照已冻结，独立验证通过并归档",
      workers: ["已交付快照", "已冻结方案", "审计验收通过"],
      evidence: "独立审查实例核验全部验收标准，能量账本结算完成",
      trace: "信息素痕迹：验收通过强化路径 · Preset 经验阈值已更新",
    },
  ];

  for (const [index, button] of buttons.entries()) {
    button.addEventListener("click", () => {
      const stage = stages[index];
      for (const [position, candidate] of buttons.entries()) {
        candidate.setAttribute("aria-pressed", String(index === position));
      }
      stageBadge.textContent = stage.badge;
      rootStatus.textContent = stage.root;
      for (const [position, worker] of workers.entries()) {
        worker.textContent = stage.workers[position];
      }
      evidence.textContent = stage.evidence;
      traceNote.textContent = stage.trace;
    });
  }
  controls.hidden = false;
}

/* Quickstart platform tabs */
const tabRoot = document.querySelector("[data-tabs]");
if (tabRoot) {
  const tabs = [...tabRoot.querySelectorAll('[role="tab"]')];
  const panels = [...tabRoot.querySelectorAll("[data-panel]")];
  for (const tab of tabs) {
    tab.addEventListener("click", () => {
      const target = tab.dataset.tab;
      for (const candidate of tabs) {
        candidate.setAttribute("aria-selected", String(candidate === tab));
      }
      for (const panel of panels) {
        panel.hidden = panel.dataset.panel !== target;
      }
    });
  }
}

/* Copy buttons for code blocks */
for (const pre of document.querySelectorAll("pre")) {
  const code = pre.querySelector("code");
  if (!code || !navigator.clipboard) continue;
  const wrapper = document.createElement("div");
  wrapper.className = "code-block";
  pre.parentNode.insertBefore(wrapper, pre);
  wrapper.appendChild(pre);
  const button = document.createElement("button");
  button.type = "button";
  button.className = "copy-btn";
  button.textContent = "复制";
  button.addEventListener("click", async () => {
    try {
      await navigator.clipboard.writeText(code.textContent.trim());
      button.textContent = "已复制";
      setTimeout(() => { button.textContent = "复制"; }, 1800);
    } catch {
      button.textContent = "复制失败";
    }
  });
  wrapper.appendChild(button);
}

/* Plugin catalog search + domain filter chips */
const catalogControls = document.querySelector(".catalog-controls");
if (catalogControls) {
  const input = catalogControls.querySelector("input");
  const status = catalogControls.querySelector("[data-filter-status]");
  const chips = [...catalogControls.querySelectorAll(".filter-chip")];
  const groups = [...document.querySelectorAll("[data-catalog-group]")];
  const entries = groups.map(group => [...group.querySelectorAll("[data-entry]")]);
  let activeDomain = "all";

  function applyFilter() {
    const query = input.value.trim().toLocaleLowerCase();
    let visible = 0;
    for (const [index, group] of groups.entries()) {
      const domainMatch = activeDomain === "all" || group.dataset.domain === activeDomain;
      let matches = 0;
      for (const entry of entries[index]) {
        const found = domainMatch && entry.textContent.toLocaleLowerCase().includes(query);
        entry.hidden = !found;
        if (found) matches++;
      }
      group.hidden = matches === 0;
      const tocLink = document.querySelector('.contents a[href="#' + group.id + '"]');
      if (tocLink) tocLink.hidden = group.hidden;
      visible += matches;
    }
    status.textContent = visible ? `共匹配 ${visible} 个插件与连接器` : "没有找到匹配的插件，请尝试更换关键词或切换能力域。";
  }

  for (const chip of chips) {
    chip.addEventListener("click", () => {
      activeDomain = chip.dataset.domain || "all";
      for (const candidate of chips) {
        candidate.setAttribute("aria-pressed", String(candidate === chip));
      }
      applyFilter();
    });
  }
  input.addEventListener("input", applyFilter);
  catalogControls.hidden = false;
  applyFilter();
}

/* Auto-open deep-linked module details */
function revealLinkedModule() {
  if (!location.hash) return;
  const module = document.getElementById(location.hash.slice(1));
  if (module instanceof HTMLDetailsElement) module.open = true;
}
window.addEventListener("hashchange", revealLinkedModule);
revealLinkedModule();
