## Change / 改动

<!-- Describe the trigger and the expected behavior after the change. Link the issue if applicable. 说明触发条件、改动后的行为，并附上关联 Issue。 -->

## Validation / 验证

<!-- List the checks you ran, their results, and any checks you skipped. 列出执行的检查、结果和跳过的检查。 -->

## Compatibility / 兼容性

<!-- Describe any impact on APIs, persisted sessions, permissions, or external effects. Write “none” if there is no impact. 说明对 API、已有会话、权限或外部副作用的影响。无影响时填「无」。 -->

- [ ] Updated affected documentation, including both language versions where applicable. / 已更新受影响的文档，涉及双语说明时已同步。
- [ ] If capability metadata or paths under `crates/` changed, regenerated the capability index with `python3 .github/scripts/render-progress.py` and committed any resulting changes. / 如修改能力元数据或 `crates/` 下的路径，已重新生成能力索引并提交变动。
- [ ] Reviewed the patch for credentials, private conversations, and sensitive trace data. / 已检查补丁中的凭证、私人对话和敏感追踪数据。
