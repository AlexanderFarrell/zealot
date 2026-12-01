//! The embedded replica against a real hub in the same process: connect,
//! then Spec S1 (offline round trip) through the replica's own HTTP API,
//! the way the phone app's screens use it.

use std::{path::Path, time::Duration};

use serde_json::{Value, json};
use zealot_app::app::AppState;
use zealot_domain::{account::RegisterBasicDto, item::AddItemDto};
use zealot_local::{EmbeddedReplica, ReplicaSetup, build_state, local_config};

const USER: &str = "alex";
const PASSWORD: &str = "correct horse battery";

/// A hub on SQLite in `dir`, with one person, served on `port` (0: any).
struct Hub {
    state: AppState,
    port: u16,
    server: tokio::task::JoinHandle<()>,
}

impl Hub {
    async fn start(dir: &Path) -> Self {
        let config = local_config(dir, Some(0));
        let (state, _rx) = build_state(&config).await.expect("hub builds");
        state
            .services
            .auth
            .register_account(&RegisterBasicDto {
                username: USER.into(),
                password: PASSWORD.into(),
                email: "alex@example.invalid".into(),
                given_name: "Alex".into(),
                surname: String::new(),
            })
            .await
            .expect("hub user");
        let mut hub = Self {
            state,
            port: 0,
            server: tokio::spawn(async {}),
        };
        hub.serve().await;
        hub
    }

    /// Serve (again) on the hub's port, or any port the first time.
    async fn serve(&mut self) {
        let listener = tokio::net::TcpListener::bind(("127.0.0.1", self.port))
            .await
            .expect("hub listens");
        self.port = listener.local_addr().unwrap().port();
        let state = self.state.clone();
        self.server = tokio::spawn(async move {
            let _ = zealot_api::http::serve(listener, state).await;
        });
    }

    /// The hub goes offline: its server stops.
    async fn stop(&mut self) {
        self.server.abort();
        let _ = (&mut self.server).await;
    }

    fn url(&self) -> String {
        format!("http://127.0.0.1:{}", self.port)
    }

    /// An edit made on the hub itself.
    fn add_item(&self, title: &str) {
        let account = self
            .state
            .services
            .repos
            .account
            .get_account_by_username(USER)
            .unwrap()
            .unwrap();
        self.state
            .services
            .item
            .add_item(
                &AddItemDto {
                    title: title.into(),
                    content: format!("{title}, written on the hub"),
                    attributes: None,
                    types: None,
                    links: None,
                },
                &account,
            )
            .expect("hub edit");
    }

    fn has_item(&self, title: &str) -> bool {
        let account = self
            .state
            .services
            .repos
            .account
            .get_account_by_username(USER)
            .unwrap()
            .unwrap();
        self.state
            .services
            .item
            .get_items_by_title(title, &account)
            .map(|items| !items.is_empty())
            .unwrap_or(false)
    }
}

/// The app's screens: HTTP calls to the replica's local server.
struct Screens {
    client: reqwest::Client,
    url: String,
    token: String,
}

impl Screens {
    async fn add_item(&self, title: &str) {
        let response = self
            .client
            .post(format!("{}/item", self.url))
            .header("x-api-key", &self.token)
            .json(&json!({"title": title, "content": format!("{title}, written on the phone")}))
            .send()
            .await
            .expect("local server answers");
        assert!(response.status().is_success(), "add item: {}", response.status());
    }

    async fn has_item(&self, title: &str) -> bool {
        let response = self
            .client
            .get(format!("{}/item/title/{title}", self.url))
            .header("x-api-key", &self.token)
            .send()
            .await
            .expect("local server answers");
        response.status().is_success()
            && response
                .json::<Value>()
                .await
                .map(|v| v["title"] == title)
                .unwrap_or(false)
    }
}

