import { useMemo, useState } from 'react';
import AppLayout from '../layouts/AppLayout';

interface Latency {
    count: number;
    avgMs: number;
    p95Ms: number;
    maxMs: number;
}

interface ModelRow {
    model: string;
    requests: number;
    tokens: number;
    cost: number;
    avgLatencyMs: number;
}

interface ErrorLog {
    id: number;
    timestamp: string;
    provider: string | null;
    model: string | null;
    endpoint: string | null;
    statusCode: number | null;
    errorMessage: string;
    errorType: string | null;
    stack: string | null;
    payload: string | null;
}

export default function Diagnostics({
    latency,
    models,
    logs,
}: {
    latency: Latency;
    models: ModelRow[];
    logs: ErrorLog[];
}) {
    const [query, setQuery] = useState('');
    const [selected, setSelected] = useState<ErrorLog | null>(null);

    const sortedModels = useMemo(() => [...models].sort((a, b) => a.avgLatencyMs - b.avgLatencyMs), [models]);

    const filteredLogs = useMemo(() => {
        const needle = query.trim().toLowerCase();
        if (!needle) return logs;
        return logs.filter((log) =>
            [log.errorMessage, log.errorType, log.provider, log.model, log.endpoint, log.statusCode]
                .filter((value) => value !== null && value !== undefined)
                .some((value) => String(value).toLowerCase().includes(needle)),
        );
    }, [logs, query]);

    return (
        <AppLayout title="Diagnostics">
            <div className="mb-8 grid grid-cols-2 gap-4 md:grid-cols-4">
                {[
                    { label: 'Samples', value: latency.count.toLocaleString() },
                    { label: 'Average latency', value: `${latency.avgMs} ms` },
                    { label: 'p95 latency', value: `${latency.p95Ms} ms` },
                    { label: 'Max latency', value: `${latency.maxMs} ms` },
                ].map((card) => (
                    <div
                        key={card.label}
                        className="rounded-lg border border-zinc-200 bg-white p-4 dark:border-zinc-800 dark:bg-zinc-900"
                    >
                        <div className="text-xs text-text-muted">{card.label}</div>
                        <div className="mt-1 text-2xl font-semibold">{card.value}</div>
                    </div>
                ))}
            </div>

            <h2 className="mb-2 text-sm font-medium">Model latency (fastest first)</h2>
            <div className="mb-8 overflow-hidden rounded-lg border border-zinc-200 bg-white dark:border-zinc-800 dark:bg-zinc-900">
                {sortedModels.length === 0 ? (
                    <p className="p-6 text-center text-sm text-text-muted">No model usage recorded yet.</p>
                ) : (
                    <table className="w-full text-left text-sm">
                        <thead className="border-b border-zinc-200 bg-zinc-50 dark:border-zinc-800 dark:bg-zinc-800/50">
                            <tr>
                                <th className="px-4 py-2">Model</th>
                                <th className="px-4 py-2">Requests</th>
                                <th className="px-4 py-2">Avg latency</th>
                                <th className="px-4 py-2">Tokens</th>
                                <th className="px-4 py-2">Cost</th>
                            </tr>
                        </thead>
                        <tbody>
                            {sortedModels.map((row) => (
                                <tr
                                    key={row.model}
                                    className="border-b border-zinc-100 last:border-0 dark:border-zinc-800"
                                >
                                    <td className="px-4 py-2 font-medium">{row.model}</td>
                                    <td className="px-4 py-2">{row.requests}</td>
                                    <td className="px-4 py-2">{row.avgLatencyMs} ms</td>
                                    <td className="px-4 py-2">{row.tokens.toLocaleString()}</td>
                                    <td className="px-4 py-2">${row.cost.toFixed(4)}</td>
                                </tr>
                            ))}
                        </tbody>
                    </table>
                )}
            </div>

            <div className="mb-2 flex flex-wrap items-center gap-2">
                <h2 className="text-sm font-medium">Error logs</h2>
                <input
                    value={query}
                    onChange={(event) => setQuery(event.target.value)}
                    placeholder="Filter error logs…"
                    className="ml-auto w-72 rounded border border-zinc-300 px-3 py-1 text-sm dark:border-zinc-700 dark:bg-zinc-800"
                />
                <span className="text-xs text-text-muted">
                    {filteredLogs.length} of {logs.length}
                </span>
            </div>
            <div className="overflow-hidden rounded-lg border border-zinc-200 bg-white dark:border-zinc-800 dark:bg-zinc-900">
                {filteredLogs.length === 0 ? (
                    <p className="p-6 text-center text-sm text-text-muted">No error logs.</p>
                ) : (
                    <table className="w-full text-left text-sm">
                        <thead className="border-b border-zinc-200 bg-zinc-50 dark:border-zinc-800 dark:bg-zinc-800/50">
                            <tr>
                                <th className="px-4 py-2">Time</th>
                                <th className="px-4 py-2">Status</th>
                                <th className="px-4 py-2">Type</th>
                                <th className="px-4 py-2">Provider</th>
                                <th className="px-4 py-2">Model</th>
                                <th className="px-4 py-2">Message</th>
                            </tr>
                        </thead>
                        <tbody>
                            {filteredLogs.map((log) => (
                                <tr
                                    key={log.id}
                                    onClick={() => setSelected(selected?.id === log.id ? null : log)}
                                    className="cursor-pointer border-b border-zinc-100 last:border-0 hover:bg-zinc-50 dark:border-zinc-800 dark:hover:bg-zinc-800/50"
                                >
                                    <td className="px-4 py-2 text-text-muted">{log.timestamp}</td>
                                    <td className="px-4 py-2 text-red-600">{log.statusCode ?? '—'}</td>
                                    <td className="px-4 py-2">{log.errorType ?? '—'}</td>
                                    <td className="px-4 py-2">{log.provider ?? '—'}</td>
                                    <td className="px-4 py-2">{log.model ?? '—'}</td>
                                    <td className="max-w-md truncate px-4 py-2">{log.errorMessage}</td>
                                </tr>
                            ))}
                        </tbody>
                    </table>
                )}
            </div>

            {selected && (
                <div className="mt-4 rounded-lg border border-zinc-200 bg-white p-4 text-xs dark:border-zinc-800 dark:bg-zinc-900">
                    <div className="mb-2 flex items-center justify-between">
                        <span className="font-medium">Error log #{selected.id}</span>
                        <button onClick={() => setSelected(null)} className="text-text-muted hover:underline">
                            Close
                        </button>
                    </div>
                    <p className="mb-2">{selected.errorMessage}</p>
                    {selected.stack && (
                        <pre className="mb-2 overflow-x-auto rounded bg-zinc-100 p-3 dark:bg-zinc-800">
                            {selected.stack}
                        </pre>
                    )}
                    {selected.payload && (
                        <pre className="overflow-x-auto rounded bg-zinc-100 p-3 dark:bg-zinc-800">
                            {selected.payload}
                        </pre>
                    )}
                </div>
            )}
        </AppLayout>
    );
}
