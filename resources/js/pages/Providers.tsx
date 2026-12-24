import { type FormEvent, useState } from 'react';
import AppLayout from '../layouts/AppLayout';

interface Connection {
    id: string;
    provider: string;
    authType: string;
    name?: string | null;
    isActive?: boolean;
}

interface CatalogEntry {
    id: string;
    alias: string;
    name: string;
    modelCount: number;
}

export default function Providers({ connections, catalog }: { connections: Connection[]; catalog: CatalogEntry[] }) {
    const [provider, setProvider] = useState(catalog[0]?.id ?? 'openai');
    const [apiKey, setApiKey] = useState('');
    const [baseUrl, setBaseUrl] = useState('');

    async function create(event: FormEvent) {
        event.preventDefault();
        const response = await fetch('/api/providers', {
            method: 'POST',
            headers: { 'content-type': 'application/json' },
            body: JSON.stringify({ provider, authType: 'apikey', apiKey, baseUrl: baseUrl || undefined }),
        });
        if (response.ok) {
            window.location.reload();
        }
    }

    async function remove(id: string) {
        await fetch(`/api/providers/${id}`, { method: 'DELETE' });
        window.location.reload();
    }

    return (
        <AppLayout title="Providers">
            <form
                onSubmit={create}
                className="mb-8 grid gap-3 rounded-lg border border-zinc-200 bg-white p-4 md:grid-cols-4 dark:border-zinc-800 dark:bg-zinc-900"
            >
                <select
                    value={provider}
                    onChange={(event) => setProvider(event.target.value)}
                    className="rounded border border-zinc-300 px-3 py-2 text-sm dark:border-zinc-700 dark:bg-zinc-800"
                >
                    {catalog.map((entry) => (
                        <option key={entry.id} value={entry.id}>
                            {entry.name} ({entry.modelCount})
                        </option>
                    ))}
                </select>
                <input
                    type="password"
                    placeholder="API key"
                    value={apiKey}
                    onChange={(event) => setApiKey(event.target.value)}
                    className="rounded border border-zinc-300 px-3 py-2 text-sm dark:border-zinc-700 dark:bg-zinc-800"
                />
                <input
                    placeholder="Base URL (optional)"
                    value={baseUrl}
                    onChange={(event) => setBaseUrl(event.target.value)}
                    className="rounded border border-zinc-300 px-3 py-2 text-sm dark:border-zinc-700 dark:bg-zinc-800"
                />
                <button
                    type="submit"
                    className="rounded bg-zinc-900 px-3 py-2 text-sm font-medium text-white dark:bg-zinc-100 dark:text-zinc-900"
                >
                    Add connection
                </button>
            </form>

            <div className="space-y-2">
                {connections.map((connection) => (
                    <div
                        key={connection.id}
                        className="flex items-center justify-between rounded-lg border border-zinc-200 bg-white px-4 py-3 text-sm dark:border-zinc-800 dark:bg-zinc-900"
                    >
                        <div>
                            <span className="font-medium">{connection.provider}</span>
                            <span className="ml-2 text-text-muted">{connection.authType}</span>
                            {connection.isActive === false && (
                                <span className="ml-2 rounded bg-zinc-200 px-1.5 py-0.5 text-xs">inactive</span>
                            )}
                        </div>
                        <button onClick={() => remove(connection.id)} className="text-red-600 hover:underline">
                            Remove
                        </button>
                    </div>
                ))}
                {connections.length === 0 && <p className="text-sm text-text-muted">No provider connections yet.</p>}
            </div>
        </AppLayout>
    );
}
