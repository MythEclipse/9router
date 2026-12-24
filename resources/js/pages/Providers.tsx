import { type FormEvent, useState } from 'react';
import Icon from '../components/Icon';
import { Badge, Button, Card, inputClass } from '../components/ui';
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
    const [query, setQuery] = useState('');

    async function create(event: FormEvent) {
        event.preventDefault();
        const response = await fetch('/api/providers', {
            method: 'POST',
            headers: { 'content-type': 'application/json' },
            body: JSON.stringify({
                provider,
                authType: 'apikey',
                apiKey,
                baseUrl: baseUrl || undefined,
            }),
        });
        if (response.ok) {
            window.location.reload();
        }
    }

    async function remove(id: string) {
        await fetch(`/api/providers/${id}`, { method: 'DELETE' });
        window.location.reload();
    }

    const filtered = connections.filter((c) => {
        if (!query.trim()) return true;
        const q = query.toLowerCase();
        return (
            c.provider.toLowerCase().includes(q) ||
            (c.name ?? '').toLowerCase().includes(q) ||
            c.authType.toLowerCase().includes(q)
        );
    });

    return (
        <AppLayout title="Providers">
            <Card className="mb-6 p-4">
                <form onSubmit={create} className="grid gap-3 md:grid-cols-4">
                    <select
                        value={provider}
                        onChange={(event) => setProvider(event.target.value)}
                        className={inputClass}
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
                        className={inputClass}
                    />
                    <input
                        placeholder="Base URL (optional)"
                        value={baseUrl}
                        onChange={(event) => setBaseUrl(event.target.value)}
                        className={inputClass}
                    />
                    <Button type="submit">
                        <Icon name="add" className="size-4 text-[18px]" />
                        Add connection
                    </Button>
                </form>
            </Card>

            <div className="mb-4 flex items-center justify-between gap-3">
                <span className="text-sm text-text-muted">
                    {filtered.length} of {connections.length} connections
                </span>
                <input
                    placeholder="Filter connections…"
                    value={query}
                    onChange={(event) => setQuery(event.target.value)}
                    className={`${inputClass} w-64`}
                />
            </div>

            <div className="space-y-2">
                {filtered.map((connection) => (
                    <Card
                        key={connection.id}
                        className="flex items-center justify-between px-4 py-3 transition hover:border-primary/40"
                    >
                        <div className="flex items-center gap-3">
                            <span className="flex h-9 w-9 items-center justify-center rounded-[10px] bg-primary/10 text-primary">
                                <Icon name="dns" className="size-[18px] text-[18px]" />
                            </span>
                            <div>
                                <div className="flex items-center gap-2">
                                    <span className="font-medium text-text-main">{connection.provider}</span>
                                    {connection.name && (
                                        <span className="text-xs text-text-muted">({connection.name})</span>
                                    )}
                                </div>
                                <div className="mt-1 flex items-center gap-1.5">
                                    <Badge tone="default">{connection.authType}</Badge>
                                    <Badge tone={connection.isActive === false ? 'warning' : 'success'}>
                                        {connection.isActive === false ? 'inactive' : 'active'}
                                    </Badge>
                                </div>
                            </div>
                        </div>
                        <Button variant="danger" onClick={() => remove(connection.id)}>
                            Remove
                        </Button>
                    </Card>
                ))}
                {filtered.length === 0 && (
                    <Card className="px-4 py-8 text-center text-sm text-text-muted">
                        No provider connections found.
                    </Card>
                )}
            </div>
        </AppLayout>
    );
}
