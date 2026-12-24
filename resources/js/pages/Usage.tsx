import { Badge, Card, StatCard } from '../components/ui';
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

function statusTone(status: string | null): 'success' | 'danger' | 'warning' | 'default' {
    if (!status) return 'default';
    if (status === '200' || status === 'ok' || status === 'success') return 'success';
    if (status.startsWith('4') || status.startsWith('5') || status === 'error') return 'danger';
    return 'warning';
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
                <StatCard label="Requests" value={totals.requests} icon="api" />
                <StatCard label="Prompt tokens" value={totals.promptTokens} icon="input" />
                <StatCard label="Completion tokens" value={totals.completionTokens} icon="output" />
                <StatCard label="Cost" value={`$${totals.cost.toFixed(4)}`} icon="payments" />
            </div>
            <Card className="overflow-x-auto">
                <table className="w-full text-left text-sm">
                    <thead className="border-b border-border bg-bg-alt text-xs font-medium uppercase tracking-wider text-text-muted">
                        <tr>
                            <th className="px-4 py-3">Time</th>
                            <th className="px-4 py-3">Provider</th>
                            <th className="px-4 py-3">Model</th>
                            <th className="px-4 py-3">Prompt</th>
                            <th className="px-4 py-3">Completion</th>
                            <th className="px-4 py-3">Latency</th>
                            <th className="px-4 py-3">Status</th>
                        </tr>
                    </thead>
                    <tbody className="divide-y divide-border-subtle">
                        {history.map((row) => (
                            <tr key={row.id} className="transition-colors hover:bg-surface-2/60">
                                <td className="whitespace-nowrap px-4 py-2.5 font-mono text-xs text-text-muted">
                                    {row.timestamp}
                                </td>
                                <td className="px-4 py-2.5 font-medium text-text-main">{row.provider ?? '—'}</td>
                                <td className="px-4 py-2.5 font-mono text-xs text-text-muted">{row.model ?? '—'}</td>
                                <td className="px-4 py-2.5 tabular-nums text-text-main">
                                    {row.promptTokens.toLocaleString()}
                                </td>
                                <td className="px-4 py-2.5 tabular-nums text-text-main">
                                    {row.completionTokens.toLocaleString()}
                                </td>
                                <td className="px-4 py-2.5 tabular-nums text-text-muted">
                                    {row.latencyMs ? `${row.latencyMs} ms` : '—'}
                                </td>
                                <td className="px-4 py-2.5">
                                    <Badge tone={statusTone(row.status)}>{row.status ?? '—'}</Badge>
                                </td>
                            </tr>
                        ))}
                        {history.length === 0 && (
                            <tr>
                                <td colSpan={7} className="px-4 py-8 text-center text-text-muted">
                                    No usage recorded yet.
                                </td>
                            </tr>
                        )}
                    </tbody>
                </table>
            </Card>
        </AppLayout>
    );
}
