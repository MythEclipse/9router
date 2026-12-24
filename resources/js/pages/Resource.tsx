import { useEffect, useMemo, useState } from 'react';
import AppLayout from '../layouts/AppLayout';

interface ResourceAction {
    label: string;
    method: string;
    url: string;
}

interface ResourceProps {
    title: string;
    endpoint: string;
    editable?: boolean;
    actions?: ResourceAction[];
    data?: unknown;
}

type Row = Record<string, unknown>;

function isRecord(value: unknown): value is Row {
    return typeof value === 'object' && value !== null && !Array.isArray(value);
}

function isRecordArray(value: unknown): value is Row[] {
    return Array.isArray(value) && value.length > 0 && value.every((item) => isRecord(item));
}

function cellText(value: unknown): string {
    if (value === null || value === undefined) return '—';
    if (typeof value === 'string') return value;
    if (typeof value === 'number' || typeof value === 'boolean') return String(value);
    return JSON.stringify(value);
}

function isScalar(value: unknown): boolean {
    return value === null || ['string', 'number', 'boolean'].includes(typeof value);
}

function columnsOf(rows: Row[]): string[] {
    const seen = new Set<string>();
    for (const row of rows) {
        for (const key of Object.keys(row)) seen.add(key);
        if (seen.size >= 14) break;
    }
    return [...seen];
}

function DataTable({ rows }: { rows: Row[] }) {
    const [query, setQuery] = useState('');
    const [sortKey, setSortKey] = useState<string | null>(null);
    const [sortAsc, setSortAsc] = useState(true);
    const [expanded, setExpanded] = useState<number | null>(null);

    const columns = useMemo(() => columnsOf(rows), [rows]);
    const filtered = useMemo(() => {
        const needle = query.trim().toLowerCase();
        const list = needle
            ? rows.filter((row) => columns.some((column) => cellText(row[column]).toLowerCase().includes(needle)))
            : rows;
        if (!sortKey) return list;
        return [...list].sort((left, right) => {
            const a = cellText(left[sortKey]);
            const b = cellText(right[sortKey]);
            return sortAsc ? a.localeCompare(b) : b.localeCompare(a);
        });
    }, [rows, columns, query, sortKey, sortAsc]);

    function toggleSort(column: string) {
        if (sortKey === column) {
            setSortAsc((value) => !value);
        } else {
            setSortKey(column);
            setSortAsc(true);
        }
    }

    return (
        <div>
            <div className="mb-2 flex items-center gap-2">
                <input
                    value={query}
                    onChange={(event) => setQuery(event.target.value)}
                    placeholder={`Search ${rows.length} rows…`}
                    className="w-64 rounded border border-zinc-300 px-3 py-1 text-xs dark:border-zinc-700 dark:bg-zinc-800"
                />
                <span className="text-xs text-text-muted">
                    {filtered.length} of {rows.length}
                </span>
            </div>
            <div className="overflow-auto rounded-lg border border-zinc-200 bg-white dark:border-zinc-800 dark:bg-zinc-900">
                <table className="w-full text-left text-xs">
                    <thead className="border-b border-zinc-200 bg-zinc-50 dark:border-zinc-800 dark:bg-zinc-800/50">
                        <tr>
                            {columns.map((column) => (
                                <th
                                    key={column}
                                    onClick={() => toggleSort(column)}
                                    className="cursor-pointer select-none whitespace-nowrap px-3 py-2 font-medium"
                                >
                                    {column}
                                    {sortKey === column ? (sortAsc ? ' ↑' : ' ↓') : ''}
                                </th>
                            ))}
                            <th className="w-8 px-3 py-2" />
                        </tr>
                    </thead>
                    <tbody>
                        {filtered.map((row, index) => {
                            const rawKey = row.id ?? row.key ?? row.name;
                            const key = rawKey === undefined || rawKey === null ? String(index) : cellText(rawKey);
                            const open = expanded === index;
                            return (
                                <FragmentRow
                                    key={key}
                                    row={row}
                                    columns={columns}
                                    open={open}
                                    onToggle={() => setExpanded(open ? null : index)}
                                />
                            );
                        })}
                    </tbody>
                </table>
                {filtered.length === 0 && <p className="p-4 text-center text-xs text-text-muted">No matching rows.</p>}
            </div>
        </div>
    );
}

