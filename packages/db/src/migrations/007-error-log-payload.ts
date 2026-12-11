import type { DbAdapter } from "../types.ts"
import type { Migration } from "./index.ts"

const migration: Migration = {
	version: 7,
	name: "error log payload",
	up(db: DbAdapter) {
		const columns = db.all<{ name: string }>("PRAGMA table_info(errorLogs)")
		if (columns.length > 0 && !columns.some((column) => column.name === "payload")) {
			db.exec("ALTER TABLE errorLogs ADD COLUMN payload TEXT")
		}
	},
}

export default migration
