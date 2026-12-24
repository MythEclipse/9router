import Icon from '../components/Icon';
import { Badge, Card, StatCard } from '../components/ui';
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

function statusTone(status: string | null): 'success' | 'danger' | 'warning' | 'default' {
    if (!status) return 'default';
    if (status === '200' || status === 'ok' || status === 'success') return 'success';
    if (status.startsWith('4') || status.startsWith('5') || status === 'error') return 'danger';
    return 'warning';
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
    return (
        <AppLayout title="Dashboard">
            <div className="mb-8 grid grid-cols-2 gap-4 md:grid-cols-4">
                <StatCard label="Requests" value={totals.requests} icon="api" />
                <StatCard label="Prompt tokens" value={totals.promptTokens} icon="input" />
                <StatCard label="Completion tokens" value={totals.completionTokens} icon="output" />
                <StatCard label="Est. cost" value={`$${totals.cost.toFixed(4)}`} icon="payments" />
                <StatCard label="API keys" value={keyCount} icon="key" />
                <StatCard label="Combos" value={comboCount} icon="layers" />
                <StatCard label="Providers" value={providerCount} icon="dns" />
                <StatCard label="Connections" value={connectionCount} icon="link" />
            </div>

            <div className="mb-3 flex items-center gap-2">
                <Icon name="history" className="text-primary" />
                <h2 className="text-base font-semibold text-text-main">Recent requests</h2>
            </div>

            <Card className="overflow-x-auto">
                <table className="w-full text-left text-sm">
                    <thead className="border-b border-border bg-bg-alt text-xs font-medium uppercase tracking-wider text-text-muted">
                        <tr>
                            <th className="px-4 py-3">Time</th>
                            <th className="px-4 py-3">Provider</th>
                            <th className="px-4 py-3">Model</th>
                            <th className="px-4 py-3">Tokens</th>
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
                                    {(row.promptTokens + row.completionTokens).toLocaleString()}
                                </td>
                                <td className="px-4 py-2.5">
                                    <Badge tone={statusTone(row.status)}>{row.status ?? '—'}</Badge>
                                </td>
                            </tr>
                        ))}
                        {history.length === 0 && (
                            <tr>
                                <td colSpan={5} className="px-4 py-8 text-center text-text-muted">
                                    No requests yet.
                                </td>
                            </tr>
                        )}
                    </tbody>
                </table>
            </Card>
        </AppLayout>
    );
}
