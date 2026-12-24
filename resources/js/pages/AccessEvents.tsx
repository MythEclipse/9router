import { useMemo, useState } from 'react';
import AppLayout from '../layouts/AppLayout';

interface AccessEvent {
    id: number;
    at: string;
    method: string | null;
    path: string | null;
    status: number;
    ms: number;
    ip: string | null;
    role: string | null;
}

export default function AccessEvents({ events }: { events: AccessEvent[] }) {
    const [query, setQuery] = useState('');
    const [role, setRole] = useState('all');
    const [onlyErrors, setOnlyErrors] = useState(false);

    const roles = useMemo(
        () =>
            Array.from(
                new Set(events.map((event) => event.role).filter((value): value is string => Boolean(value))),
            ).sort(),
        [events],
    );

    const filtered = useMemo(() => {
        const needle = query.trim().toLowerCase();
        return events.filter((event) => {
            if (role !== 'all' && event.role !== role) return false;
            if (onlyErrors && event.status < 400) return false;
            if (!needle) return true;
            return [event.method, event.path, event.ip, event.role]
                .filter(Boolean)
                .some((value) => String(value).toLowerCase().includes(needle));
        });
    }, [events, query, role, onlyErrors]);

    return (
        <AppLayout title="Access Events">
            <div className="mb-4 flex flex-wrap items-center gap-2">
                <input
                    value={query}
                    onChange={(event) => setQuery(event.target.value)}
                    placeholder="Filter by method, path, IP…"
                    className="flex-1 rounded border border-zinc-300 px-3 py-1.5 text-sm dark:border-zinc-700 dark:bg-zinc-800"
                />
                <select
                    value={role}
                    onChange={(event) => setRole(event.target.value)}
                    className="rounded border border-zinc-300 px-3 py-1.5 text-sm dark:border-zinc-700 dark:bg-zinc-800"
                >
                    <option value="all">All roles</option>
                    {roles.map((value) => (
                        <option key={value} value={value}>
                            {value}
                        </option>
                    ))}
                </select>
                <label className="flex items-center gap-1.5 text-sm">
                    <input
                        type="checkbox"
                        checked={onlyErrors}
                        onChange={(event) => setOnlyErrors(event.target.checked)}
                    />
                    Errors only
                </label>
                <span className="text-xs text-text-muted">
                    {filtered.length} of {events.length}
                </span>
            </div>

            <div className="overflow-hidden rounded-lg border border-zinc-200 bg-white dark:border-zinc-800 dark:bg-zinc-900">
                <table className="w-full text-left text-sm">
                    <thead className="border-b border-zinc-200 bg-zinc-50 dark:border-zinc-800 dark:bg-zinc-800/50">
                        <tr>
                            <th className="px-4 py-2">Time</th>
                            <th className="px-4 py-2">Method</th>
                            <th className="px-4 py-2">Path</th>
                            <th className="px-4 py-2">Status</th>
                            <th className="px-4 py-2">Duration</th>
                            <th className="px-4 py-2">IP</th>
                            <th className="px-4 py-2">Role</th>
                        </tr>
                    </thead>
                    <tbody>
                        {filtered.map((event) => (
                            <tr key={event.id} className="border-b border-zinc-100 last:border-0 dark:border-zinc-800">
                                <td className="px-4 py-2 text-text-muted">{event.at}</td>
                                <td className="px-4 py-2">{event.method ?? '—'}</td>
                                <td className="px-4 py-2 font-mono text-xs">{event.path ?? '—'}</td>
                                <td
                                    className={`px-4 py-2 ${event.status >= 400 ? 'text-red-600' : 'text-emerald-600'}`}
                                >
                                    {event.status || '—'}
                                </td>
                                <td className="px-4 py-2">{event.ms} ms</td>
                                <td className="px-4 py-2 font-mono text-xs">{event.ip ?? '—'}</td>
                                <td className="px-4 py-2">{event.role ?? '—'}</td>
                            </tr>
                        ))}
                    </tbody>
                </table>
                {filtered.length === 0 && (
                    <p className="p-6 text-center text-sm text-text-muted">No matching access events.</p>
                )}
            </div>
        </AppLayout>
    );
}
