use ant3_models::Models;
use ant3_models::Protocol;
use ant3_platform::collaboration::workshop::roles::AntKind;
use ant3_platform::worker_runtime::Cancellations;
use ant3_platform::worker_runtime::SessionStore;
use ant3_platform::{
    fleets::{FleetAction, FleetPlan},
    language::Language,
    store::Store,
};
use axum::{
    Json, Router,
    extract::{DefaultBodyLimit, Path, Query, Request, State},
    http::{HeaderMap, StatusCode, header},
    middleware::{self, Next},
    response::{IntoResponse, Response},
    routing::{delete, get, post},
};
use serde::Deserialize;
use serde_json::{Value, json};
use std::collections::HashMap;

#[derive(Clone)]
pub struct App {
    pub store: Store,
    pub worker_host: ant3_platform::worker_runtime::Host,
    pub token: String,
    pub cancellations: Cancellations,
    pub models: Models,
    pub contributions: ant3_plugin_host::ContributionRuntime,
    pub sharing: sharing::SharingController,
}
type PResult<T> = Result<T, ApiError>;
#[derive(Clone, Debug)]
struct ApiError(u16, String);
impl From<ant3_storage::error::Fault> for ApiError {
    fn from(e: ant3_storage::error::Fault) -> Self {
        Self(e.0, e.1)
    }
}
impl From<ant3_plugin_api::error::Fault> for ApiError {
    fn from(e: ant3_plugin_api::error::Fault) -> Self {
        Self(e.0, e.1)
    }
}
impl From<serde_json::Error> for ApiError {
    fn from(_: serde_json::Error) -> Self {
        Self(500, "stored_data_invalid".into())
    }
}
fn fault(code: u16, message: &str) -> ApiError {
    ApiError(code, message.into())
}
impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        (
            StatusCode::from_u16(self.0).unwrap_or(StatusCode::INTERNAL_SERVER_ERROR),
            axum::Extension(self),
        )
            .into_response()
    }
}

