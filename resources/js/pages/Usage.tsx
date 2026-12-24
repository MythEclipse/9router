import AppLayout from '../layouts/AppLayout';

interface HistoryRow {
    id: number;
    timestamp: string;
    provider: string | null;
    model: string | null;
    promptTokens: number;
    completionTokens: number;
    cost: number;
    status: string | null;
    latencyMs: number | null;
}

export default function Usage({
    totals,
    history,
}: {
    totals: { requests: number; promptTokens: number; completionTokens: number; cost: number };
    history: HistoryRow[];
}) {
    return (
        <AppLayout title="Usage">
            <div className="mb-8 grid grid-cols-2 gap-4 md:grid-cols-4">
                {[
                    { label: 'Requests', value: totals.requests },
                    { label: 'Prompt tokens', value: totals.promptTokens },
                    { label: 'Completion tokens', value: totals.completionTokens },
                    { label: 'Cost', value: `$${totals.cost.toFixed(4)}` },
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
            <div className="overflow-hidden rounded-lg border border-zinc-200 bg-white dark:border-zinc-800 dark:bg-zinc-900">
                <table className="w-full text-left text-sm">
                    <thead className="border-b border-zinc-200 bg-zinc-50 dark:border-zinc-800 dark:bg-zinc-800/50">
                        <tr>
                            <th className="px-4 py-2">Time</th>
                            <th className="px-4 py-2">Provider</th>
                            <th className="px-4 py-2">Model</th>
                            <th className="px-4 py-2">Prompt</th>
                            <th className="px-4 py-2">Completion</th>
                            <th className="px-4 py-2">Latency</th>
                            <th className="px-4 py-2">Status</th>
                        </tr>
                    </thead>
                    <tbody>
                        {history.map((row) => (
                            <tr key={row.id} className="border-b border-zinc-100 last:border-0 dark:border-zinc-800">
                                <td className="px-4 py-2 text-text-muted">{row.timestamp}</td>
                                <td className="px-4 py-2">{row.provider ?? '—'}</td>
                                <td className="px-4 py-2">{row.model ?? '—'}</td>
                                <td className="px-4 py-2">{row.promptTokens}</td>
                                <td className="px-4 py-2">{row.completionTokens}</td>
                                <td className="px-4 py-2">{row.latencyMs ? `${row.latencyMs} ms` : '—'}</td>
                                <td className="px-4 py-2">{row.status ?? '—'}</td>
                            </tr>
                        ))}
                        {history.length === 0 && (
                            <tr>
                                <td colSpan={7} className="px-4 py-6 text-center text-text-muted">
                                    No usage recorded yet.
                                </td>
                            </tr>
                        )}
                    </tbody>
                </table>
            </div>
        </AppLayout>
    );
}
