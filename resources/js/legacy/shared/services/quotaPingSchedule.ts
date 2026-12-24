export const PING_SCHEDULE_DEFAULTS = { enabled: false, intervalHours: 5, anchorTime: "00:00", timezone: "UTC", slotsPerDay: 4 };
export function getLocalTimezone() { try { return Intl.DateTimeFormat().resolvedOptions().timeZone || "UTC"; } catch { return "UTC"; } }
export function getScheduleSlotLabels() { return []; }
export function getScheduleSlots() { return []; }
export function maxSlotsPerDay(intervalHours = 5) { return Math.max(1, Math.floor(24 / Math.max(1, Number(intervalHours) || 5))); }
export function parseAnchor(anchor = "00:00") { const [h = 0, m = 0] = String(anchor).split(":").map(Number); return { hour: Number.isFinite(h) ? h : 0, minute: Number.isFinite(m) ? m : 0 }; }
