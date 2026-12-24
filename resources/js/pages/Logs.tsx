import { useMemo, useState } from 'react';
import AppLayout from '../layouts/AppLayout';

interface LogRow {
    id: number;
    timestamp: string;
    provider: string | null;
    model: string | null;
    connectionId: string | null;
    apiKey: string | null;
    endpoint: string | null;
    promptTokens: number;
    completionTokens: number;
    cost: number;
    status: string | null;
    requestId: string | null;
    latencyMs: number | null;
    ttftMs: number | null;
    cached: boolean;
}

function statusTone(status: string | null): string {
    if (!status) return 'text-text-muted';
    const value = status.toLowerCase();
    if (value.includes('error') || value.includes('fail') || value.startsWith('4') || value.startsWith('5')) {
        return 'text-red-600';
    }
    return 'text-emerald-600';
}

export default function Logs({ logs }: { logs: LogRow[] }) {
    const [query, setQuery] = useState('');
    const [statusFilter, setStatusFilter] = useState('all');
    const [providerFilter, setProviderFilter] = useState('all');
    const [selected, setSelected] = useState<LogRow | null>(null);

    const providers = useMemo(
        () =>
            Array.from(
                new Set(logs.map((row) => row.provider).filter((value): value is string => Boolean(value))),
            ).sort(),
        [logs],
    );

    const filtered = useMemo(() => {
        const needle = query.trim().toLowerCase();
        return logs.filter((row) => {
            if (statusFilter === 'errors' && !(row.status ?? '').toLowerCase().includes('error')) return false;
            if (statusFilter === 'success' && (row.status ?? '').toLowerCase().includes('error')) return false;
            if (providerFilter !== 'all' && row.provider !== providerFilter) return false;
            if (!needle) return true;
            return [row.model, row.provider, row.endpoint, row.requestId, row.apiKey]
                .filter(Boolean)
                .some((value) => String(value).toLowerCase().includes(needle));
        });
    }, [logs, query, statusFilter, providerFilter]);

    return (
        <AppLayout title="Logs">
            <div className="mb-4 flex flex-wrap items-center gap-2">
                <input
                    value={query}
                    onChange={(event) => setQuery(event.target.value)}
                    placeholder="Filter by model, endpoint, request id…"
                    className="flex-1 rounded border border-zinc-300 px-3 py-1.5 text-sm dark:border-zinc-700 dark:bg-zinc-800"
                />
                <select
                    value={statusFilter}
                    onChange={(event) => setStatusFilter(event.target.value)}
                    className="rounded border border-zinc-300 px-3 py-1.5 text-sm dark:border-zinc-700 dark:bg-zinc-800"
                >
                    <option value="all">All statuses</option>
                    <option value="success">Success</option>
                    <option value="errors">Errors</option>
                </select>
                <select
                    value={providerFilter}
                    onChange={(event) => setProviderFilter(event.target.value)}
                    className="rounded border border-zinc-300 px-3 py-1.5 text-sm dark:border-zinc-700 dark:bg-zinc-800"
                >
                    <option value="all">All providers</option>
                    {providers.map((provider) => (
                        <option key={provider} value={provider}>
                            {provider}
                        </option>
                    ))}
                </select>
                <span className="text-xs text-text-muted">
                    {filtered.length} of {logs.length}
                </span>
            </div>

            <div className="overflow-hidden rounded-lg border border-zinc-200 bg-white dark:border-zinc-800 dark:bg-zinc-900">
                <table className="w-full text-left text-sm">
                    <thead className="border-b border-zinc-200 bg-zinc-50 dark:border-zinc-800 dark:bg-zinc-800/50">
                        <tr>
                            <th className="px-4 py-2">Time</th>
                            <th className="px-4 py-2">Provider</th>
                            <th className="px-4 py-2">Model</th>
                            <th className="px-4 py-2">Endpoint</th>
                            <th className="px-4 py-2">Tokens</th>
                            <th className="px-4 py-2">Cost</th>
                            <th className="px-4 py-2">Latency</th>
                            <th className="px-4 py-2">Status</th>
                        </tr>
                    </thead>
                    <tbody>
                        {filtered.map((row) => (
                            <tr
                                key={row.id}
                                onClick={() => setSelected(selected?.id === row.id ? null : row)}
                                className="cursor-pointer border-b border-zinc-100 last:border-0 hover:bg-zinc-50 dark:border-zinc-800 dark:hover:bg-zinc-800/50"
                            >
                                <td className="px-4 py-2 text-text-muted">{row.timestamp}</td>
                                <td className="px-4 py-2">{row.provider ?? '—'}</td>
                                <td className="px-4 py-2">{row.model ?? '—'}</td>
                                <td className="px-4 py-2 text-text-muted">{row.endpoint ?? '—'}</td>
                                <td className="px-4 py-2">
                                    {row.promptTokens} / {row.completionTokens}
                                </td>
                                <td className="px-4 py-2">${row.cost.toFixed(5)}</td>
                                <td className="px-4 py-2">{row.latencyMs !== null ? `${row.latencyMs} ms` : '—'}</td>
                                <td className={`px-4 py-2 ${statusTone(row.status)}`}>{row.status ?? '—'}</td>
                            </tr>
                        ))}
                    </tbody>
                </table>
                {filtered.length === 0 && (
                    <p className="p-6 text-center text-sm text-text-muted">No matching log entries.</p>
                )}
            </div>

            {selected && (
                <div className="mt-4 rounded-lg border border-zinc-200 bg-white p-4 text-xs dark:border-zinc-800 dark:bg-zinc-900">
                    <div className="mb-2 flex items-center justify-between">
                        <span className="font-medium">Request #{selected.id}</span>
                        <button onClick={() => setSelected(null)} className="text-text-muted hover:underline">
                            Close
                        </button>
                    </div>
                    <dl className="grid grid-cols-2 gap-2 md:grid-cols-4">
                        {[
                            ['Request ID', selected.requestId],
                            ['API Key', selected.apiKey],
                            ['Connection', selected.connectionId],
                            ['Endpoint', selected.endpoint],
                            ['TTFT', selected.ttftMs !== null ? `${selected.ttftMs} ms` : null],
                            ['Cached', selected.cached ? 'yes' : 'no'],
                            ['Prompt tokens', selected.promptTokens],
                            ['Completion tokens', selected.completionTokens],
                        ].map(([label, value]) => (
                            <div key={String(label)}>
                                <dt className="text-text-muted">{label}</dt>
                                <dd className="break-all">
                                    {value === null || value === undefined || value === '' ? '—' : String(value)}
                                </dd>
                            </div>
                        ))}
                    </dl>
                </div>
            )}
        </AppLayout>
    );
}
