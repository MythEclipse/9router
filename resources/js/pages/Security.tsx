import { useMemo, useState } from 'react';
import AppLayout from '../layouts/AppLayout';

interface SecurityEvent {
    id: number;
    at: string;
    type: string;
    severity: string;
    ip: string;
    actor: string | null;
    method: string | null;
    path: string | null;
    status: number;
    detail: string | null;
    userAgent: string | null;
}

function severityTone(severity: string): string {
    switch (severity.toLowerCase()) {
        case 'critical':
        case 'high':
            return 'bg-red-50 text-red-700 border-red-200 dark:bg-red-950 dark:text-red-300 dark:border-red-900';
        case 'medium':
        case 'warning':
            return 'bg-amber-50 text-amber-700 border-amber-200 dark:bg-amber-950 dark:text-amber-300 dark:border-amber-900';
        default:
            return 'bg-zinc-100 text-zinc-700 border-zinc-200 dark:bg-zinc-800 dark:text-zinc-300 dark:border-zinc-700';
    }
}

export default function Security({ events }: { events: SecurityEvent[] }) {
    const [query, setQuery] = useState('');
    const [severity, setSeverity] = useState('all');
    const [selected, setSelected] = useState<SecurityEvent | null>(null);

    const severities = useMemo(() => Array.from(new Set(events.map((event) => event.severity))).sort(), [events]);

    const counts = useMemo(() => {
        const map = new Map<string, number>();
        for (const event of events) {
            map.set(event.severity, (map.get(event.severity) ?? 0) + 1);
        }
        return Array.from(map.entries()).sort((a, b) => b[1] - a[1]);
    }, [events]);

    const filtered = useMemo(() => {
        const needle = query.trim().toLowerCase();
        return events.filter((event) => {
            if (severity !== 'all' && event.severity !== severity) return false;
            if (!needle) return true;
            return [event.type, event.ip, event.actor, event.path, event.method, event.detail]
                .filter(Boolean)
                .some((value) => String(value).toLowerCase().includes(needle));
        });
    }, [events, query, severity]);

    return (
        <AppLayout title="Security">
            <div className="mb-4 flex flex-wrap gap-2">
                {counts.map(([level, count]) => (
                    <span key={level} className={`rounded-full border px-3 py-1 text-xs ${severityTone(level)}`}>
                        {level}: {count}
                    </span>
                ))}
            </div>

            <div className="mb-4 flex flex-wrap items-center gap-2">
                <input
                    value={query}
                    onChange={(event) => setQuery(event.target.value)}
                    placeholder="Filter by type, IP, actor, path, detail…"
                    className="flex-1 rounded border border-zinc-300 px-3 py-1.5 text-sm dark:border-zinc-700 dark:bg-zinc-800"
                />
                <select
                    value={severity}
                    onChange={(event) => setSeverity(event.target.value)}
                    className="rounded border border-zinc-300 px-3 py-1.5 text-sm dark:border-zinc-700 dark:bg-zinc-800"
                >
                    <option value="all">All severities</option>
                    {severities.map((level) => (
                        <option key={level} value={level}>
                            {level}
                        </option>
                    ))}
                </select>
                <span className="text-xs text-text-muted">
                    {filtered.length} of {events.length}
                </span>
            </div>

            <div className="overflow-hidden rounded-lg border border-zinc-200 bg-white dark:border-zinc-800 dark:bg-zinc-900">
                <table className="w-full text-left text-sm">
                    <thead className="border-b border-zinc-200 bg-zinc-50 dark:border-zinc-800 dark:bg-zinc-800/50">
                        <tr>
                            <th className="px-4 py-2">Time</th>
                            <th className="px-4 py-2">Severity</th>
                            <th className="px-4 py-2">Type</th>
                            <th className="px-4 py-2">Actor</th>
                            <th className="px-4 py-2">IP</th>
                            <th className="px-4 py-2">Request</th>
                            <th className="px-4 py-2">Status</th>
                        </tr>
                    </thead>
                    <tbody>
                        {filtered.map((event) => (
                            <tr
                                key={event.id}
                                onClick={() => setSelected(selected?.id === event.id ? null : event)}
                                className="cursor-pointer border-b border-zinc-100 last:border-0 hover:bg-zinc-50 dark:border-zinc-800 dark:hover:bg-zinc-800/50"
                            >
                                <td className="px-4 py-2 text-text-muted">{event.at}</td>
                                <td className="px-4 py-2">
                                    <span
                                        className={`rounded-full border px-2 py-0.5 text-xs ${severityTone(event.severity)}`}
                                    >
                                        {event.severity}
                                    </span>
                                </td>
                                <td className="px-4 py-2 font-medium">{event.type}</td>
                                <td className="px-4 py-2">{event.actor ?? '—'}</td>
                                <td className="px-4 py-2 font-mono text-xs">{event.ip}</td>
                                <td className="px-4 py-2 text-text-muted">
                                    {event.method ? `${event.method} ` : ''}
                                    {event.path ?? '—'}
                                </td>
                                <td className="px-4 py-2">{event.status || '—'}</td>
                            </tr>
                        ))}
                    </tbody>
                </table>
                {filtered.length === 0 && (
                    <p className="p-6 text-center text-sm text-text-muted">No matching security events.</p>
                )}
            </div>

            {selected && (
                <div className="mt-4 rounded-lg border border-zinc-200 bg-white p-4 text-xs dark:border-zinc-800 dark:bg-zinc-900">
                    <div className="mb-2 flex items-center justify-between">
                        <span className="font-medium">Event #{selected.id}</span>
                        <button onClick={() => setSelected(null)} className="text-text-muted hover:underline">
                            Close
                        </button>
                    </div>
                    <dl className="grid grid-cols-2 gap-2 md:grid-cols-4">
                        {[
                            ['Type', selected.type],
                            ['Severity', selected.severity],
                            ['Actor', selected.actor],
                            ['IP', selected.ip],
                            ['Method', selected.method],
                            ['Path', selected.path],
                            ['Status', selected.status],
                            ['User agent', selected.userAgent],
                        ].map(([label, value]) => (
                            <div key={String(label)}>
                                <dt className="text-text-muted">{label}</dt>
                                <dd className="break-all">
                                    {value === null || value === undefined || value === '' ? '—' : String(value)}
                                </dd>
                            </div>
                        ))}
                    </dl>
                    {selected.detail && (
                        <pre className="mt-3 overflow-x-auto rounded bg-zinc-100 p-3 dark:bg-zinc-800">
                            {selected.detail}
                        </pre>
                    )}
                </div>
            )}
        </AppLayout>
    );
}