async fn localize(mut request: Request, next: Next) -> Response {
    let preferences = request
        .headers()
        .get_all(header::ACCEPT_LANGUAGE)
        .iter()
        .filter_map(|value| value.to_str().ok())
        .collect::<Vec<_>>()
        .join(",");
    let language = Language::negotiate(&preferences);
    request.extensions_mut().insert(language);
    let mut response = next.run(request).await;
    if let Some(ApiError(status, code)) = response.extensions_mut().remove::<ApiError>() {
        let source = match code.as_str() {
            "loopback_host_required" => "代理需要将上游 Host 设置为 127.0.0.1。",
            "task_not_running" => "任务暂时无法接收引导，请稍后再试。",
            "recipient_not_running" => "这只蚂蚁已结束运行，请重新选择。",
            "invalid_reply_target" => "无法向这只蚂蚁追问，请重新选择。",
            "invalid_task_input" => "消息不能为空，最长为 64 KB。",
            "board_review_result_changed" => "任务结果已变化，请刷新后查看最新状态。",
            "board_result_already_reviewed" => "此结果已读。",
            "task_attachments_limit" => "每条任务最多可发送 32 个附件，合计不超过 512 MiB。",
            "board_no_eligible_preset" => "没有可接下此任务的蚂蚁。",
            "board_schedule_limit" => "定时任务数量已达到上限。",
            "preset_in_use" => "该蚁种仍被进行中的任务、活跃实例或待质检计划占用，暂时无法删除。",
            "preset_not_found" => "找不到该蚁种或版本。",
            "builtin_preset" => "内置蚁种不能删除。",
            "preset_retired" => "该蚁种版本已停用，请发布新版本。",
            "preset_version_immutable" => "已发布的蚁种版本不可修改，请发布新版本。",
            "plugin_not_found" => "找不到该插件。",
            "plugin_disabled" => "该插件已停用，请先在「AI → 插件」中启用。",
            "plugin_locked" => "该插件已锁定，不能由用户关闭。",
            "plugin_setting_section_not_found" => "找不到该插件的配置分区。",
            "plugin_setting_scope_unsupported" => "当前仅支持设备级插件配置。",
            "plugin_setting_invalid" => "插件配置必须是 JSON 对象。",
            "plugin_setting_unknown_field" => "包含未声明的配置项。",
            "plugin_setting_value_invalid" => "配置值不符合 schema。",
            "plugin_setting_required" => "缺少必填配置项。",
            "harness_plugin_locked" => "内置 Harness 始终启用，不能由用户关闭。",
            "acp_not_configured" => "请先添加并启用至少一个可用的 ACP 提供方，再启用 ACP。",
            "acp_agent_required" => {
                "ACP 已启用，但当前执行配置没有可用的外部智能体。请更新蚁种配置或关闭 ACP。"
            }
            "invalid_mcp_connection_name" => "请输入有效的 MCP 连接名称。",
            "invalid_mcp_connection_id" => {
                "连接 ID 只能使用字母、数字、点、下划线和连字符，且不能使用保留 ID。"
            }
            "mcp_connection_exists" => "该 MCP 连接 ID 已存在。",
            "mcp_connection_not_found" => "找不到该 MCP 连接。",
            "invalid_mcp_transport" => "不支持的 MCP 传输方式。",
            "invalid_mcp_url" => "请填写有效的 HTTP(S) MCP 地址。",
            "invalid_mcp_bearer_token" => "Bearer Token 格式无效。",
            "invalid_mcp_command" => "请填写 MCP 启动命令。",
            "invalid_mcp_args" => "启动参数无效。",
            "invalid_mcp_env" => "环境变量格式无效。",
            "colony_folder_timeout" => "读取文件夹超时，请检查目标设备及文件访问授权。",
            "colony_folder_permission_denied" => "当前设备没有读取该文件夹的权限。",
            "colony_folder_interrupted" => "文件夹操作已取消。",
            "sharing_addresses_required" => "至少需要一个共享监听地址。",
            "invalid_sharing_address" => "共享监听地址格式无效。",
            "sharing_access_not_found" => "未找到要撤销的授权。",
            "invalid_acp_provider_checks" => "ACP 连接检查结果必须是 JSON 对象。",
            "imported_session_source_required" => "缺少会话来源参数。",
            "ant_not_found" => "找不到该蚂蚁。",
            "ant_already_dead" => "该蚂蚁已经退役。",
            "ant_busy" => "该蚂蚁正在执行任务，无法退役。",
            "ant_pool_busy" => "当前蚁种的存活蚂蚁都在执行任务，请等待空闲或孵化新蚂蚁。",
            _ => match status {
                401 => "请先验证身份。",
                403 => "这台设备没有执行该操作的权限。",
                404 => "找不到请求的资源。",
                400 | 422 => "请检查请求内容。",
                _ => "请求失败，请稍后重试。",
            },
        };
        let body =
            Json(json!({"error":{"code":code,"message":language.text(source)}})).into_response();
        response.headers_mut().remove(header::CONTENT_LENGTH);
        response.headers_mut().insert(
            header::CONTENT_TYPE,
            body.headers()[header::CONTENT_TYPE].clone(),
        );
        *response.body_mut() = body.into_body();
    }
    response.headers_mut().insert(
        header::CONTENT_LANGUAGE,
        header::HeaderValue::from_static(language.tag()),
    );
    response.headers_mut().append(
        header::VARY,
        header::HeaderValue::from_static("Accept-Language"),
    );
    response
}

mod auth;
mod chat;
mod client_inject;
mod diagnostics;
mod colony_environment;
mod handlers;
mod plugins;
mod plugin_domains;
mod routes;
pub(crate) mod sharing;
mod status;
pub(crate) mod worker;
pub use routes::router;

pub(crate) mod workshop;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct DirectRunRequest {
    pub(super) instance_id: String,
    pub(super) input: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct RunApprovalRequest {
    pub(super) id: String,
    pub(super) allow: bool,
}