function FragmentRow({
    row,
    columns,
    open,
    onToggle,
}: {
    row: Row;
    columns: string[];
    open: boolean;
    onToggle: () => void;
}) {
    return (
        <>
            <tr
                onClick={onToggle}
                className="cursor-pointer border-b border-zinc-100 last:border-0 hover:bg-zinc-50 dark:border-zinc-800 dark:hover:bg-zinc-800/50"
            >
                {columns.map((column) => (
                    <td key={column} className="max-w-[280px] truncate px-3 py-1.5 font-mono">
                        {cellText(row[column])}
                    </td>
                ))}
                <td className="px-3 py-1.5 text-zinc-400">{open ? '▾' : '▸'}</td>
            </tr>
            {open && (
                <tr className="border-b border-zinc-100 dark:border-zinc-800">
                    <td colSpan={columns.length + 1} className="bg-zinc-50 p-3 dark:bg-zinc-800/30">
                        <pre className="max-h-80 overflow-auto text-[11px]">{JSON.stringify(row, null, 2)}</pre>
                    </td>
                </tr>
            )}
        </>
    );
}

function JsonBlock({ value }: { value: unknown }) {
    return (
        <pre className="max-h-96 overflow-auto rounded-lg border border-zinc-200 bg-white p-3 text-[11px] dark:border-zinc-800 dark:bg-zinc-900">
            {JSON.stringify(value, null, 2)}
        </pre>
    );
}

function Section({ name, value }: { name: string; value: unknown }) {
    const [raw, setRaw] = useState(false);
    const rows = isRecordArray(value);
    const entries = isRecord(value) ? Object.entries(value) : null;
    return (
        <section className="mb-6">
            <div className="mb-2 flex items-center justify-between">
                <h2 className="text-sm font-medium">{name}</h2>
                <button
                    onClick={() => setRaw((current) => !current)}
                    className="rounded border border-zinc-300 px-2 py-0.5 text-xs dark:border-zinc-700"
                >
                    {raw ? 'View' : 'JSON'}
                </button>
            </div>
            {raw ? (
                <JsonBlock value={value} />
            ) : rows ? (
                <DataTable rows={value as Row[]} />
            ) : entries ? (
                <div className="overflow-hidden rounded-lg border border-zinc-200 bg-white text-xs dark:border-zinc-800 dark:bg-zinc-900">
                    {entries.map(([key, item]) => (
                        <div
                            key={key}
                            className="flex justify-between gap-4 border-b border-zinc-100 px-3 py-1.5 last:border-0 dark:border-zinc-800"
                        >
                            <span className="text-text-muted">{key}</span>
                            <span className="break-all font-mono">{cellText(item)}</span>
                        </div>
                    ))}
                </div>
            ) : (
                <JsonBlock value={value} />
            )}
        </section>
    );
}

function SummaryCards({ entries }: { entries: [string, unknown][] }) {
    return (
        <div className="mb-6 grid grid-cols-2 gap-3 sm:grid-cols-3 lg:grid-cols-4">
            {entries.map(([key, value]) => (
                <div
                    key={key}
                    className="rounded-lg border border-zinc-200 bg-white px-3 py-2 dark:border-zinc-800 dark:bg-zinc-900"
                >
                    <p className="text-[11px] text-text-muted">{key}</p>
                    <p className="truncate text-sm font-medium">{cellText(value)}</p>
                </div>
            ))}
        </div>
    );
}

