use ant3_platform::{colony_environment::Search, store::Store};
use ant3_server::{Daemon, Options};
use reqwest::{Client, RequestBuilder, StatusCode};
use serde_json::{Value, json};
use std::{
    fs,
    path::{Path, PathBuf},
    time::Duration,
};
use tokio::sync::oneshot;

const FOLDERS: &str = "/api/v1/colony/environment/folders";
const SEARCH: &str = "/api/v1/colony/environment/search";
const MEMORY: &str = "/api/v1/colony/environment/memory";

struct TempDir(PathBuf);

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

async fn start(dir: &Path) -> (Daemon, oneshot::Sender<()>) {
    let (stop, stopped) = oneshot::channel();
    let daemon = ant3_server::start(
        Options {
            data_dir: dir.into(),
            port: 0,
            codex_config_dir: None,
            model: String::new(),
            acp_executors: None,
            imported_history_db: None,
            kernel: Vec::new(),
        },
        async {
            let _ = stopped.await;
        },
    )
    .await
    .unwrap();
    (daemon, stop)
}

async fn data(request: RequestBuilder) -> Value {
    request
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap()
}

#[tokio::test]
async fn browse_directories_before_registering_a_folder() {
    let temp = TempDir(std::env::temp_dir().join(format!("ant3-browse-{}", uuid::Uuid::new_v4())));
    let root = temp.0.join("projects");
    let child = root.join("项目 + 1");
    fs::create_dir_all(&child).unwrap();
    fs::create_dir(root.join(".hidden")).unwrap();
    fs::write(root.join("file"), "private").unwrap();
    let (daemon, stop) = start(&temp.0).await;
    let token = fs::read_to_string(temp.0.join("token")).unwrap();
    let token = token.trim();
    let folders = format!("http://127.0.0.1:{}{FOLDERS}", daemon.port);
    let client = Client::new();
    let browse = |path: &Path, offset| {
        client
            .post(format!("{folders}/browse"))
            .json(&json!({"path":path,"offset":offset}))
    };
    assert_eq!(
        browse(&root, 0).send().await.unwrap().status(),
        StatusCode::UNAUTHORIZED
    );
    assert_eq!(
        browse(Path::new("relative"), 0)
            .bearer_auth(token)
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::BAD_REQUEST
    );
    let first = data(browse(&root, 0).bearer_auth(token)).await;
    assert_eq!(first["directories"], json!(["项目 + 1"]));
    let next = data(browse(&child, 0).bearer_auth(token)).await;
    assert_eq!(next["parent"], first["path"]);
    assert_eq!(next["directories"], json!([]));
    assert_eq!(
        data(client.get(&folders).bearer_auth(token)).await,
        json!([])
    );
    for i in 0..200 {
        fs::create_dir(root.join(format!("dir{i}"))).unwrap();
    }
    let page = data(browse(&root, 0).bearer_auth(token)).await;
    assert_eq!(page["next_offset"], 200);
    assert_eq!(data(browse(&root, 200).bearer_auth(token)).await, first);
    let added = data(
        client
            .post(&folders)
            .bearer_auth(token)
            .json(&json!({"paths":[next["path"]]})),
    )
    .await;
    assert_eq!(added[0]["path"], next["path"]);
    stop.send(()).unwrap();
    daemon.wait().await.unwrap();
}

