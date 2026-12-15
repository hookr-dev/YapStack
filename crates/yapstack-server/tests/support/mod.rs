// SPDX-License-Identifier: AGPL-3.0-only
//! An in-memory object store for tests that need to choose what storage answers. It checks
//! no signatures; the MinIO-backed tests do that.
#![allow(dead_code)] // each test binary uses only part of it

use std::collections::HashSet;
use std::sync::{Arc, Mutex};

use axum::http::{Method, StatusCode, Uri};
use axum::Router;
use futures_util::FutureExt;

#[derive(Clone, Default)]
pub struct StubStorage {
    paths: Arc<Mutex<HashSet<String>>>,
    failing: Arc<Mutex<bool>>,
    checks_fail: Arc<Mutex<bool>>,
    gate: Arc<tokio::sync::Mutex<()>>,
    asked: Arc<tokio::sync::Notify>,
    pub endpoint: String,
}

impl StubStorage {
    pub async fn start() -> Self {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let stub = Self {
            endpoint: format!("http://{}", listener.local_addr().unwrap()),
            ..Self::default()
        };
        let state = stub.clone();
        let app = Router::new().fallback(move |method: Method, uri: Uri| async move {
            state.asked.notify_one();
            drop(state.gate.lock().await);
            let checks_fail = *state.checks_fail.lock().unwrap() && method == Method::HEAD;
            if checks_fail || *state.failing.lock().unwrap() {
                return StatusCode::SERVICE_UNAVAILABLE;
            }
            let mut paths = state.paths.lock().unwrap();
            let path = uri.path().to_string();
            match method {
                Method::PUT => {
                    paths.insert(path);
                    StatusCode::OK
                }
                Method::DELETE => {
                    paths.remove(&path);
                    StatusCode::NO_CONTENT
                }
                _ if paths.contains(&path) => StatusCode::OK,
                _ => StatusCode::NOT_FOUND,
            }
        });
        tokio::spawn(async move { axum::serve(listener, app).await });
        stub
    }

    /// Finish an upload: the object at this bucket key now exists.
    pub fn put(&self, key: &str) {
        self.paths
            .lock()
            .unwrap()
            .insert(format!("/yapstack/{key}"));
    }

    /// Answer nothing until the returned guard is dropped.
    pub async fn pause(&self) -> tokio::sync::OwnedMutexGuard<()> {
        let guard = self.gate.clone().lock_owned().await;
        let _ = self.asked.notified().now_or_never(); // forget earlier requests
        guard
    }

    /// Wait for a request since [`Self::pause`].
    pub async fn asked(&self) {
        self.asked.notified().await;
    }

    /// Answer every request with 503 until turned off again.
    pub fn set_failing(&self, failing: bool) {
        *self.failing.lock().unwrap() = failing;
    }

    /// Answer 503 to HEAD only; deletes still work.
    pub fn fail_checks(&self, fail: bool) {
        *self.checks_fail.lock().unwrap() = fail;
    }
}