/// Wait up to 30 s for `check`.
async fn eventually<F, Fut>(what: &str, mut check: F)
where
    F: FnMut() -> Fut,
    Fut: std::future::Future<Output = bool>,
{
    for _ in 0..60 {
        if check().await {
            return;
        }
        tokio::time::sleep(Duration::from_millis(500)).await;
    }
    panic!("timed out waiting for {what}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn phone_replica_works_offline_and_syncs() {
    let hub_dir = tempfile::tempdir().unwrap();
    let phone_dir = tempfile::tempdir().unwrap();
    let mut hub = Hub::start(hub_dir.path()).await;
    hub.add_item("Hub before");

    // A fresh install isn't a replica and serves nothing.
    let phone = EmbeddedReplica::new(phone_dir.path()).unwrap();
    assert!(!phone.is_replica().unwrap());
    assert_eq!(phone.start().await.unwrap(), None);

    // Sign in: the phone takes a snapshot and serves it locally.
    let session = phone
        .connect(ReplicaSetup {
            hub: hub.url(),
            username: USER.into(),
            password: PASSWORD.into(),
            device: "test-phone".into(),
            key_store: "file".into(),
        })
        .await
        .expect("connects");
    assert_eq!(session.hub_url, hub.url());
    let screens = Screens {
        client: reqwest::Client::new(),
        url: session.url.clone(),
        token: session.token.clone(),
    };
    assert!(screens.has_item("Hub before").await, "snapshot reached the phone");

    // S1: the hub goes offline; the phone keeps working; the hub is edited.
    hub.stop().await;
    screens.add_item("Phone offline").await;
    assert!(screens.has_item("Phone offline").await);
    phone.push_now().await; // fails quietly: the hub is down
    hub.add_item("Hub while phone offline");

    // Reconnect: the phone comes back on screen.
    hub.serve().await;
    let back = phone.resume().await.unwrap().expect("still a replica");
    assert_eq!(back.token, session.token, "the kept token still works");
    phone.push_now().await;
    eventually("the phone's edit on the hub", || async {
        hub.has_item("Phone offline")
    })
    .await;
    eventually("the hub's edit on the phone", || async {
        screens.has_item("Hub while phone offline").await
    })
    .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn resume_serves_again_when_the_socket_is_gone() {
    let hub_dir = tempfile::tempdir().unwrap();
    let phone_dir = tempfile::tempdir().unwrap();
    let hub = Hub::start(hub_dir.path()).await;
    let phone = EmbeddedReplica::new(phone_dir.path()).unwrap();
    let session = phone
        .connect(ReplicaSetup {
            hub: hub.url(),
            username: USER.into(),
            password: PASSWORD.into(),
            device: "test-phone".into(),
            key_store: "file".into(),
        })
        .await
        .unwrap();

    // A second host on the same folder after a restart keeps the token.
    drop(phone);
    let phone = EmbeddedReplica::new(phone_dir.path()).unwrap();
    let again = phone.start().await.unwrap().unwrap();
    assert_eq!(again.token, session.token);

    // Resume while serving keeps a working server.
    let resumed = phone.resume().await.unwrap().unwrap();
    let response = reqwest::Client::new()
        .get(format!("{}/health", resumed.url))
        .send()
        .await
        .expect("serving after resume");
    assert!(response.status().is_success());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn connect_refuses_a_folder_that_is_already_a_replica() {
    let hub_dir = tempfile::tempdir().unwrap();
    let phone_dir = tempfile::tempdir().unwrap();
    let hub = Hub::start(hub_dir.path()).await;
    let phone = EmbeddedReplica::new(phone_dir.path()).unwrap();
    let setup = || ReplicaSetup {
        hub: hub.url(),
        username: USER.into(),
        password: PASSWORD.into(),
        device: "test-phone".into(),
        key_store: "file".into(),
    };
    phone.connect(setup()).await.unwrap();
    let err = phone.connect(setup()).await.unwrap_err();
    assert!(err.contains("already connected"), "{err}");
}
