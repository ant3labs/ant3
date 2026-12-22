# Ant³ 预制技能 Bundle

`plugins/skills/` 保存可复用的工作流程说明和参考资源。每个 `ant3-*` 目录都是一个独立的 Skill Bundle 包，Worker 在完成工具授权后将其中的技能注册到 Harness。

## 分类

| Bundle | 技能 |
| --- | --- |
| [ant3-research](ant3-research/) | `deep_research`、`browser_operation` |
| [ant3-development](ant3-development/) | `programming`、`file_management`、`verification` |
| [ant3-documents](ant3-documents/) | `documents`、`data_analysis` |
| [ant3-visual](ant3-visual/) | `desktop_operation`、`visual_design`、`animation` |
| [ant3-collaboration](ant3-collaboration/) | `collaboration`、`review` |
| [ant3-automation](ant3-automation/) | `task_scheduling`、`skill_creator` |

每个 Bundle 的 `assets/manifest.json` 声明技能、工作流工具、参考资源和技能可用策略。`src/lib.rs` 通过 `FileBundle::embedded` 提供静态 bundle，Worker 只执行通用的角色、配置和 Run 权限校验，不按具体技能名编写分支。

完整技能可以引用多个工具插件的 capability。工具实现继续位于 `plugins/tools/`，领域专属的参考资源可以随对应工具插件演进，跨插件的工作流程保留在这里。

## 加载路径

```text
plugins/skills/ant3-*/
        ↓
Worker::harness::skill_bundles()
        ↓
按角色、配置和 Run 条件注册 Skill
        ↓
ant3-harness 的 Registry
        ↓
skill_load 读取正文并加载授权工具
```

技能不会执行 Bundle 中的脚本。参考资源通过 Harness 提供的资源读取工具按 ID 读取。
