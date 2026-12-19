use std::sync::Arc;

use peti_core::auth::SessionCredentialCache;
use peti_core::secrets::SecretStore;
use peti_core::storage::Storage;
use serde_json::Value;
use studio_mcp::{BoxFuture, McpHandler, McpServerInfo};

use crate::tools::{ToolContext, dispatch_tool, list_tool_definitions};

const SERVER_INSTRUCTIONS: &str = "Peti is a native Windows S3 Object Storage Explorer. \
Use list_spaces to discover configured Spaces (ID or case-insensitive name), then list_buckets, \
list_objects, head_object, read_object (range-bounded, never dumps raw binary), presign_url, \
download_file (atomic .part rename), upload_file, or delete_object. \
Secrets and session tokens are never returned. Mutating tools (upload_file, delete_object) are \
unconditionally blocked on Protected Spaces and whenever --read-only is enabled.";

pub struct PetiMcpHandler {
    storage: Storage,
    secrets: Arc<dyn SecretStore>,
    sessions: SessionCredentialCache,
    read_only: bool,
}

impl PetiMcpHandler {
    pub fn new(storage: Storage, secrets: Arc<dyn SecretStore>, read_only: bool) -> Self {
        Self {
            storage,
            secrets,
            sessions: SessionCredentialCache::new(),
            read_only,
        }
    }
}

impl McpHandler for PetiMcpHandler {
    fn server_info(&self) -> McpServerInfo {
        McpServerInfo {
            name: "peti".to_string(),
            version: env!("CARGO_PKG_VERSION").to_string(),
            instructions: SERVER_INSTRUCTIONS.to_string(),
            supports_resources: false,
        }
    }

    fn list_tools(&self) -> Value {
        list_tool_definitions()
    }

