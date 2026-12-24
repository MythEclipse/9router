import AppLayout from '../layouts/AppLayout';

interface Totals {
    requests: number;
    promptTokens: number;
    completionTokens: number;
    cost: number;
}

interface HistoryRow {
    id: number;
    timestamp: string;
    provider: string | null;
    model: string | null;
    promptTokens: number;
    completionTokens: number;
    status: string | null;
}

export default function Dashboard({
    totals,
    history,
    keyCount,
    comboCount,
    providerCount,
    connectionCount,
}: {
    totals: Totals;
    history: HistoryRow[];
    keyCount: number;
    comboCount: number;
    providerCount: number;
    connectionCount: number;
}) {
    const cards = [
        { label: 'Requests', value: totals.requests },
        { label: 'Prompt tokens', value: totals.promptTokens },
        { label: 'Completion tokens', value: totals.completionTokens },
        { label: 'API keys', value: keyCount },
        { label: 'Combos', value: comboCount },
        { label: 'Providers', value: providerCount },
        { label: 'Connections', value: connectionCount },
    ];

    return (
        <AppLayout title="Dashboard">
            <div className="mb-8 grid grid-cols-2 gap-4 md:grid-cols-4">
                {cards.map((card) => (
                    <div
                        key={card.label}
                        className="rounded-lg border border-zinc-200 bg-white p-4 dark:border-zinc-800 dark:bg-zinc-900"
                    >
                        <div className="text-xs text-text-muted">{card.label}</div>
                        <div className="mt-1 text-2xl font-semibold">{card.value}</div>
                    </div>
                ))}
            </div>
            <h2 className="mb-3 text-lg font-medium">Recent requests</h2>
            <div className="overflow-hidden rounded-lg border border-zinc-200 bg-white dark:border-zinc-800 dark:bg-zinc-900">
                <table className="w-full text-left text-sm">
                    <thead className="border-b border-zinc-200 bg-zinc-50 dark:border-zinc-800 dark:bg-zinc-800/50">
                        <tr>
                            <th className="px-4 py-2">Time</th>
                            <th className="px-4 py-2">Provider</th>
                            <th className="px-4 py-2">Model</th>
                            <th className="px-4 py-2">Tokens</th>
                            <th className="px-4 py-2">Status</th>
                        </tr>
                    </thead>
                    <tbody>
                        {history.map((row) => (
                            <tr key={row.id} className="border-b border-zinc-100 last:border-0 dark:border-zinc-800">
                                <td className="px-4 py-2 text-text-muted">{row.timestamp}</td>
                                <td className="px-4 py-2">{row.provider ?? '—'}</td>
                                <td className="px-4 py-2">{row.model ?? '—'}</td>
                                <td className="px-4 py-2">{row.promptTokens + row.completionTokens}</td>
                                <td className="px-4 py-2">{row.status ?? '—'}</td>
                            </tr>
                        ))}
                        {history.length === 0 && (
                            <tr>
                                <td colSpan={5} className="px-4 py-6 text-center text-text-muted">
                                    No requests yet.
                                </td>
                            </tr>
                        )}
                    </tbody>
                </table>
            </div>
        </AppLayout>
    );
}
