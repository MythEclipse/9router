import { useMemo, useState } from 'react';
import AppLayout from '../layouts/AppLayout';

interface ErrorRow {
    id: number;
    timestamp: string;
    provider: string | null;
    model: string | null;
    connectionId: string | null;
    apiKey: string | null;
    endpoint: string | null;
    status: string | null;
    requestId: string | null;
    latencyMs: number | null;
    cost: number;
}

export default function Errors({ errors }: { errors: ErrorRow[] }) {
    const [query, setQuery] = useState('');
    const [selected, setSelected] = useState<ErrorRow | null>(null);

    const counts = useMemo(() => {
        const map = new Map<string, number>();
        for (const row of errors) {
            const key = row.status ?? 'unknown';
            map.set(key, (map.get(key) ?? 0) + 1);
        }
        return Array.from(map.entries()).sort((a, b) => b[1] - a[1]);
    }, [errors]);

    const filtered = useMemo(() => {
        const needle = query.trim().toLowerCase();
        if (!needle) return errors;
        return errors.filter((row) =>
            [row.status, row.provider, row.model, row.endpoint, row.requestId, row.apiKey]
                .filter(Boolean)
                .some((value) => String(value).toLowerCase().includes(needle)),
        );
    }, [errors, query]);

    return (
        <AppLayout title="Errors">
            {errors.length === 0 ? (
                <div className="rounded-lg border border-zinc-200 bg-white p-8 text-center text-sm text-text-muted dark:border-zinc-800 dark:bg-zinc-900">
                    No failed requests recorded.
                </div>
            ) : (
                <>
                    <div className="mb-4 flex flex-wrap gap-2">
                        {counts.map(([status, count]) => (
                            <span
                                key={status}
                                className="rounded-full border border-red-200 bg-red-50 px-3 py-1 text-xs text-red-700 dark:border-red-900 dark:bg-red-950 dark:text-red-300"
                            >
                                {status}: {count}
                            </span>
                        ))}
                    </div>
                    <div className="mb-4 flex items-center gap-2">
                        <input
                            value={query}
                            onChange={(event) => setQuery(event.target.value)}
                            placeholder="Filter by status, provider, model, request id…"
                            className="flex-1 rounded border border-zinc-300 px-3 py-1.5 text-sm dark:border-zinc-700 dark:bg-zinc-800"
                        />
                        <span className="text-xs text-text-muted">
                            {filtered.length} of {errors.length}
                        </span>
                    </div>

                    <div className="overflow-hidden rounded-lg border border-zinc-200 bg-white dark:border-zinc-800 dark:bg-zinc-900">
                        <table className="w-full text-left text-sm">
                            <thead className="border-b border-zinc-200 bg-zinc-50 dark:border-zinc-800 dark:bg-zinc-800/50">
                                <tr>
                                    <th className="px-4 py-2">Time</th>
                                    <th className="px-4 py-2">Status</th>
                                    <th className="px-4 py-2">Provider</th>
                                    <th className="px-4 py-2">Model</th>
                                    <th className="px-4 py-2">Endpoint</th>
                                    <th className="px-4 py-2">Request ID</th>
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
                                        <td className="px-4 py-2 font-medium text-red-600">
                                            {row.status ?? 'unknown'}
                                        </td>
                                        <td className="px-4 py-2">{row.provider ?? '—'}</td>
                                        <td className="px-4 py-2">{row.model ?? '—'}</td>
                                        <td className="px-4 py-2 text-text-muted">{row.endpoint ?? '—'}</td>
                                        <td className="px-4 py-2 font-mono text-xs text-text-muted">
                                            {row.requestId ?? '—'}
                                        </td>
                                    </tr>
                                ))}
                            </tbody>
                        </table>
                    </div>

                    {selected && (
                        <div className="mt-4 rounded-lg border border-red-200 bg-red-50 p-4 text-xs dark:border-red-900 dark:bg-red-950/40">
                            <div className="mb-2 flex items-center justify-between">
                                <span className="font-medium">Request #{selected.id}</span>
                                <button onClick={() => setSelected(null)} className="text-text-muted hover:underline">
                                    Close
                                </button>
                            </div>
                            <dl className="grid grid-cols-2 gap-2 md:grid-cols-4">
                                {[
                                    ['Status', selected.status],
                                    ['Request ID', selected.requestId],
                                    ['API Key', selected.apiKey],
                                    ['Connection', selected.connectionId],
                                    ['Latency', selected.latencyMs !== null ? `${selected.latencyMs} ms` : null],
                                    ['Cost', `$${selected.cost.toFixed(5)}`],
                                ].map(([label, value]) => (
                                    <div key={String(label)}>
                                        <dt className="text-text-muted">{label}</dt>
                                        <dd className="break-all">
                                            {value === null || value === undefined || value === ''
                                                ? '—'
                                                : String(value)}
                                        </dd>
                                    </div>
                                ))}
                            </dl>
                        </div>
                    )}
                </>
            )}
        </AppLayout>
    );
}
