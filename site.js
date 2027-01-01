"use strict";

const demo = document.querySelector("[data-demo]");
if (demo) {
  const controls = demo.querySelector(".demo-controls");
  const buttons = [...controls.querySelectorAll("button")];
  const workers = [...demo.querySelectorAll("[data-worker]")];
  const evidence = demo.querySelector("[data-evidence]");
  const stages = [
    ["待认领", "待认领", "等待结果", "等待 Agent 写入发现和交付物"],
    ["收集发布信息", "整理目标与路径", "等待交付", "已发布两个并行子任务"],
    ["提交资料和出处", "整合发布方案", "等待快照", "资料、证据与方案已汇合"],
    ["资料已交付", "方案已冻结", "核对验收标准", "审查完成，方案与证据可供验收"],
  ];
  for (const [index, button] of buttons.entries()) {
    button.addEventListener("click", () => {
      for (const [position, candidate] of buttons.entries()) {
        candidate.setAttribute("aria-pressed", String(index === position));
      }
      for (const [position, worker] of workers.entries()) {
        worker.textContent = stages[index][position];
      }
      evidence.textContent = stages[index][workers.length];
    });
  }
  controls.hidden = false;
}

const search = document.querySelector(".catalog-search");
if (search) {
  const input = search.querySelector("input");
  const status = search.querySelector("[data-filter-status]");
  const groups = [...document.querySelectorAll("[data-catalog-group]")];
  const entries = groups.map(group => [...group.querySelectorAll("[data-entry]")]);

  function applyFilter() {
    const query = input.value.trim().toLocaleLowerCase();
    let visible = 0;
    for (const [index, group] of groups.entries()) {
      let matches = 0;
      for (const entry of entries[index]) {
        const found = entry.textContent.toLocaleLowerCase().includes(query);
        entry.hidden = !found;
        if (found) matches++;
      }
      group.hidden = matches === 0;
      const tocLink = document.querySelector('.contents a[href="#' + group.id + '"]');
      tocLink.hidden = group.hidden;
      visible += matches;
    }
    status.textContent = visible ? "显示 " + visible + " 个插件" : "没有匹配的插件。";
  }

  input.addEventListener("input", applyFilter);
  search.hidden = false;
  applyFilter();
}

function revealLinkedModule() {
  const module = document.getElementById(location.hash.slice(1));
  if (module instanceof HTMLDetailsElement) module.open = true;
}
window.addEventListener("hashchange", revealLinkedModule);
revealLinkedModule();
