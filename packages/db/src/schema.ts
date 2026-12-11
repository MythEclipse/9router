// ⚠️ AGENT/DEV: Bump this by +1 EVERY TIME you change the schema below
// (add/remove/alter a table, column, or index in TABLES). It drives the
// pre-change safety backup in migrate.js: when the stored version is lower,
// one lightweight DB backup is taken before applying schema changes. Forgetting
// to bump only skips that backup - it does NOT break the additive auto-sync.
export const SCHEMA_VERSION = 19

export const PRAGMA_SQL = `
PRAGMA journal_mode = WAL;
PRAGMA synchronous = NORMAL;
PRAGMA temp_store = MEMORY;
PRAGMA mmap_size = 30000000;
PRAGMA cache_size = -64000;
PRAGMA foreign_keys = ON;
PRAGMA busy_timeout = 5000;
`

/** One table definition in the declarative schema. */
export interface TableDef {
	columns: Record<string, string>
	/** Composite primary key, when the table has one (e.g. `kv(scope, key)`). */
	primaryKey?: string
	indexes?: string[]
}

/** The declarative schema, keyed by table name. */
export type SchemaTables = Record<string, TableDef>

// Declarative current schema. Used by syncSchemaFromTables() to
// auto-add missing tables/columns/indexes after versioned migrations.
// For destructive changes (drop/rename/type-change), write a migration file.
export const TABLES: SchemaTables = {
	_meta: {
		columns: {
			key: "TEXT PRIMARY KEY",
			value: "TEXT NOT NULL",
		},
	},
	settings: {
		columns: {
			id: "INTEGER PRIMARY KEY CHECK (id = 1)",
			data: "TEXT NOT NULL",
		},
	},
	providerConnections: {
		columns: {
			id: "TEXT PRIMARY KEY",
			provider: "TEXT NOT NULL",
			authType: "TEXT NOT NULL",
			name: "TEXT",
			email: "TEXT",
			priority: "INTEGER",
			isActive: "INTEGER DEFAULT 1",
			data: "TEXT NOT NULL",
			createdAt: "TEXT NOT NULL",
			updatedAt: "TEXT NOT NULL",
		},
		indexes: [
			"CREATE INDEX IF NOT EXISTS idx_pc_provider ON providerConnections(provider)",
			"CREATE INDEX IF NOT EXISTS idx_pc_provider_active ON providerConnections(provider, isActive)",
			"CREATE INDEX IF NOT EXISTS idx_pc_priority ON providerConnections(provider, priority)",
		],
	},
	providerNodes: {
		columns: {
			id: "TEXT PRIMARY KEY",
			type: "TEXT",
			name: "TEXT",
			data: "TEXT NOT NULL",
			createdAt: "TEXT NOT NULL",
			updatedAt: "TEXT NOT NULL",
		},
		indexes: ["CREATE INDEX IF NOT EXISTS idx_pn_type ON providerNodes(type)"],
	},
	proxyPools: {
		columns: {
			id: "TEXT PRIMARY KEY",
			isActive: "INTEGER DEFAULT 1",
			testStatus: "TEXT",
			data: "TEXT NOT NULL",
			createdAt: "TEXT NOT NULL",
			updatedAt: "TEXT NOT NULL",
		},
		indexes: [
			"CREATE INDEX IF NOT EXISTS idx_pp_active ON proxyPools(isActive)",
			"CREATE INDEX IF NOT EXISTS idx_pp_status ON proxyPools(testStatus)",
		],
	},
	apiKeys: {
		columns: {
			id: "TEXT PRIMARY KEY",
			key: "TEXT UNIQUE NOT NULL",
			name: "TEXT",
			machineId: "TEXT",
			isActive: "INTEGER DEFAULT 1",
			createdAt: "TEXT NOT NULL",
			tokenLimit: "INTEGER DEFAULT 0",
			usedTokens: "INTEGER DEFAULT 0",
			resetInterval: "TEXT DEFAULT 'never'",
			lastResetAt: "TEXT",
			allowedModels: "TEXT DEFAULT '*'",
			allowedEndpoints: "TEXT DEFAULT '[]'",
			rpmLimit: "INTEGER DEFAULT 0",
			tpmLimit: "INTEGER DEFAULT 0",
			ipWhitelist: "TEXT DEFAULT ''",
			expiresAt: "TEXT",
			systemPrompt: "TEXT DEFAULT ''",
			permissions: "TEXT DEFAULT ''",
			createdBy: "TEXT DEFAULT ''",
			// One key is bounded by exactly one kind of budget: tokens, money, or requests.
			// Three caps can be stored at once (a key may switch later without losing the
			// other numbers) but only the selected one is enforced, so a key can never be
			// blocked by a limit the owner meant to replace.
			limitKind: "TEXT DEFAULT 'tokens'",
			requestLimit: "INTEGER DEFAULT 0",
			usedRequests: "INTEGER DEFAULT 0",
			dailyCostLimit: "REAL DEFAULT 0",
			costSpent: "REAL DEFAULT 0",
			costDay: "TEXT DEFAULT ''",
			// Per-key access control: restricted=1 means key may only call combos/models
			// listed in accessAllow (JSON array, resolved identity match).
			accessRestricted: "INTEGER DEFAULT 0",
			accessAllow: "TEXT DEFAULT '[]'",
		},
		indexes: ["CREATE INDEX IF NOT EXISTS idx_ak_key ON apiKeys(key)"],
	},
	combos: {
		columns: {
			id: "TEXT PRIMARY KEY",
			name: "TEXT UNIQUE NOT NULL",
			kind: "TEXT",
			models: "TEXT NOT NULL",
			// 0 means auto: the window follows the largest member model.
			contextWindow: "INTEGER DEFAULT 0",
			createdAt: "TEXT NOT NULL",
			updatedAt: "TEXT NOT NULL",
		},
		indexes: ["CREATE INDEX IF NOT EXISTS idx_combo_name ON combos(name)"],
	},
	kv: {
		columns: {
			scope: "TEXT NOT NULL",
			key: "TEXT NOT NULL",
			value: "TEXT NOT NULL",
		},
		primaryKey: "PRIMARY KEY (scope, key)",
		indexes: ["CREATE INDEX IF NOT EXISTS idx_kv_scope ON kv(scope)"],
	},
	usageHistory: {
		columns: {
			id: "INTEGER PRIMARY KEY AUTOINCREMENT",
			timestamp: "TEXT NOT NULL",
			provider: "TEXT",
			model: "TEXT",
			connectionId: "TEXT",
			apiKey: "TEXT",
			endpoint: "TEXT",
			promptTokens: "INTEGER DEFAULT 0",
			completionTokens: "INTEGER DEFAULT 0",
			cost: "REAL DEFAULT 0",
			status: "TEXT",
			tokens: "TEXT",
			meta: "TEXT",
			requestId: "TEXT",
			// Wall-clock cost of the request, measured at the one place that sees both ends
			// of the stream. It used to live only in `requestDetails.data`, which is pruned,
			// so every latency question was unanswerable a week later.
			latencyMs: "INTEGER",
			// Time to first token. NULL means "not a stream", not "unknown": a non-streaming
			// answer has no first token to time, and averaging a zero into the percentile
			// would report a stream that starts instantly.
			ttftMs: "INTEGER",
			// 1 when the answer came from the prompt cache, so a zero-cost row is
			// distinguishable from a request that genuinely cost nothing.
			cached: "INTEGER DEFAULT 0",
		},
		indexes: [
			"CREATE INDEX IF NOT EXISTS idx_uh_ts ON usageHistory(timestamp DESC)",
			// Per-key usage and quota windows should seek only that key's time range.
			"CREATE INDEX IF NOT EXISTS idx_uh_api_key_ts ON usageHistory(apiKey, timestamp DESC)",
			"CREATE INDEX IF NOT EXISTS idx_uh_provider ON usageHistory(provider)",
			"CREATE INDEX IF NOT EXISTS idx_uh_model ON usageHistory(model)",
			"CREATE INDEX IF NOT EXISTS idx_uh_conn ON usageHistory(connectionId)",
			// Dedupe looks a request up by this on every write; without the index that
			// is a full table scan (669us vs 6us at 8k rows, measured).
			"CREATE INDEX IF NOT EXISTS idx_uh_request_id ON usageHistory(requestId)",
		],
	},
	usageDaily: {
		columns: {
			dateKey: "TEXT PRIMARY KEY",
			data: "TEXT NOT NULL",
		},
	},
	usagePending: {
		columns: {
			id: "INTEGER PRIMARY KEY AUTOINCREMENT",
			dateKey: "TEXT NOT NULL",
			entry: "TEXT NOT NULL",
		},
		indexes: ["CREATE INDEX IF NOT EXISTS idx_up_date ON usagePending(dateKey)"],
	},
	// Persistent security trail. loginLimiter kept failures in a Map that died
	// with the process, so repeated probing across restarts was invisible.
	securityEvents: {
		columns: {
			id: "INTEGER PRIMARY KEY AUTOINCREMENT",
			at: "TEXT NOT NULL",
			type: "TEXT NOT NULL",
			severity: "TEXT NOT NULL",
			ip: "TEXT NOT NULL",
			actor: "TEXT",
			method: "TEXT",
			path: "TEXT",
			status: "INTEGER DEFAULT 0",
			detail: "TEXT",
			userAgent: "TEXT",
		},
		indexes: [
			"CREATE INDEX IF NOT EXISTS idx_se_at ON securityEvents(at DESC)",
			"CREATE INDEX IF NOT EXISTS idx_se_severity ON securityEvents(severity)",
			"CREATE INDEX IF NOT EXISTS idx_se_type ON securityEvents(type)",
		],
	},
	// Recent dashboard/API traffic (excluding LLM streams), trimmed in place.
	accessEvents: {
		columns: {
			id: "INTEGER PRIMARY KEY AUTOINCREMENT",
			at: "TEXT NOT NULL",
			method: "TEXT",
			path: "TEXT",
			status: "INTEGER DEFAULT 0",
			ms: "INTEGER DEFAULT 0",
			ip: "TEXT",
			role: "TEXT",
		},
		indexes: ["CREATE INDEX IF NOT EXISTS idx_ae_at ON accessEvents(at DESC)"],
	},
	requestDetails: {
		columns: {
			id: "TEXT PRIMARY KEY",
			timestamp: "TEXT NOT NULL",
			provider: "TEXT",
			model: "TEXT",
			connectionId: "TEXT",
			status: "TEXT",
			data: "TEXT NOT NULL",
		},
		indexes: [
			"CREATE INDEX IF NOT EXISTS idx_rd_ts ON requestDetails(timestamp DESC)",
			"CREATE INDEX IF NOT EXISTS idx_rd_provider ON requestDetails(provider)",
			"CREATE INDEX IF NOT EXISTS idx_rd_model ON requestDetails(model)",
			"CREATE INDEX IF NOT EXISTS idx_rd_conn ON requestDetails(connectionId)",
		],
	},
	errorLogs: {
		columns: {
			id: "INTEGER PRIMARY KEY AUTOINCREMENT",
			timestamp: "TEXT NOT NULL",
			provider: "TEXT",
			model: "TEXT",
			endpoint: "TEXT",
			statusCode: "INTEGER",
			errorMessage: "TEXT NOT NULL",
			errorType: "TEXT",
			stack: "TEXT",
			payload: "TEXT",
		},
		indexes: ["CREATE INDEX IF NOT EXISTS idx_el_ts ON errorLogs(timestamp DESC)"],
	},
}

/** `CREATE TABLE IF NOT EXISTS` for one table of {@link TABLES}. */
export function buildCreateTableSql(name: string, def: TableDef): string {
	const cols = Object.entries(def.columns).map(([k, v]) => `${k} ${v}`)
	if (def.primaryKey) cols.push(def.primaryKey)
	return `CREATE TABLE IF NOT EXISTS ${name} (${cols.join(", ")})`
}