#[tokio::test]
async fn memory_documents_migrate_and_update_independently() {
    let temp = TempDir(std::env::temp_dir().join(format!("ant3-memory-{}", uuid::Uuid::new_v4())));
    fs::create_dir_all(&temp.0).unwrap();
    let (daemon, stop) = start(&temp.0).await;
    stop.send(()).unwrap();
    daemon.wait().await.unwrap();
    {
        let db = rusqlite::Connection::open(temp.0.join("ant3.db")).unwrap();
        db.execute_batch("PRAGMA user_version=38; DROP TABLE colony_memory_documents;")
            .unwrap();
        db.execute(
            "INSERT INTO settings(key,value,updated_at) VALUES('colony_memory',?,0)",
            [json!("# 原有记忆\n保留正文").to_string()],
        )
        .unwrap();
    }

    let (daemon, stop) = start(&temp.0).await;
    let token = fs::read_to_string(temp.0.join("token")).unwrap();
    let token = token.trim();
    let legacy = format!("http://127.0.0.1:{}{MEMORY}", daemon.port);
    let documents = format!("{legacy}/documents");
    let client = Client::new();
    let items = data(client.get(&documents).bearer_auth(token)).await;
    assert_eq!(items.as_array().unwrap().len(), 1);
    assert_eq!(items[0]["id"], "legacy");
    assert_eq!(items[0]["text"], "# 原有记忆\n保留正文");

    let id = uuid::Uuid::new_v4();
    let base = format!("http://127.0.0.1:{}/api/v1/memory", daemon.port);
    let personal = format!("{base}/personal");
    let colony = format!("{base}/colony");
    assert_eq!(data(client.get(&personal).bearer_auth(token)).await, items);
    assert_eq!(
        data(client.get(&colony).bearer_auth(token)).await,
        json!([])
    );
    assert_eq!(
        client.get(&personal).send().await.unwrap().status(),
        StatusCode::UNAUTHORIZED
    );
    assert_eq!(
        client
            .put(format!("{colony}/shared-example"))
            .bearer_auth(token)
            .json(&json!({"action":"forget","revision":0}))
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::FORBIDDEN
    );
    let entry = format!("{colony}/{id}");
    let change = |body: Value| client.put(&entry).bearer_auth(token).json(&body);
    let create = json!({"action":"create","title":"项目规范","text":"先验证再提交"});
    assert_eq!(data(change(create.clone())).await, true);
    assert_eq!(
        change(create.clone()).send().await.unwrap().status(),
        StatusCode::CONFLICT
    );
    data(change(
        json!({"action":"correct","revision":1,"title":"提交规范","text":"先验证再提交"}),
    ))
    .await;
    let found = data(
        client
            .get(&colony)
            .query(&[("q", "提交规范")])
            .bearer_auth(token),
    )
    .await;
    assert_eq!(found[0]["title"], "提交规范");
    assert_eq!(found[0]["revision"], 2);
    assert_eq!(data(client.get(&personal).bearer_auth(token)).await, items);
    data(change(json!({"action":"forget","revision":2}))).await;
    assert_eq!(
        change(create).send().await.unwrap().status(),
        StatusCode::CONFLICT
    );
    assert_eq!(
        data(client.get(&colony).bearer_auth(token)).await,
        json!([])
    );
    let endpoint = format!("{personal}/{id}");
    let write = |name, text, revision: Option<i64>| {
        client
            .put(&endpoint)
            .bearer_auth(token)
            .json(&json!({"name":name,"text":text,"revision":revision}))
    };
    let created = data(write("项目约定", "第一份项目约定", None)).await;
    assert_eq!(created.as_array().unwrap().len(), 2);
    assert_eq!(
        data(client.get(&documents).bearer_auth(token)).await,
        created
    );
    let updated = data(write("复盘", "单独修改", Some(1))).await;
    assert!(
        updated
            .as_array()
            .unwrap()
            .iter()
            .any(|doc| doc["name"] == "复盘" && doc["text"] == "单独修改" && doc["revision"] == 2)
    );
    assert_eq!(
        write("复盘", "过期修改", Some(1))
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::CONFLICT
    );
    let remaining = data(
        client
            .delete(format!("{endpoint}?revision=2"))
            .bearer_auth(token),
    )
    .await;
    assert_eq!(remaining, items);
    assert_eq!(
        data(client.get(legacy).bearer_auth(token)).await,
        "# 原有记忆\n保留正文"
    );
    stop.send(()).unwrap();
    daemon.wait().await.unwrap();
}

