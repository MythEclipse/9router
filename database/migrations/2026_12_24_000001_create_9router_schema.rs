use laravel::db;

pub async fn migrate(_tx: &mut db::Transaction<'_>) -> laravel::Result<()> {
    // The 9router schema is kept byte-compatible with the legacy SQLite database so an
    // existing DATA_DIR can be opened without an export/import step. Every statement is
    // idempotent and additive.
    db::query!(
        r#"
CREATE TABLE IF NOT EXISTS _meta (key TEXT PRIMARY KEY, value TEXT NOT NULL);
CREATE TABLE IF NOT EXISTS settings (id INTEGER PRIMARY KEY CHECK (id = 1), data TEXT NOT NULL);
CREATE TABLE IF NOT EXISTS providerConnections (id TEXT PRIMARY KEY, provider TEXT NOT NULL, authType TEXT NOT NULL, name TEXT, email TEXT, priority INTEGER, isActive INTEGER DEFAULT 1, data TEXT NOT NULL, createdAt TEXT NOT NULL, updatedAt TEXT NOT NULL);
CREATE INDEX IF NOT EXISTS idx_pc_provider ON providerConnections(provider);
CREATE INDEX IF NOT EXISTS idx_pc_provider_active ON providerConnections(provider, isActive);
CREATE INDEX IF NOT EXISTS idx_pc_priority ON providerConnections(provider, priority);
CREATE TABLE IF NOT EXISTS providerNodes (id TEXT PRIMARY KEY, type TEXT, name TEXT, data TEXT NOT NULL, createdAt TEXT NOT NULL, updatedAt TEXT NOT NULL);
CREATE INDEX IF NOT EXISTS idx_pn_type ON providerNodes(type);
CREATE TABLE IF NOT EXISTS proxyPools (id TEXT PRIMARY KEY, isActive INTEGER DEFAULT 1, testStatus TEXT, data TEXT NOT NULL, createdAt TEXT NOT NULL, updatedAt TEXT NOT NULL);
CREATE INDEX IF NOT EXISTS idx_pp_active ON proxyPools(isActive);
CREATE INDEX IF NOT EXISTS idx_pp_status ON proxyPools(testStatus);
CREATE TABLE IF NOT EXISTS apiKeys (id TEXT PRIMARY KEY, key TEXT UNIQUE NOT NULL, name TEXT, machineId TEXT, isActive INTEGER DEFAULT 1, createdAt TEXT NOT NULL, tokenLimit INTEGER DEFAULT 0, usedTokens INTEGER DEFAULT 0, resetInterval TEXT DEFAULT 'never', lastResetAt TEXT, allowedModels TEXT DEFAULT '*', allowedEndpoints TEXT DEFAULT '[]', rpmLimit INTEGER DEFAULT 0, tpmLimit INTEGER DEFAULT 0, ipWhitelist TEXT DEFAULT '', expiresAt TEXT, systemPrompt TEXT DEFAULT '', permissions TEXT DEFAULT '', createdBy TEXT DEFAULT '', limitKind TEXT DEFAULT 'tokens', requestLimit INTEGER DEFAULT 0, usedRequests INTEGER DEFAULT 0, dailyCostLimit REAL DEFAULT 0, costSpent REAL DEFAULT 0, costDay TEXT DEFAULT '', accessRestricted INTEGER DEFAULT 0, accessAllow TEXT DEFAULT '[]');
CREATE INDEX IF NOT EXISTS idx_ak_key ON apiKeys(key);
CREATE TABLE IF NOT EXISTS combos (id TEXT PRIMARY KEY, name TEXT UNIQUE NOT NULL, kind TEXT, models TEXT NOT NULL, contextWindow INTEGER DEFAULT 0, createdAt TEXT NOT NULL, updatedAt TEXT NOT NULL);
CREATE INDEX IF NOT EXISTS idx_combo_name ON combos(name);
CREATE TABLE IF NOT EXISTS kv (scope TEXT NOT NULL, key TEXT NOT NULL, value TEXT NOT NULL, PRIMARY KEY (scope, key));
CREATE INDEX IF NOT EXISTS idx_kv_scope ON kv(scope);
CREATE TABLE IF NOT EXISTS usageHistory (id INTEGER PRIMARY KEY AUTOINCREMENT, timestamp TEXT NOT NULL, provider TEXT, model TEXT, connectionId TEXT, apiKey TEXT, endpoint TEXT, promptTokens INTEGER DEFAULT 0, completionTokens INTEGER DEFAULT 0, cost REAL DEFAULT 0, status TEXT, tokens TEXT, meta TEXT, requestId TEXT, latencyMs INTEGER, ttftMs INTEGER, cached INTEGER DEFAULT 0);
CREATE INDEX IF NOT EXISTS idx_uh_ts ON usageHistory(timestamp DESC);
CREATE INDEX IF NOT EXISTS idx_uh_api_key_ts ON usageHistory(apiKey, timestamp DESC);
CREATE INDEX IF NOT EXISTS idx_uh_provider ON usageHistory(provider);
CREATE INDEX IF NOT EXISTS idx_uh_model ON usageHistory(model);
CREATE INDEX IF NOT EXISTS idx_uh_conn ON usageHistory(connectionId);
CREATE INDEX IF NOT EXISTS idx_uh_request_id ON usageHistory(requestId);
CREATE TABLE IF NOT EXISTS usageDaily (dateKey TEXT PRIMARY KEY, data TEXT NOT NULL);
CREATE TABLE IF NOT EXISTS usagePending (id INTEGER PRIMARY KEY AUTOINCREMENT, dateKey TEXT NOT NULL, entry TEXT NOT NULL);
CREATE INDEX IF NOT EXISTS idx_up_date ON usagePending(dateKey);
CREATE TABLE IF NOT EXISTS securityEvents (id INTEGER PRIMARY KEY AUTOINCREMENT, at TEXT NOT NULL, type TEXT NOT NULL, severity TEXT NOT NULL, ip TEXT NOT NULL, actor TEXT, method TEXT, path TEXT, status INTEGER DEFAULT 0, detail TEXT, userAgent TEXT);
CREATE INDEX IF NOT EXISTS idx_se_at ON securityEvents(at DESC);
CREATE INDEX IF NOT EXISTS idx_se_severity ON securityEvents(severity);
CREATE INDEX IF NOT EXISTS idx_se_type ON securityEvents(type);
CREATE TABLE IF NOT EXISTS accessEvents (id INTEGER PRIMARY KEY AUTOINCREMENT, at TEXT NOT NULL, method TEXT, path TEXT, status INTEGER DEFAULT 0, ms INTEGER DEFAULT 0, ip TEXT, role TEXT);
CREATE INDEX IF NOT EXISTS idx_ae_at ON accessEvents(at DESC);
CREATE TABLE IF NOT EXISTS requestDetails (id TEXT PRIMARY KEY, timestamp TEXT NOT NULL, provider TEXT, model TEXT, connectionId TEXT, status TEXT, data TEXT NOT NULL);
CREATE INDEX IF NOT EXISTS idx_rd_ts ON requestDetails(timestamp DESC);
CREATE INDEX IF NOT EXISTS idx_rd_provider ON requestDetails(provider);
CREATE INDEX IF NOT EXISTS idx_rd_model ON requestDetails(model);
CREATE INDEX IF NOT EXISTS idx_rd_conn ON requestDetails(connectionId);
CREATE TABLE IF NOT EXISTS errorLogs (id INTEGER PRIMARY KEY AUTOINCREMENT, timestamp TEXT NOT NULL, provider TEXT, model TEXT, endpoint TEXT, statusCode INTEGER, errorMessage TEXT NOT NULL, errorType TEXT, stack TEXT, payload TEXT);
CREATE INDEX IF NOT EXISTS idx_el_ts ON errorLogs(timestamp DESC);
CREATE TABLE IF NOT EXISTS api_keys (id TEXT PRIMARY KEY, name TEXT NOT NULL, key_prefix TEXT NOT NULL UNIQUE, key_hash TEXT NOT NULL, created_at INTEGER NOT NULL, last_used_at INTEGER, revoked_at INTEGER);
CREATE INDEX IF NOT EXISTS idx_api_keys_key_prefix ON api_keys (key_prefix);
CREATE TABLE IF NOT EXISTS activity (id TEXT PRIMARY KEY, action TEXT NOT NULL, subject TEXT NOT NULL, payload TEXT, at INTEGER NOT NULL);
CREATE INDEX IF NOT EXISTS idx_activity_at ON activity (at DESC);
CREATE INDEX IF NOT EXISTS idx_activity_subject ON activity (subject);
CREATE TABLE IF NOT EXISTS user (id TEXT PRIMARY KEY, name TEXT NOT NULL, email TEXT NOT NULL UNIQUE, email_verified INTEGER NOT NULL DEFAULT 0, image TEXT, created_at INTEGER NOT NULL, updated_at INTEGER NOT NULL);
CREATE TABLE IF NOT EXISTS session (id TEXT PRIMARY KEY, user_id TEXT NOT NULL REFERENCES user (id) ON DELETE CASCADE, token TEXT NOT NULL UNIQUE, expires_at INTEGER NOT NULL, ip_address TEXT, user_agent TEXT, created_at INTEGER NOT NULL, updated_at INTEGER NOT NULL);
CREATE INDEX IF NOT EXISTS idx_session_user_id ON session (user_id);
CREATE TABLE IF NOT EXISTS account (id TEXT PRIMARY KEY, user_id TEXT NOT NULL REFERENCES user (id) ON DELETE CASCADE, account_id TEXT NOT NULL, provider_id TEXT NOT NULL, access_token TEXT, refresh_token TEXT, id_token TEXT, access_token_expires_at INTEGER, refresh_token_expires_at INTEGER, scope TEXT, password TEXT, created_at INTEGER NOT NULL, updated_at INTEGER NOT NULL);
CREATE INDEX IF NOT EXISTS idx_account_user_id ON account (user_id);
CREATE TABLE IF NOT EXISTS verification (id TEXT PRIMARY KEY, identifier TEXT NOT NULL, value TEXT NOT NULL, expires_at INTEGER NOT NULL, created_at INTEGER, updated_at INTEGER);
CREATE INDEX IF NOT EXISTS idx_verification_identifier ON verification (identifier);
CREATE TABLE IF NOT EXISTS idempotency_keys (key TEXT PRIMARY KEY, fingerprint TEXT NOT NULL, state TEXT NOT NULL, status INTEGER, content_type TEXT, body TEXT, created_at INTEGER NOT NULL, expires_at INTEGER NOT NULL);
CREATE INDEX IF NOT EXISTS idx_idempotency_expires ON idempotency_keys (expires_at);
"#
    )
    .unprepared()
    .await?;

    db::query!("INSERT OR REPLACE INTO _meta (key, value) VALUES ('schema_version', '19')")
        .statement()
        .await?;

    Ok(())
}