    fn call_tool(&self, name: String, arguments: Value) -> BoxFuture<'_, Result<Value, Value>> {
        Box::pin(async move {
            let ctx = ToolContext {
                storage: &self.storage,
                secrets: self.secrets.as_ref(),
                sessions: &self.sessions,
                read_only: self.read_only,
            };
            dispatch_tool(&ctx, &name, arguments).await
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tools::TOOL_NAMES;
    use peti_core::auth::AuthConfig;
    use peti_core::secrets::{MemorySecretStore, space_secret_key};
    use peti_core::storage::{Bookmark, Space};
    use serde_json::json;
    use studio_mcp::handle_jsonrpc_message;

    fn make_handler(
        read_only: bool,
    ) -> (
        PetiMcpHandler,
        Storage,
        Arc<MemorySecretStore>,
        Space,
        Space,
    ) {
        let storage = Storage::open_in_memory().unwrap();
        let secrets = Arc::new(MemorySecretStore::new());

        let mut dev = Space::new(
            "Dev Sandbox".to_string(),
            "#2FD3A0".to_string(),
            None,
            false,
            AuthConfig::StaticKey {
                access_key_id: "AKIAIOSFODNN7EXAMPLE".to_string(),
                region: "us-east-1".to_string(),
                endpoint_url: Some("http://127.0.0.1:9000".to_string()),
                force_path_style: true,
                provider_preset: Some("minio".to_string()),
            },
            0,
        );
        dev.manual_buckets = vec!["dev-bucket".to_string()];
        storage.upsert_space(&dev).unwrap();
        secrets
            .set_secret(&space_secret_key(&dev.id), "TOP_SECRET_DEV_KEY_12345")
            .unwrap();
        storage
            .upsert_bookmark(&Bookmark {
                id: "bm-1".to_string(),
                space_id: dev.id.clone(),
                label: "Logs".to_string(),
                bucket: "dev-bucket".to_string(),
                prefix: "logs/".to_string(),
                sort_order: 0,
                created_at: chrono::Utc::now(),
            })
            .unwrap();

        let prod = Space::new(
            "Prod AWS".to_string(),
            "#F97316".to_string(),
            None,
            true,
            AuthConfig::TempCredentials {
                region: "ap-southeast-1".to_string(),
                endpoint_url: None,
                force_path_style: false,
            },
            1,
        );
        storage.upsert_space(&prod).unwrap();

        let handler = PetiMcpHandler::new(storage.clone(), secrets.clone(), read_only);
        (handler, storage, secrets, dev, prod)
    }

    #[tokio::test]
    async fn handshake_ping_and_tools_list_register_all_nine_tools() {
        let (handler, ..) = make_handler(false);

        let init = handle_jsonrpc_message(
            &handler,
            json!({
                "jsonrpc": "2.0",
                "id": 1,
                "method": "initialize",
                "params": { "protocolVersion": "2025-03-26" }
            }),
        )
        .await
        .unwrap();
        assert_eq!(init["result"]["serverInfo"]["name"], "peti");
        assert_eq!(
            init["result"]["serverInfo"]["version"],
            env!("CARGO_PKG_VERSION")
        );
        assert!(
            init["result"]["instructions"]
                .as_str()
                .unwrap()
                .contains("Protected")
        );

        let ping = handle_jsonrpc_message(&handler, json!({ "id": 2, "method": "ping" }))
            .await
            .unwrap();
        assert_eq!(ping["result"], json!({}));

        let list = handle_jsonrpc_message(&handler, json!({ "id": 3, "method": "tools/list" }))
            .await
            .unwrap();
        let tools = list["result"]["tools"].as_array().unwrap();
        assert_eq!(tools.len(), 9);
        for expected in TOOL_NAMES {
            let tool = tools
                .iter()
                .find(|t| t["name"] == *expected)
                .unwrap_or_else(|| panic!("missing tool {expected}"));
            assert!(tool["description"].as_str().is_some_and(|s| !s.is_empty()));
            assert_eq!(tool["inputSchema"]["type"], "object");
        }
    }

    #[tokio::test]
    async fn list_spaces_returns_metadata_without_secrets() {
        let (handler, _storage, _secrets, dev, prod) = make_handler(false);

        let resp = handle_jsonrpc_message(
            &handler,
            json!({
                "jsonrpc": "2.0",
                "id": 10,
                "method": "tools/call",
                "params": { "name": "list_spaces", "arguments": {} }
            }),
        )
        .await
        .unwrap();

        let serialized = resp.to_string();
        assert!(!serialized.contains("TOP_SECRET_DEV_KEY_12345"));
        assert!(!serialized.contains("secret_access_key"));
        assert!(!serialized.contains("session_token"));
        assert!(!serialized.contains("AKIAIOSFODNN7EXAMPLE"));

        assert_eq!(resp["result"]["isError"], false);
        let text = resp["result"]["content"][0]["text"].as_str().unwrap();
        let payload: Value = serde_json::from_str(text).unwrap();
        let spaces = payload["spaces"].as_array().unwrap();
        assert_eq!(spaces.len(), 2);

        let dev_row = spaces.iter().find(|s| s["id"] == dev.id).unwrap();
        assert_eq!(dev_row["name"], "Dev Sandbox");
        assert_eq!(dev_row["auth_mode"], "static_key");
        assert_eq!(dev_row["region"], "us-east-1");
        assert_eq!(dev_row["endpoint_url"], "http://127.0.0.1:9000");
        assert_eq!(dev_row["is_protected"], false);
        assert_eq!(dev_row["manual_buckets"], json!(["dev-bucket"]));
        assert_eq!(dev_row["bookmark_count"], 1);

        let prod_row = spaces.iter().find(|s| s["id"] == prod.id).unwrap();
        assert_eq!(prod_row["is_protected"], true);
        assert_eq!(prod_row["bookmark_count"], 0);
    }

    #[tokio::test]
    async fn read_only_mode_blocks_upload_and_delete_on_all_spaces() {
        let (handler, ..) = make_handler(true);

        for (tool, args) in [
            (
                "upload_file",
                json!({
                    "space": "Dev Sandbox",
                    "bucket": "dev-bucket",
                    "key": "test.txt",
                    "local_path": "C:/nonexistent/file.txt"
                }),
            ),
            (
                "delete_object",
                json!({
                    "space": "dev sandbox",
                    "bucket": "dev-bucket",
                    "key": "test.txt"
                }),
            ),
        ] {
            let resp = handle_jsonrpc_message(
                &handler,
                json!({
                    "jsonrpc": "2.0",
                    "id": 20,
                    "method": "tools/call",
                    "params": { "name": tool, "arguments": args }
                }),
            )
            .await
            .unwrap();
            assert_eq!(
                resp["result"]["isError"], true,
                "{tool} must fail in --read-only mode"
            );
            let msg = resp["result"]["content"][0]["text"].as_str().unwrap();
            assert!(
                msg.to_ascii_lowercase().contains("read-only"),
                "unexpected error for {tool}: {msg}"
            );
        }
    }

    #[tokio::test]
    async fn protected_space_blocks_upload_and_delete_even_when_writable() {
        let (handler, ..) = make_handler(false);

        for (tool, args) in [
            (
                "upload_file",
                json!({
                    "space": "prod aws",
                    "bucket": "prod-bucket",
                    "key": "important.json",
                    "local_path": "C:/nonexistent/file.txt"
                }),
            ),
            (
                "delete_object",
                json!({
                    "space": "Prod AWS",
                    "bucket": "prod-bucket",
                    "key": "important.json"
                }),
            ),
        ] {
            let resp = handle_jsonrpc_message(
                &handler,
                json!({
                    "jsonrpc": "2.0",
                    "id": 30,
                    "method": "tools/call",
                    "params": { "name": tool, "arguments": args }
                }),
            )
            .await
            .unwrap();
            assert_eq!(
                resp["result"]["isError"], true,
                "{tool} must fail on a Protected Space"
            );
            let msg = resp["result"]["content"][0]["text"].as_str().unwrap();
            assert!(
                msg.to_ascii_lowercase().contains("protected"),
                "unexpected error for {tool}: {msg}"
            );
        }
    }
}