async fn ready(client: &Client, base: &str, token: &str) -> Value {
    tokio::time::timeout(Duration::from_secs(6), async {
        loop {
            let folders = data(client.get(format!("{base}{FOLDERS}")).bearer_auth(token)).await;
            if folders[0]["state"] == "ready" {
                return folders;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
    })
    .await
    .unwrap()
}

#[tokio::test]
async fn indexes_pages_replaces_recovers_and_removes_folder_memory() {
    let temp =
        TempDir(std::env::temp_dir().join(format!("ant3-environment-{}", uuid::Uuid::new_v4())));
    let runtime = temp.0.join("runtime");
    let project = temp.0.join("project");
    let outside = temp.0.join("outside");
    fs::create_dir_all(project.join("design")).unwrap();
    fs::create_dir_all(&outside).unwrap();
    fs::write(outside.join("outside-secret.txt"), "outside fixture").unwrap();
    #[cfg(unix)]
    std::os::unix::fs::symlink(&outside, project.join("linked")).unwrap();
    for index in 0..40 {
        fs::write(
            project.join(format!("design/note-{index:02}.md")),
            "fixture content",
        )
        .unwrap();
    }
    for dir in [
        "nested/node_modules",
        "nested/target",
        "nested/vendor",
        "nested/.cargo/registry",
        "nested/go/pkg/mod",
        "nested/.git",
        "nested/.venv",
    ] {
        fs::create_dir_all(project.join(dir)).unwrap();
        fs::write(project.join(dir).join("dependency-only.txt"), "").unwrap();
    }
    fs::write(project.join("nested/vendor-guide.txt"), "").unwrap();

    let (daemon, stop) = start(&runtime).await;
    let base = format!("http://127.0.0.1:{}", daemon.port);
    let client = Client::builder().no_proxy().build().unwrap();
    let token = fs::read_to_string(runtime.join("token")).unwrap();
    let unauthorized = client.get(format!("{base}{SEARCH}")).send().await.unwrap();
    assert_eq!(unauthorized.status(), StatusCode::UNAUTHORIZED);

    let added = data(
        client
            .post(format!("{base}{FOLDERS}"))
            .bearer_auth(&token)
            .json(&json!({"paths":[project, project]})),
    )
    .await;
    assert_eq!(added.as_array().unwrap().len(), 1);
    let id = added[0]["id"].as_str().unwrap();
    let indexed = ready(&client, &base, &token).await;
    assert_eq!(indexed[0]["entry_count"], 46);
    let excluded = data(
        client
            .get(format!("{base}{SEARCH}?query=dependency-only"))
            .bearer_auth(&token),
    )
    .await;
    assert_eq!(excluded["entries"], json!([]));
    #[cfg(unix)]
    {
        let escaped = data(
            client
                .get(format!("{base}{SEARCH}?query=outside-secret"))
                .bearer_auth(&token),
        )
        .await;
        assert_eq!(escaped["entries"], json!([]));
    }
    let first = data(
        client
            .get(format!("{base}{SEARCH}?query=note"))
            .bearer_auth(&token),
    )
    .await;
    assert_eq!(first["entries"].as_array().unwrap().len(), 32);
    assert_eq!(first["entries"][0]["name"], "note-00.md");
    assert_eq!(first["entries"][0]["path"], "design/note-00.md");
    assert_eq!(first["entries"][0]["kind"], "file");
    assert!(first["entries"][0]["modified_at"].as_i64().unwrap() > 0);
    assert!(!first.to_string().contains("fixture content"));
    let next = first["next_offset"].as_u64().unwrap();
    let second = data(
        client
            .get(format!("{base}{SEARCH}?query=note&offset={next}"))
            .bearer_auth(&token),
    )
    .await;
    assert_eq!(second["entries"].as_array().unwrap().len(), 8);
    assert!(second["next_offset"].is_null());
    let paths: Vec<_> = first["entries"]
        .as_array()
        .unwrap()
        .iter()
        .chain(second["entries"].as_array().unwrap())
        .map(|entry| entry["path"].as_str().unwrap().to_owned())
        .collect();
    let expected: Vec<_> = (0..40).map(|n| format!("design/note-{n:02}.md")).collect();
    assert_eq!(paths, expected);

    fs::remove_file(project.join("design/note-00.md")).unwrap();
    fs::write(project.join("replacement.txt"), "").unwrap();
    data(
        client
            .post(format!("{base}{FOLDERS}/{id}/scan"))
            .bearer_auth(&token),
    )
    .await;
    ready(&client, &base, &token).await;
    let before_restart = data(
        client
            .get(format!("{base}{SEARCH}?query=replacement"))
            .bearer_auth(&token),
    )
    .await;
    assert_eq!(before_restart["entries"][0]["path"], "replacement.txt");
    let old = data(
        client
            .get(format!("{base}{SEARCH}?query=note-00"))
            .bearer_auth(&token),
    )
    .await;
    assert_eq!(old["entries"], json!([]));
    stop.send(()).unwrap();
    daemon.wait().await.unwrap();

    {
        let db = rusqlite::Connection::open(runtime.join("ant3.db")).unwrap();
        db.execute_batch("PRAGMA user_version=40").unwrap();
        db.execute(
            "INSERT INTO colony_environment_entries(folder_id,path,kind) VALUES
             (?1,'nested/vendor','directory'), (?1,'nested/vendor/dependency-only.txt','file')",
            [id],
        )
        .unwrap();
    }
    {
        let store = Store::open(&runtime.join("ant3.db")).unwrap();
        let folders = store.colony_folders().unwrap();
        assert_eq!(folders[0].state, "queued");
        assert_eq!(folders[0].entry_count, 46);
        let visible = store
            .colony_environment_search(&Search {
                query: "vendor".into(),
                ..Search::default()
            })
            .unwrap();
        assert_eq!(visible["entries"].as_array().unwrap().len(), 1);
        assert_eq!(visible["entries"][0]["path"], "nested/vendor-guide.txt");
    }
    fs::write(project.join("found-after-upgrade.txt"), "").unwrap();
    let (daemon, stop) = start(&runtime).await;
    let base = format!("http://127.0.0.1:{}", daemon.port);
    let after_restart = data(
        client
            .get(format!("{base}{SEARCH}?query=replacement"))
            .bearer_auth(&token),
    )
    .await;
    assert_eq!(before_restart, after_restart);
    let indexed = ready(&client, &base, &token).await;
    assert_eq!(indexed[0]["entry_count"], 47);
    let after_upgrade = data(
        client
            .get(format!("{base}{SEARCH}?query=vendor"))
            .bearer_auth(&token),
    )
    .await;
    assert_eq!(after_upgrade["entries"].as_array().unwrap().len(), 1);
    assert_eq!(
        after_upgrade["entries"][0]["path"],
        "nested/vendor-guide.txt"
    );
    let removed = data(
        client
            .delete(format!("{base}{FOLDERS}/{id}"))
            .bearer_auth(&token),
    )
    .await;
    assert_eq!(removed, json!([]));
    let after_removal = data(client.get(format!("{base}{SEARCH}")).bearer_auth(&token)).await;
    assert_eq!(after_removal["entries"], json!([]));
    assert!(project.join("replacement.txt").exists());

    stop.send(()).unwrap();
    daemon.wait().await.unwrap();
}

#[tokio::test]
async fn preset_sections_are_independent_and_invalid_execution_rolls_back_permissions() {
    let temp = TempDir(std::env::temp_dir().join(format!("ant3-preset-{}", uuid::Uuid::new_v4())));
    let (daemon, stop) = start(&temp.0).await;
    let token = fs::read_to_string(temp.0.join("token")).unwrap();
    let client = Client::new();
    let base = format!("http://127.0.0.1:{}/api/v1", daemon.port);
    let patch = |body: Value| {
        client
            .patch(format!("{base}/presets/worker-ant/1.0.0/configuration"))
            .bearer_auth(token.trim())
            .json(&body)
    };
    let settings = || {
        client
            .get(format!("{base}/settings"))
            .bearer_auth(token.trim())
    };
    data(patch(json!({"instructions":"shared role"}))).await;
    let result = data(patch(
        json!({"execution":{"tools":["read"]},"permissions":{"mode":"ask"}}),
    ))
    .await;
    assert_eq!(result["instructions"], "shared role");
    let result = data(patch(json!({"instructions":"new shared role"}))).await;
    assert_eq!(result["tools"], json!(["read"]));
    assert_eq!(
        data(settings()).await["ant_permissions"]["worker"]["mode"],
        "ask"
    );
    let invalid =
        patch(json!({"execution":{"skills":["no-such-skill"]},"permissions":{"mode":"auto"}}));
    assert_eq!(
        invalid.send().await.unwrap().status(),
        StatusCode::BAD_REQUEST
    );
    assert_eq!(
        data(settings()).await["ant_permissions"]["worker"]["mode"],
        "ask"
    );
    stop.send(()).unwrap();
    daemon.wait().await.unwrap();
}