export default function Resource({ title, endpoint, editable = false, actions = [], data: initial }: ResourceProps) {
    const [data, setData] = useState<unknown>(initial ?? null);
    const [loading, setLoading] = useState(initial === undefined);
    const [error, setError] = useState<string | null>(null);
    const [message, setMessage] = useState<string | null>(null);
    const [rawView, setRawView] = useState(false);
    const [editing, setEditing] = useState(false);
    const [draft, setDraft] = useState('');
    const [busy, setBusy] = useState(false);

    async function load() {
        setLoading(true);
        setError(null);
        try {
            const response = await fetch(endpoint);
            if (!response.ok) {
                setError(`Request failed with status ${response.status}`);
                return;
            }
            const contentType = response.headers.get('content-type') || '';
            setData(contentType.includes('json') ? await response.json() : await response.text());
        } catch (err) {
            setError(err instanceof Error ? err.message : 'Request failed');
        } finally {
            setLoading(false);
        }
    }

    useEffect(() => {
        if (initial === undefined) void load();
        // eslint-disable-next-line react-hooks/exhaustive-deps
    }, [endpoint]);

    async function runAction(action: ResourceAction) {
        setBusy(true);
        setError(null);
        setMessage(null);
        try {
            const response = await fetch(action.url, { method: action.method });
            if (!response.ok) {
                setError(`${action.label} failed with status ${response.status}`);
                return;
            }
            setMessage(`${action.label}: done`);
            await load();
        } catch (err) {
            setError(err instanceof Error ? err.message : `${action.label} failed`);
        } finally {
            setBusy(false);
        }
    }

    async function save() {
        let parsed: unknown;
        try {
            parsed = JSON.parse(draft);
        } catch {
            setError('Draft is not valid JSON');
            return;
        }
        setBusy(true);
        setError(null);
        setMessage(null);
        try {
            const response = await fetch(endpoint, {
                method: 'POST',
                headers: { 'content-type': 'application/json' },
                body: JSON.stringify(parsed),
            });
            if (!response.ok) {
                setError(`Save failed with status ${response.status}`);
                return;
            }
            const payload = await response.json().catch(() => null);
            setData(payload ?? parsed);
            setEditing(false);
            setMessage('Saved');
        } catch (err) {
            setError(err instanceof Error ? err.message : 'Save failed');
        } finally {
            setBusy(false);
        }
    }

    const scalarEntries = isRecord(data) ? Object.entries(data).filter(([, value]) => isScalar(value)) : [];
    const sectionEntries = isRecord(data) ? Object.entries(data).filter(([, value]) => !isScalar(value)) : [];

    return (
        <AppLayout title={title}>
            <div className="mb-4 flex flex-wrap items-center gap-2">
                <code className="mr-auto text-xs text-text-muted">{endpoint}</code>
                {actions.map((action) => (
                    <button
                        key={action.url}
                        onClick={() => void runAction(action)}
                        disabled={busy}
                        className="rounded border border-zinc-300 px-3 py-1 text-xs hover:bg-zinc-100 disabled:opacity-50 dark:border-zinc-700 dark:hover:bg-zinc-800"
                    >
                        {action.label}
                    </button>
                ))}
                {editable && !editing && (
                    <button
                        onClick={() => {
                            setDraft(JSON.stringify(data, null, 2));
                            setEditing(true);
                            setMessage(null);
                        }}
                        className="rounded border border-zinc-300 px-3 py-1 text-xs hover:bg-zinc-100 dark:border-zinc-700 dark:hover:bg-zinc-800"
                    >
                        Edit JSON
                    </button>
                )}
                <button
                    onClick={() => setRawView((current) => !current)}
                    className="rounded border border-zinc-300 px-3 py-1 text-xs hover:bg-zinc-100 dark:border-zinc-700 dark:hover:bg-zinc-800"
                >
                    {rawView ? 'View' : 'Raw JSON'}
                </button>
                <button
                    onClick={() => void load()}
                    className="rounded border border-zinc-300 px-3 py-1 text-xs hover:bg-zinc-100 dark:border-zinc-700 dark:hover:bg-zinc-800"
                >
                    Refresh
                </button>
            </div>

            {message && <p className="mb-4 text-sm text-emerald-600">{message}</p>}
            {error && <p className="mb-4 text-sm text-red-600">{error}</p>}
            {loading && <p className="text-sm text-text-muted">Loading…</p>}

            {!loading && editing && (
                <div className="mb-6">
                    <textarea
                        value={draft}
                        onChange={(event) => setDraft(event.target.value)}
                        rows={20}
                        className="w-full rounded-lg border border-zinc-300 bg-white p-3 font-mono text-xs dark:border-zinc-700 dark:bg-zinc-900"
                    />
                    <div className="mt-2 flex gap-2">
                        <button
                            onClick={() => void save()}
                            disabled={busy}
                            className="rounded bg-zinc-900 px-3 py-1.5 text-xs font-medium text-white disabled:opacity-50 dark:bg-zinc-100 dark:text-zinc-900"
                        >
                            Save
                        </button>
                        <button
                            onClick={() => setEditing(false)}
                            className="rounded border border-zinc-300 px-3 py-1.5 text-xs dark:border-zinc-700"
                        >
                            Cancel
                        </button>
                    </div>
                </div>
            )}

            {!loading && !editing && (
                <>
                    {rawView ? (
                        <pre className="max-h-[70vh] overflow-auto rounded-lg border border-zinc-200 bg-white p-4 text-xs dark:border-zinc-800 dark:bg-zinc-900">
                            {typeof data === 'string' ? data : JSON.stringify(data, null, 2)}
                        </pre>
                    ) : isRecordArray(data) ? (
                        <DataTable rows={data as Row[]} />
                    ) : isRecord(data) ? (
                        <>
                            {scalarEntries.length > 0 && <SummaryCards entries={scalarEntries} />}
                            {sectionEntries.map(([name, value]) => (
                                <Section key={name} name={name} value={value} />
                            ))}
                            {scalarEntries.length === 0 && sectionEntries.length === 0 && <JsonBlock value={data} />}
                        </>
                    ) : (
                        <JsonBlock value={data} />
                    )}
                </>
            )}
        </AppLayout>
    );
}
