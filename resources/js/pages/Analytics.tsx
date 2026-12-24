import { useMemo, useState } from 'react';
import AppLayout from '../layouts/AppLayout';

interface Totals {
    requests: number;
    promptTokens: number;
    completionTokens: number;
    cost: number;
}

interface Summary {
    requests: number;
    tokens: number;
    cost: number;
    avgLatencyMs: number;
}

type Breakdown = Record<string, Summary>;

function SortableTable({ title, rows }: { title: string; rows: [string, Summary][] }) {
    const [sortKey, setSortKey] = useState<keyof Summary>('requests');
    const sorted = useMemo(
        () => [...rows].sort((a, b) => Number(b[1][sortKey]) - Number(a[1][sortKey])),
        [rows, sortKey],
    );
    const maxRequests = Math.max(1, ...rows.map(([, summary]) => summary.requests));

    if (rows.length === 0) {
        return (
            <div className="rounded-lg border border-zinc-200 bg-white p-6 text-sm text-text-muted dark:border-zinc-800 dark:bg-zinc-900">
                {title}: no data yet.
            </div>
        );
    }

    return (
        <div className="overflow-hidden rounded-lg border border-zinc-200 bg-white dark:border-zinc-800 dark:bg-zinc-900">
            <div className="flex items-center justify-between border-b border-zinc-200 px-4 py-2 dark:border-zinc-800">
                <h2 className="text-sm font-medium">{title}</h2>
                <select
                    value={sortKey}
                    onChange={(event) => setSortKey(event.target.value as keyof Summary)}
                    className="rounded border border-zinc-300 px-2 py-1 text-xs dark:border-zinc-700 dark:bg-zinc-800"
                >
                    <option value="requests">Sort: requests</option>
                    <option value="tokens">Sort: tokens</option>
                    <option value="cost">Sort: cost</option>
                    <option value="avgLatencyMs">Sort: avg latency</option>
                </select>
            </div>
            <table className="w-full text-left text-sm">
                <thead className="border-b border-zinc-200 bg-zinc-50 text-xs text-text-muted dark:border-zinc-800 dark:bg-zinc-800/50">
                    <tr>
                        <th className="px-4 py-2">Name</th>
                        <th className="px-4 py-2">Requests</th>
                        <th className="px-4 py-2">Share</th>
                        <th className="px-4 py-2">Tokens</th>
                        <th className="px-4 py-2">Cost</th>
                        <th className="px-4 py-2">Avg latency</th>
                    </tr>
                </thead>
                <tbody>
                    {sorted.map(([name, summary]) => (
                        <tr key={name} className="border-b border-zinc-100 last:border-0 dark:border-zinc-800">
                            <td className="px-4 py-2 font-medium">{name}</td>
                            <td className="px-4 py-2">{summary.requests}</td>
                            <td className="px-4 py-2">
                                <div className="h-1.5 w-32 overflow-hidden rounded bg-zinc-200 dark:bg-zinc-800">
                                    <div
                                        className="h-full rounded bg-zinc-900 dark:bg-zinc-100"
                                        style={{ width: `${Math.round((summary.requests / maxRequests) * 100)}%` }}
                                    />
                                </div>
                            </td>
                            <td className="px-4 py-2">{summary.tokens.toLocaleString()}</td>
                            <td className="px-4 py-2">${summary.cost.toFixed(4)}</td>
                            <td className="px-4 py-2">{summary.avgLatencyMs} ms</td>
                        </tr>
                    ))}
                </tbody>
            </table>
        </div>
    );
}

export default function Analytics({
    totals,
    byProvider,
    byModel,
}: {
    totals: Totals;
    byProvider: Breakdown;
    byModel: Breakdown;
}) {
    const providerRows = useMemo(() => Object.entries(byProvider), [byProvider]);
    const modelRows = useMemo(() => Object.entries(byModel), [byModel]);

    return (
        <AppLayout title="Analytics">
            <div className="mb-8 grid grid-cols-2 gap-4 md:grid-cols-4">
                {[
                    { label: 'Requests', value: totals.requests.toLocaleString() },
                    { label: 'Prompt tokens', value: totals.promptTokens.toLocaleString() },
                    { label: 'Completion tokens', value: totals.completionTokens.toLocaleString() },
                    { label: 'Total cost', value: `$${totals.cost.toFixed(4)}` },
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

            <div className="space-y-6">
                <SortableTable title="By provider" rows={providerRows} />
                <SortableTable title="By model" rows={modelRows} />
            </div>
        </AppLayout>
    );
}
