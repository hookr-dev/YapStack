// SPDX-License-Identifier: AGPL-3.0-only
//! The relay and the devices can reach storage at different addresses (with the default
//! compose file, `minio:9000` and `localhost:9000`). Needs no Postgres or MinIO.

mod support;

use support::StubStorage;
use yapstack_server::config::StorageConfig;
use yapstack_server::storage;

#[tokio::test]
async fn relay_uses_the_internal_address_and_clients_the_public_one() {
    let stub = StubStorage::start().await;
    let cfg = StorageConfig {
        endpoint: stub.endpoint.clone(),
        region: "us-east-1".to_string(),
        bucket: "yapstack".to_string(),
        access_key_id: "k".to_string(),
        secret_access_key: "s".to_string(),
        public_endpoint: Some("http://storage.invalid:9000".to_string()),
        presign_ttl_secs: 900,
    };
    let key = storage::object_key(uuid::Uuid::nil(), "abcd");

    assert!(!storage::object_exists(&cfg, &key).await.unwrap());
    stub.put(&key);
    assert!(storage::object_exists(&cfg, &key).await.unwrap());
    storage::delete_object(&cfg, &key).await.unwrap();
    assert!(!storage::object_exists(&cfg, &key).await.unwrap());

    for method in ["PUT", "GET"] {
        let signed = storage::presign(&cfg, method, &key, None, chrono::Utc::now());
        assert!(signed.url.starts_with("http://storage.invalid:9000/"));
    }

    stub.set_failing(true);
    assert!(
        storage::object_exists(&cfg, &key).await.is_err(),
        "a failed check is not the same as an absent object"
    );
}
